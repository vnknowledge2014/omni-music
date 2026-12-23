//! Native audio engine Tauri commands.

use crate::audio_engine::{AudioChannel, AudioEngine};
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
/// in rodio/Symphonia. If an in-flight `StreamBuffer` or completed temp MP3
/// already exists for `video_id`, we reuse it directly without restarting
/// `yt-dlp` or `ffmpeg`, avoiding cold-reload latency and cross-channel clobbering.
async fn play_progressively(
    engine: &AudioEngine,
    streamer: &StreamerState,
    channel: AudioChannel,
    video_id: &str,
    crossfade_duration: f64,
    start_offset: f64,
    play_gen: u64,
) -> Result<(), String> {
    let is_room = channel.is_room();
    let final_path = streamer::temp_stream_path(video_id)
        .ok_or_else(|| "Could not create temp stream path".to_string())?;
    let staging_path = streamer::temp_stream_staging_path(video_id, is_room)
        .ok_or_else(|| "Could not create temp staging stream path".to_string())?;

    if crate::stream_buffer::is_decodable_file(&final_path) {
        let _ = engine.play_channel_opts(
            channel,
            &final_path.to_string_lossy(),
            crossfade_duration,
            start_offset,
            0.0,
            play_gen,
        );
        return Ok(());
    }

    let mut cancel_rx = streamer.subscribe_cancel(is_room);
    let url = tokio::select! {
        res = streamer::resolve_stream_url(video_id) => res?,
        _ = cancel_rx.recv() => {
            return Err("Stream cancelled".to_string());
        }
    };
    let ffmpeg = crate::downloader::find_command("ffmpeg")
        .ok_or_else(|| "ffmpeg not found; cannot stream".to_string())?;

    streamer::cleanup_channel_temp_stream(video_id, is_room);
    crate::stream_buffer::forget(&staging_path);
    // Seed an empty staging file so the probe can open it immediately without
    // polluting the canonical completed `omni_stream_<id>.mp3` cache path.
    let _ = std::fs::write(&staging_path, b"");

    let buffer = crate::stream_buffer::StreamBuffer::new_staged(
        staging_path.clone(),
        Some(final_path.clone()),
    );
    crate::stream_buffer::register(Arc::clone(&buffer));

    let url_clone = url.clone();
    let buffer_clone = Arc::clone(&buffer);
    let ffmpeg_holder = streamer.ffmpeg_slot(is_room);
    std::thread::spawn(move || {
        crate::stream_buffer::transcode_into_with_offset(
            url_clone,
            buffer_clone,
            ffmpeg,
            ffmpeg_holder,
            start_offset,
        );
    });

    // Wait until the staging stream is decodable, waking instantaneously on channel cancel.
    let initial_target = crate::stream_buffer::prefetch_target(streamer::measured_throughput());
    let probe_buffer = Arc::clone(&buffer);
    let probe_start = Instant::now();
    let probe_task = tokio::task::spawn_blocking(move || -> Result<u64, String> {
        let mut available = probe_buffer.wait_for(initial_target, Duration::from_secs(10));
        const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
        const PROBE_STEP: u64 = 16 * 1024;
        loop {
            if probe_buffer.has_failed() {
                return Err("Progressive stream download failed".to_string());
            }
            if probe_buffer.can_decode() {
                return Ok(available);
            }
            if probe_start.elapsed() > PROBE_TIMEOUT {
                return Err("Progressive stream did not become decodable in time".to_string());
            }
            available = probe_buffer.wait_for(available + PROBE_STEP, Duration::from_secs(1));
        }
    });

    let available = tokio::select! {
        res = probe_task => {
            match res {
                Ok(Ok(avail)) => avail,
                Ok(Err(e)) => {
                    streamer::invalidate_stream_url(video_id);
                    crate::stream_buffer::forget(&staging_path);
                    streamer::cleanup_channel_temp_stream(video_id, is_room);
                    return Err(e);
                }
                Err(e) => {
                    crate::stream_buffer::forget(&staging_path);
                    streamer::cleanup_channel_temp_stream(video_id, is_room);
                    return Err(format!("Progressive probe aborted: {e}"));
                }
            }
        }
        _ = cancel_rx.recv() => {
            buffer.fail();
            crate::stream_buffer::forget(&staging_path);
            streamer::cleanup_channel_temp_stream(video_id, is_room);
            return Err("Stream cancelled".to_string());
        }
    };

    // Update throughput estimate for the next track.
    let elapsed = probe_start.elapsed().as_secs_f64();
    if elapsed > 0.0 {
        streamer::note_throughput(available as f64 / elapsed);
    }

    let (seek_offset, position_base_offset) = if start_offset > 3.0 && start_offset.is_finite() {
        (0.0, start_offset)
    } else {
        (start_offset, 0.0)
    };
    let _ = engine.play_channel_opts(
        channel,
        &staging_path.to_string_lossy(),
        crossfade_duration,
        seek_offset,
        position_base_offset,
        play_gen,
    );
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn audio_play(
    engine: tauri::State<'_, AudioEngine>,
    streamer: tauri::State<'_, StreamerState>,
    app: tauri::AppHandle,
    file_path: String,
    crossfade_duration: f64,
    start_offset: Option<f64>,
    channel: Option<String>,
    play_gen: Option<u64>,
) -> Result<Option<UpgradedSource>, String> {
    let ch = AudioChannel::from_opt(channel.as_deref());
    let is_room = ch.is_room();
    let play_gen = play_gen.unwrap_or(0);
    // Absent means the beginning; the frontend sends it only when resuming.
    let start_offset = start_offset.unwrap_or(0.0).max(0.0);
    // Abort any pending yt-dlp download ONLY on this channel so Room and Personal
    // never cancel each other's in-flight streams.
    streamer.abort_channel_download(is_room).await;

    if let Some(video_id) = file_path.strip_prefix("yt:") {
        if !streamer::is_valid_video_id(video_id) {
            return Err(format!("Invalid YouTube video id: {:?}", video_id));
        }
        if let Some((local_track_id, local_path)) =
            crate::worker::get_cached_stream_match(&app, video_id)
        {
            // Already known to exist locally: skip the download entirely.
            let _ = engine.play_channel_opts(
                ch,
                &local_path,
                crossfade_duration,
                start_offset,
                0.0,
                play_gen,
            );
            return Ok(Some(UpgradedSource {
                file_path: local_path,
                local_track_id,
            }));
        }

        // Fast check: if already cached & decodable in temp_dir, play immediately without stopping first!
        if let Some(temp_path) = streamer::temp_stream_path(video_id) {
            if crate::stream_buffer::lookup(&temp_path).is_none()
                && crate::stream_buffer::is_decodable_file(&temp_path)
            {
                let _ = engine.play_channel_opts(
                    ch,
                    &temp_path.to_string_lossy(),
                    crossfade_duration,
                    start_offset,
                    0.0,
                    play_gen,
                );
                return Ok(None);
            }
        }

        // If not cached, stop only this channel's audio immediately so the user knows it's loading
        let _ = engine.stop_channel(ch);

        // Fast path: progressive stream. If a cached URL fails, retry once with a
        // freshly resolved URL before falling back to downloading the whole track
        // (unless cancelled by a newer play).
        let had_cached_url = streamer::cached_stream_url(video_id).is_some();
        let mut prog_res = play_progressively(
            &engine,
            &streamer,
            ch,
            video_id,
            crossfade_duration,
            start_offset,
            play_gen,
        )
        .await;
        if let Err(ref e) = prog_res {
            let lower = e.to_ascii_lowercase();
            if !lower.contains("cancel") && !lower.contains("abort") && had_cached_url {
                log::warn!(
                    "Progressive stream failed on cached URL for {}: {}; retrying with fresh URL",
                    video_id,
                    e
                );
                prog_res = play_progressively(
                    &engine,
                    &streamer,
                    ch,
                    video_id,
                    crossfade_duration,
                    start_offset,
                    play_gen,
                )
                .await;
            }
        }
        if let Err(e) = prog_res {
            let lower = e.to_ascii_lowercase();
            if lower.contains("cancel") || lower.contains("abort") {
                return Err(e);
            }
            log::warn!(
                "Progressive stream failed for {}: {}; falling back to full download",
                video_id,
                e
            );
            let _duration =
                streamer::download_temp_stream_for_channel(&streamer, app, video_id, is_room)
                    .await?;
            let temp_path = streamer::find_temp_stream(video_id)
                .ok_or_else(|| "Downloaded stream file not found".to_string())?;
            let _ = engine.play_channel_opts(
                ch,
                &temp_path.to_string_lossy(),
                crossfade_duration,
                start_offset,
                0.0,
                play_gen,
            );
        }
        Ok(None)
    } else {
        let _ = engine.play_channel_opts(
            ch,
            &file_path,
            crossfade_duration,
            start_offset,
            0.0,
            play_gen,
        );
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
pub fn audio_pause(
    engine: tauri::State<'_, AudioEngine>,
    channel: Option<String>,
) -> Result<(), String> {
    engine.pause_channel(AudioChannel::from_opt(channel.as_deref()))
}

#[tauri::command]
pub async fn audio_switch_source(
    engine: tauri::State<'_, AudioEngine>,
    streamer: tauri::State<'_, StreamerState>,
    file_path: String,
    offset_seconds: f64,
    stream_video_id: String,
    channel: Option<String>,
) -> Result<(), String> {
    let ch = AudioChannel::from_opt(channel.as_deref());
    // If we're upgrading to a local file, we no longer need the stream download on this channel!
    streamer.abort_channel_download(ch.is_room()).await;
    engine.switch_source_channel(ch, &file_path, offset_seconds, &stream_video_id)
}

#[tauri::command]
pub fn audio_resume(
    engine: tauri::State<'_, AudioEngine>,
    channel: Option<String>,
) -> Result<(), String> {
    engine.resume_channel(AudioChannel::from_opt(channel.as_deref()))
}

#[tauri::command]
pub async fn audio_stop(
    engine: tauri::State<'_, AudioEngine>,
    streamer: tauri::State<'_, StreamerState>,
    channel: Option<String>,
) -> Result<(), String> {
    let ch = AudioChannel::from_opt(channel.as_deref());
    streamer.abort_channel_download(ch.is_room()).await;
    engine.stop_channel(ch)
}

#[tauri::command]
pub fn audio_seek(
    engine: tauri::State<'_, AudioEngine>,
    seconds: f64,
    channel: Option<String>,
) -> Result<(), String> {
    engine.seek_channel(AudioChannel::from_opt(channel.as_deref()), seconds)
}

#[tauri::command]
pub fn audio_set_volume(
    engine: tauri::State<'_, AudioEngine>,
    value: f64,
    channel: Option<String>,
) -> Result<(), String> {
    engine.set_volume_channel(
        AudioChannel::from_opt(channel.as_deref()),
        (value / 100.0) as f32,
    )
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
        let conn = db_state.reader().map_err(|e| e.to_string())?;
        crate::db::get_eq_presets(&conn).map_err(|e| e.to_string())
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

#[tauri::command]
pub fn get_cached_track_eq(
    app: tauri::AppHandle,
    track_id: String,
) -> Result<Option<Vec<f32>>, String> {
    if let Some(db_state) = app.try_state::<crate::db::DbState>() {
        let conn = db_state.reader().map_err(|e| e.to_string())?;
        crate::db::get_cached_track_eq(&conn, &track_id).map_err(|e| e.to_string())
    } else {
        Err("Failed to get DbState".to_string())
    }
}

#[tauri::command]
pub fn cache_track_eq(
    app: tauri::AppHandle,
    track_id: String,
    bands: Vec<f32>,
) -> Result<(), String> {
    if bands.len() != 10 {
        return Err(format!(
            "Bands must contain exactly 10 values, found {}",
            bands.len()
        ));
    }
    if let Some(db_state) = app.try_state::<crate::db::DbState>() {
        if let Ok(conn) = db_state.conn.lock() {
            crate::db::cache_track_eq(&conn, &track_id, &bands).map_err(|e| e.to_string())
        } else {
            Err("Failed to lock database".to_string())
        }
    } else {
        Err("Failed to get DbState".to_string())
    }
}
