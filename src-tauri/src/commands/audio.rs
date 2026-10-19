//! Native audio engine Tauri commands.

use crate::audio_engine::AudioEngine;
use crate::streamer::{self, StreamerState};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::Manager;

/// Returned by `audio_play` when a `yt:` request was served from a local file
/// that a previous fingerprint run proved identical.
#[derive(serde::Serialize)]
pub struct UpgradedSource {
    pub file_path: String,
    pub local_track_id: String,
}

/// Start a YouTube track as soon as the transcoded MP3 is decodable.
///
/// This is the fast path: ffmpeg re-encodes the resolved stream to MP3 in the
/// background while we wait just long enough for the partial file to initialise
/// in rodio/Symphonia. The old implementation handed the file over too early,
/// hit "attempt to subtract with overflow" inside symphonia-bundle-mp3, and the
/// engine surfaced that as "Failed to decode format". We now probe with the same
/// decoder and only call `engine.play` once the probe succeeds.
async fn play_progressively(
    engine: &AudioEngine,
    video_id: &str,
    crossfade_duration: f64,
    start_offset: f64,
) -> Result<(), String> {
    let path = streamer::temp_stream_path(video_id)
        .ok_or_else(|| "Could not create temp stream path".to_string())?;

    let url = streamer::resolve_stream_url(video_id).await?;
    let ffmpeg = crate::downloader::find_command("ffmpeg")
        .ok_or_else(|| "ffmpeg not found; cannot stream".to_string())?;

    // Seed an empty file so the probe can open it immediately and so the
    // engine's StreamReader has a path to register against.
    let _ = std::fs::write(&path, b"");

    let buffer = crate::stream_buffer::StreamBuffer::new(path.clone());
    crate::stream_buffer::register(Arc::clone(&buffer));

    let url_clone = url.clone();
    let buffer_clone = Arc::clone(&buffer);
    std::thread::spawn(move || {
        crate::stream_buffer::transcode_into(url_clone, buffer_clone, ffmpeg);
    });

    // Buffer enough that a brief stall does not starve the decoder.
    let target = crate::stream_buffer::prefetch_target(streamer::measured_throughput());
    let mut available = buffer.wait_for(target, Duration::from_secs(10));

    // Wait until the partial MP3 is actually decodable, but do not wait for the
    // whole track. If it never becomes decodable, we fall back to the slow
    // full-download path from the caller.
    let probe_start = Instant::now();
    const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
    const PROBE_STEP: u64 = 64 * 1024;
    loop {
        if buffer.has_failed() {
            streamer::invalidate_stream_url(video_id);
            crate::stream_buffer::forget(&path);
            return Err("Progressive stream download failed".to_string());
        }
        if buffer.can_decode() {
            break;
        }
        if probe_start.elapsed() > PROBE_TIMEOUT {
            streamer::invalidate_stream_url(video_id);
            crate::stream_buffer::forget(&path);
            return Err("Progressive stream did not become decodable in time".to_string());
        }
        available = buffer.wait_for(available + PROBE_STEP, Duration::from_secs(2));
    }

    // Update throughput estimate for the next track.
    let elapsed = probe_start.elapsed().as_secs_f64();
    if elapsed > 0.0 {
        streamer::note_throughput(available as f64 / elapsed);
    }

    let _ = engine.play(
        &path.to_string_lossy(), crossfade_duration, start_offset);
    Ok(())
}

#[tauri::command]
pub async fn audio_play(
    engine: tauri::State<'_, AudioEngine>,
    streamer: tauri::State<'_, StreamerState>,
    app: tauri::AppHandle,
    file_path: String,
    crossfade_duration: f64,
    start_offset: Option<f64>,
) -> Result<Option<UpgradedSource>, String> {
    // Absent means the beginning; the frontend sends it only when resuming.
    let start_offset = start_offset.unwrap_or(0.0).max(0.0);
    // Always abort any pending yt-dlp download when a new track is requested,
    // otherwise the pending download will finish later and hijack the audio player!
    streamer.abort_active_download().await;

    if let Some(video_id) = file_path.strip_prefix("yt:") {
        if !streamer::is_valid_video_id(video_id) {
            return Err(format!("Invalid YouTube video id: {:?}", video_id));
        }
        if let Some((local_track_id, local_path)) =
            crate::worker::get_cached_stream_match(&app, video_id)
        {
            // Already known to exist locally: skip the download entirely.
            let _ = engine.play(&local_path, crossfade_duration, start_offset);
            return Ok(Some(UpgradedSource {
                file_path: local_path,
                local_track_id,
            }));
        }

        // If not cached, stop the current audio immediately so the user knows it's loading
        let _ = engine.stop();

        // Fast path: progressive stream. If it cannot start quickly or safely,
        // fall back to downloading the whole track first.
        if let Err(e) = play_progressively(
            &engine, video_id, crossfade_duration, start_offset).await {
            log::warn!("Progressive stream failed for {}: {}; falling back to full download", video_id, e);
            let _duration = streamer::download_temp_stream(streamer, app, video_id).await?;
            let temp_path = streamer::find_temp_stream(video_id)
                .ok_or_else(|| "Downloaded stream file not found".to_string())?;
            let _ = engine.play(
                &temp_path.to_string_lossy(),
                crossfade_duration,
                start_offset,
            );
        }
        Ok(None)
    } else {
        let _ = engine.play(
            &file_path, crossfade_duration, start_offset);
        Ok(None)
    }
}

