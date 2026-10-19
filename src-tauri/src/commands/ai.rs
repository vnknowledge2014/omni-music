//! AI analysis commands using the unified LLM client.

use crate::llm_client::{parse_json_from_response, LlmClient};

/// AI track analysis: generates suggestion, vibe, and sentiment.
#[tauri::command]
pub async fn analyze_track(
    app: tauri::AppHandle,
    title: String,
    artist: String,
    model: String,
    api_key: String,
    api_base_url: String,
) -> Result<serde_json::Value, String> {
    let api_key = crate::secrets::resolve_api_key(&api_key);
    let model = crate::app_settings::resolve_model(&app, &model);
    let api_base_url = crate::app_settings::resolve_base_url(&app, &api_base_url);
    let client = LlmClient::from_model_string(&model, &api_key, &api_base_url);

    let prompt = format!(
        "You are a music AI. Analyze the song '{}' by '{}'. Output ONLY a JSON object with exactly 3 keys: 'suggestion' (1 sentence playlist suggestion in Vietnamese like 'Bài hát này phù hợp cho playlist làm việc...'), 'vibe' (3-4 words describing BPM and vibe like '115 BPM • Chilled • Lo-Fi'), and 'sentiment' (1 sentence in Vietnamese analyzing the emotion of the song). Output nothing else but valid JSON.",
        title, artist
    );

    let response_text = client
        .send_prompt(&prompt)
        .await
        .map_err(|e| e.to_string())?;

    parse_json_from_response(&response_text).map_err(|e| e.to_string())
}

/// AI EQ: Uses LLM with professional mastering engineer knowledge to suggest
/// optimal 10-band EQ settings for a specific track.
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
) -> Result<serde_json::Value, String> {
    let api_key = crate::secrets::resolve_api_key(&api_key);
    let model = crate::app_settings::resolve_model(&app, &model);
    let api_base_url = crate::app_settings::resolve_base_url(&app, &api_base_url);
    let client = LlmClient::from_model_string(&model, &api_key, &api_base_url);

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

    let response_text = client
        .send_prompt(&prompt)
        .await
        .map_err(|e| e.to_string())?;

    let parsed = parse_json_from_response(&response_text).map_err(|e| e.to_string())?;

    // Validate the bands array
    if let Some(bands) = parsed["bands"].as_array() {
        if bands.len() == 10 && bands.iter().all(|v| v.as_f64().is_some()) {
            return Ok(parsed);
        }
    }

    Err("AI EQ: invalid response format".to_string())
}
