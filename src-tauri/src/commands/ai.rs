//! AI analysis commands using the unified LLM client + System-1 Decision Engine.

use tauri::Manager;
use crate::llm_client::{parse_json_from_response, LlmClient};

/// AI track analysis: measures real audio BPM via DSP / tags, computes System-1
/// multi-dimensional rubrics (`mood`, `focus_fit`, `workout_energy`, `relax_calmness`),
/// and generates suggestion, vibe, and sentiment.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn analyze_track(
    app: tauri::AppHandle,
    title: String,
    artist: String,
    model: String,
    api_key: String,
    api_base_url: String,
    track_id: Option<String>,
    file_path: Option<String>,
    video_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let dir = crate::effective_app_data_dir(&app).unwrap_or_default();
    analyze_track_with_ctx(
        Some(&app),
        &dir,
        title,
        artist,
        model,
        api_key,
        api_base_url,
        track_id,
        file_path,
        video_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn analyze_track_with_ctx(
    app: Option<&tauri::AppHandle>,
    app_data_dir: &std::path::Path,
    title: String,
    artist: String,
    model: String,
    api_key: String,
    api_base_url: String,
    track_id: Option<String>,
    file_path: Option<String>,
    video_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let api_key = crate::secrets::resolve_api_key(&api_key);
    let (model, api_base_url, use_s1, legacy_s1_url) = if let Some(app_h) = app {
        let m = crate::app_settings::resolve_model(app_h, &model);
        let u = crate::app_settings::resolve_base_url(app_h, &api_base_url);
        let settings = crate::app_settings::load(app_h);
        let legacy = if settings.use_system_one {
            settings.system_one_url.as_deref().map(str::to_owned)
        } else {
            None
        };
        (m, u, settings.use_system_one, legacy)
    } else {
        let m = crate::app_settings::resolve_model_in_dir(app_data_dir, &model);
        let u = crate::app_settings::resolve_base_url_in_dir(app_data_dir, &api_base_url);
        let settings = crate::app_settings::load_in_dir(app_data_dir);
        let legacy = if settings.use_system_one {
            settings.system_one_url.as_deref().map(str::to_owned)
        } else {
            None
        };
        (m, u, settings.use_system_one, legacy)
    };
    let client = LlmClient::from_model_string(&model, &api_key, &api_base_url);

    let detected_bpm = if let Some(app_h) = app {
        crate::bpm::resolve_and_detect_bpm(
            app_h,
            track_id.as_deref(),
            file_path.as_deref(),
            video_id.as_deref(),
            &title,
            &artist,
        )
        .await
    } else {
        None
    };

    let title_for_s1 = title.clone();
    let artist_for_s1 = artist.clone();
    let s1_dir = app_data_dir.to_path_buf();
    let sys1_profile = tokio::task::spawn_blocking(move || {
        let active_s1 = if use_s1 {
            crate::app_settings::get_or_init_active_s1_backend(&s1_dir)
        } else {
            None
        };
        crate::system_one::evaluate_track_profile_with_backend(
            &title_for_s1,
            &artist_for_s1,
            "",
            "",
            detected_bpm,
            210.0,
            active_s1.as_deref(),
            if active_s1.is_none() && use_s1 {
                legacy_s1_url.as_deref()
            } else {
                None
            },
        )
    })
    .await
    .unwrap_or_else(|_| {
        crate::system_one::evaluate_track_profile(&title, &artist, "", "", detected_bpm, 210.0, None)
    });

    let bpm_instruction = match detected_bpm {
        Some(bpm) => format!(
            "Measured audio tempo from the signal is exactly {} BPM. System-1 calibrated mood is '{}' (confidence {:.0}%). For 'vibe', start with '{} BPM • ' followed by 2-3 mood/genre words (e.g. '{} BPM • {} • Synth-Pop'). Do NOT change the BPM number.",
            bpm,
            sys1_profile.mood,
            sys1_profile.mood_confidence * 100.0,
            bpm,
            bpm,
            sys1_profile.mood
        ),
        None => format!(
            "System-1 calibrated mood is '{}'. For 'vibe', provide 3-4 words describing the tempo and mood (like '110 BPM • {} • Pop').",
            sys1_profile.mood, sys1_profile.mood
        ),
    };

    let prompt = format!(
        "You are a music AI. Analyze the song '{}' by '{}'. {} Output ONLY a JSON object with exactly 3 keys: 'suggestion' (1 sentence playlist suggestion in Vietnamese like 'Bài hát này phù hợp cho playlist làm việc...'), 'vibe', and 'sentiment' (1 sentence in Vietnamese analyzing the emotion of the song). Output nothing else but valid JSON.",
        title, artist, bpm_instruction
    );

    let mut parsed = match client
        .send_prompt(&prompt)
        .await
        .and_then(|text| parse_json_from_response(&text))
    {
        Ok(val) => val,
        Err(e) => {
            log::warn!(
                "System-2 LLM unavailable for analyze_track ({}); using System-1 profile directly",
                e
            );
            serde_json::json!({
                "suggestion": sys1_profile.suggestion_vi,
                "vibe": sys1_profile.vibe_summary,
                "sentiment": sys1_profile.sentiment_vi,
            })
        }
    };

    if let Some(obj) = parsed.as_object_mut() {
        if let Some(bpm) = detected_bpm {
            let current_vibe = obj.get("vibe").and_then(|v| v.as_str()).unwrap_or("");
            let fixed_vibe = crate::bpm::enforce_bpm_in_vibe(current_vibe, bpm);
            obj.insert("vibe".to_string(), serde_json::Value::String(fixed_vibe));
            obj.insert("bpm".to_string(), serde_json::json!(bpm));
        }
        obj.insert(
            "system_one".to_string(),
            serde_json::json!({
                "mood": sys1_profile.mood,
                "mood_confidence": sys1_profile.mood_confidence,
                "focus_fit": sys1_profile.focus_fit,
                "workout_energy": sys1_profile.workout_energy,
                "relax_calmness": sys1_profile.relax_calmness,
                "is_instrumental_prob": sys1_profile.is_instrumental_prob,
                "backend": sys1_profile.backend,
            }),
        );
    }
    Ok(parsed)
}

/// AI EQ: Combines System-1 expected-value acoustic rubrics ($\mathbb{E}[\text{score}]$)
/// with System-2 mastering engineer recommendations to produce optimal 10-band EQ settings.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // each parameter is a distinct IPC argument
pub async fn analyze_eq(
    app: tauri::AppHandle,
    title: String,
    artist: String,
    album: String,
    genre: String,
    model: String,
    api_key: String,
    api_base_url: String,
    track_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let dir = crate::effective_app_data_dir(&app).unwrap_or_default();
    let db_opt = app.try_state::<crate::db::DbState>();
    analyze_eq_with_ctx(
        Some(&app),
        &dir,
        db_opt.as_deref(),
        title,
        artist,
        album,
        genre,
        model,
        api_key,
        api_base_url,
        track_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn analyze_eq_with_ctx(
    app: Option<&tauri::AppHandle>,
    app_data_dir: &std::path::Path,
    db_state: Option<&crate::db::DbState>,
    title: String,
    artist: String,
    album: String,
    genre: String,
    model: String,
    api_key: String,
    api_base_url: String,
    track_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let api_key = crate::secrets::resolve_api_key(&api_key);
    let (model, api_base_url, use_s1) = if let Some(app_h) = app {
        let settings = crate::app_settings::load(app_h);
        (
            crate::app_settings::resolve_model(app_h, &model),
            crate::app_settings::resolve_base_url(app_h, &api_base_url),
            settings.use_system_one,
        )
    } else {
        let settings = crate::app_settings::load_in_dir(app_data_dir);
        (
            crate::app_settings::resolve_model_in_dir(app_data_dir, &model),
            crate::app_settings::resolve_base_url_in_dir(app_data_dir, &api_base_url),
            settings.use_system_one,
        )
    };
    let client = LlmClient::from_model_string(&model, &api_key, &api_base_url);

    let sys1_eq = tokio::task::spawn_blocking({
        let title = title.clone();
        let artist = artist.clone();
        let album = album.clone();
        let genre = genre.clone();
        let s1_dir = app_data_dir.to_path_buf();
        move || {
            let active_s1 = if use_s1 {
                crate::app_settings::get_or_init_active_s1_backend(&s1_dir)
            } else {
                None
            };
            crate::system_one::compute_smart_eq_profile_with_backend(
                &title,
                &artist,
                &album,
                &genre,
                None,
                active_s1.as_deref(),
                None,
            )
        }
    })
    .await
    .map_err(|e| format!("System-1 EQ profile task failed: {}", e))?;

    let prompt = format!(
        r#"You are a professional mastering engineer with 20+ years of experience in studio mixing.

Given the following track, recommend optimal 10-band parametric EQ settings.

**Track info:**
- Title: "{}"
- Artist: "{}"
- Album: "{}"
- Genre: "{}"

**EQ Bands (Hz):** 32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000

**Your expertise includes:**
- Fletcher-Munson equal-loudness compensation for consumer playback
- Harman target response curve for headphone/speaker optimization
- Genre-specific mastering curves (hip-hop needs sub-bass emphasis, classical needs flat mids + air, rock needs guitar presence 2-4kHz)
- Frequency masking avoidance (don't boost competing ranges)
- Headroom management (avoid >6dB boost to prevent clipping)
- Sibilance control (careful with 2-8kHz region for vocal tracks)
- Low-end rumble management (32Hz should rarely exceed +4dB)
- High-frequency air (gentle 12-16kHz shelf adds "sparkle" without harshness)

**Rules:**
1. Each gain value must be between -12.0 and +12.0 dB
2. Use subtle adjustments (±0.5 to ±4 dB) for most bands — extreme values only when genre demands it
3. Consider the artist's typical production style
4. Optimize for consumer headphones/speakers, not studio monitors
5. Add a brief reason for your EQ choices

Output ONLY a JSON object with exactly 2 keys:
- "bands": array of exactly 10 numbers (gain in dB for each frequency)
- "reason": string explaining your EQ choices in 1-2 sentences (in Vietnamese)

Example: {{"bands": [2, 1.5, 0, -1, 0, 1.5, 2, 3, 2.5, 1], "reason": "Tăng bass nhẹ và treble air cho thể loại acoustic, giảm nhẹ 250Hz để tránh muddy."}}"#,
        title, artist, album, genre
    );

    if let Ok(response_text) = client.send_prompt(&prompt).await {
        if let Ok(mut parsed) = parse_json_from_response(&response_text) {
            if let Some(bands) = parsed["bands"].as_array() {
                if bands.len() == 10 && bands.iter().all(|v| v.as_f64().is_some()) {
                    // Blend 70% System-2 LLM curve + 30% System-1 expected-value rubric curve
                    // to guarantee smooth, clipping-safe transitions across adjacent bands.
                    let blended: Vec<f64> = bands
                        .iter()
                        .enumerate()
                        .map(|(idx, v)| {
                            let llm_db = v.as_f64().unwrap_or(0.0).clamp(-9.0, 9.0);
                            let s1_db = sys1_eq.bands[idx];
                            (((0.7 * llm_db + 0.3 * s1_db) * 10.0).round()) / 10.0
                        })
                        .collect();

                    if let Some(ref tid) = track_id {
                        if let Some(db_state) = db_state {
                            if let Ok(conn) = db_state.conn.lock() {
                                let bands_f32: Vec<f32> = blended.iter().map(|&b| b as f32).collect();
                                let _ = crate::db::cache_track_eq(&conn, tid, &bands_f32);
                            }
                        }
                    }

                    if let Some(obj) = parsed.as_object_mut() {
                        obj.insert("bands".to_string(), serde_json::json!(blended));
                        obj.insert(
                            "system_one_confidence".to_string(),
                            serde_json::json!(sys1_eq.confidence),
                        );
                    }
                    return Ok(parsed);
                }
            }
        }
    }

    if let Some(ref tid) = track_id {
        if let Some(db_state) = db_state {
            if let Ok(conn) = db_state.conn.lock() {
                let bands_f32: Vec<f32> = sys1_eq.bands.iter().map(|&b| b as f32).collect();
                let _ = crate::db::cache_track_eq(&conn, tid, &bands_f32);
            }
        }
    }

    // Fallback to System-1 expected-value curve when System-2 LLM is offline or off-schema
    Ok(serde_json::json!({
        "bands": sys1_eq.bands,
        "reason": sys1_eq.reason,
        "system_one_confidence": sys1_eq.confidence,
        "backend": sys1_eq.backend,
    }))
}