/// Resolve the next track's media URL while the current one plays.
///
/// Extraction is the slowest part of starting a stream and it does not depend
/// on anything the user does next, so it may as well happen early.
#[tauri::command]
pub fn prefetch_stream(video_id: String) {
    streamer::prefetch_stream_url(&video_id);
}

#[tauri::command]
pub fn audio_pause(engine: tauri::State<'_, AudioEngine>) -> Result<(), String> {
    engine.pause()
}

#[tauri::command]
pub async fn audio_switch_source(
    engine: tauri::State<'_, AudioEngine>,
    streamer: tauri::State<'_, StreamerState>,
    file_path: String,
    offset_seconds: f64,
    stream_video_id: String,
) -> Result<(), String> {
    // If we're upgrading to a local file, we no longer need the stream download!
    // Abort it so it doesn't finish later and hijack the audio engine.
    streamer.abort_active_download().await;
    engine.switch_source(&file_path, offset_seconds, &stream_video_id)
}

#[tauri::command]
pub fn audio_resume(engine: tauri::State<'_, AudioEngine>) -> Result<(), String> {
    engine.resume()
}

#[tauri::command]
pub fn audio_stop(engine: tauri::State<'_, AudioEngine>) -> Result<(), String> {
    engine.stop()
}

#[tauri::command]
pub fn audio_seek(engine: tauri::State<'_, AudioEngine>, seconds: f64) -> Result<(), String> {
    engine.seek(seconds)
}

#[tauri::command]
pub fn audio_set_volume(engine: tauri::State<'_, AudioEngine>, value: f64) -> Result<(), String> {
    engine.set_volume((value / 100.0) as f32)
}

#[tauri::command]
pub fn audio_set_eq_band(
    engine: tauri::State<'_, AudioEngine>,
    index: usize,
    gain: f64,
) -> Result<(), String> {
    engine.set_eq_band(index, gain as f32);
    Ok(())
}

#[tauri::command]
pub fn get_eq_presets(app: tauri::AppHandle) -> Result<Vec<crate::db::EqPreset>, String> {
    if let Some(db_state) = app.try_state::<crate::db::DbState>() {
        if let Ok(conn) = db_state.conn.lock() {
            crate::db::get_eq_presets(&conn).map_err(|e| e.to_string())
        } else {
            Err("Failed to lock database".to_string())
        }
    } else {
        Err("Failed to get DbState".to_string())
    }
}

#[tauri::command]
pub fn delete_eq_preset(app: tauri::AppHandle, id: String) -> Result<(), String> {
    if let Some(db_state) = app.try_state::<crate::db::DbState>() {
        if let Ok(conn) = db_state.conn.lock() {
            crate::db::delete_eq_preset(&conn, &id).map_err(|e| e.to_string())
        } else {
            Err("Failed to lock database".to_string())
        }
    } else {
        Err("Failed to get DbState".to_string())
    }
}

#[tauri::command]
pub fn save_eq_preset(app: tauri::AppHandle, name: String, gains: Vec<f32>) -> Result<(), String> {
    if gains.len() != 10 {
        return Err(format!(
            "Gains must contain exactly 10 values, found {}",
            gains.len()
        ));
    }
    if let Some(db_state) = app.try_state::<crate::db::DbState>() {
        if let Ok(conn) = db_state.conn.lock() {
            let id = crate::db::stable_id(&name);
            crate::db::save_eq_preset(&conn, &id, &name, &gains, true).map_err(|e| e.to_string())
        } else {
            Err("Failed to lock database".to_string())
        }
    } else {
        Err("Failed to get DbState".to_string())
    }
}
