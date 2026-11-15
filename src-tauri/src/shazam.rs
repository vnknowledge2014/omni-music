#![allow(dead_code)]
//! Shazam-like song recognition via microphone.
//!
//! Architecture:
//!   1. Capture ~5 seconds of audio from the default input device (cpal).
//!   2. Use songrec-lib to extract fingerprint and hit Shazam API.
//!   3. Return the recognised song metadata as JSON.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use songrec::fingerprinting::algorithm::SignatureGenerator;
use songrec::fingerprinting::communication::recognize_song_from_signature_with_config;
use songrec::Config;

// ─────────────────────────── Public types ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShazamResult {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: String,
    pub shazam_url: String,
    pub isrc: String,
}

// ────────────────── Recognition helpers ─────────────────────────────

/// Environment variable that enables verbose Shazam/network debug output.
const SHAZAM_DEBUG_ENV: &str = "OMNI_SHAZAM_DEBUG";

/// Number of retries after the first failed network recognition attempt.
const MAX_RECOG_RETRIES: u32 = 1;

/// Backoff between recognition retries.
const RECOG_RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(1000);

/// Returns true when `OMNI_SHAZAM_DEBUG` is set to a non-empty value.
fn shazam_debug_enabled() -> bool {
    std::env::var(SHAZAM_DEBUG_ENV).is_ok_and(|v| !v.is_empty())
}

/// Build a Shazam-compatible audio fingerprint from raw 16 kHz mono samples.
///
/// The underlying FFT engine operates on fixed 128-sample chunks (it uses
/// `copy_from_slice` for exactly 128 i16 values). `make_signature_from_buffer`
/// uses `chunks_exact(128)` and ignores the remainder, which loses the tail of
/// a recording. We pad the buffer to a multiple of 128 so the full sample is
/// fingerprinted without ever passing a short final chunk to the generator.
fn build_signature(
    samples: &[i16],
    sample_rate: u32,
) -> songrec::fingerprinting::signature_format::DecodedSignature {
    let mut generator = SignatureGenerator::new();
    for chunk in samples.chunks_exact(128) {
        generator.do_fft(chunk, sample_rate);
    }
    let rem = samples.len() % 128;
    if rem != 0 {
        let mut tail = [0i16; 128];
        tail[..rem].copy_from_slice(&samples[samples.len() - rem..]);
        generator.do_fft(&tail, sample_rate);
    }
    generator.get_signature()
}

/// Returns true if the recognition error looks like a transient network failure
/// that is worth retrying.
fn is_transient_network_error(err: &str) -> bool {
    err.contains("All API requests failed")
        || err.contains("error sending request")
        || err.contains("HTTP error")
        || err.contains("timeout")
        || err.contains("timed out")
        || err.contains("connect")
        || err.contains("dns")
        || err.contains("tls")
}

/// Map a raw songrec error into a user-friendly message while preserving the
/// technical detail for logs.
fn classify_recognition_error(err: &str) -> String {
    if err.contains("All API requests failed") {
        "Shazam's recognition service is unreachable right now. Please check your internet connection, VPN, or proxy settings and try again.".to_string()
    } else {
        format!("Recognition failed: {}", err)
    }
}

/// Recognize a song from a fingerprint, retrying transient network failures.
fn recognize_with_retry(samples: &[i16], sample_rate: u32) -> Result<Value, String> {
    if CANCEL_FLAG.load(Ordering::Acquire) {
        return Err("Recognition cancelled".to_string());
    }
    let signature = build_signature(samples, sample_rate);
    let debug = shazam_debug_enabled();
    let config = Config::default().with_quiet_mode(!debug);

    if debug {
        eprintln!(
            "[shazam] debug mode enabled; per-attempt network errors will be logged to stderr"
        );
    }

    let mut last_err = String::new();

    for attempt in 0..=MAX_RECOG_RETRIES {
        if CANCEL_FLAG.load(Ordering::Acquire) {
            return Err("Recognition cancelled".to_string());
        }
        if attempt > 0 {
            // Sleep in short slices so `shazam_stop()` cancels immediately.
            let mut waited = std::time::Duration::ZERO;
            let step = std::time::Duration::from_millis(50);
            while waited < RECOG_RETRY_BACKOFF {
                if CANCEL_FLAG.load(Ordering::Acquire) {
                    return Err("Recognition cancelled".to_string());
                }
                std::thread::sleep(step);
                waited += step;
            }
            if debug {
                eprintln!(
                    "[shazam] retrying recognition (attempt {}/{})",
                    attempt + 1,
                    MAX_RECOG_RETRIES + 1
                );
            }
        }

        match recognize_song_from_signature_with_config(&signature, &config) {
            Ok(response) => return Ok(response),
            Err(e) => {
                if CANCEL_FLAG.load(Ordering::Acquire) {
                    return Err("Recognition cancelled".to_string());
                }
                let msg = e.to_string();
                if debug {
                    eprintln!(
                        "[shazam] attempt {}/{} failed: {}",
                        attempt + 1,
                        MAX_RECOG_RETRIES + 1,
                        msg
                    );
                }
                last_err = msg;

                if !is_transient_network_error(&last_err) {
                    // Non-network errors are not worth retrying.
                    break;
                }
            }
        }
    }

    if !last_err.is_empty() {
        if !debug {
            // Always log the final error so it is available in stderr/log streams.
            eprintln!(
                "[shazam] recognition failed after {} attempt(s): {}",
                MAX_RECOG_RETRIES + 1,
                last_err
            );
        }
        Err(classify_recognition_error(&last_err))
    } else {
        Err("Recognition failed: unknown error".to_string())
    }
}

/// Extract the best-matched track object from a Shazam API response.
/// Modern responses place the match either at the top-level `track` field or
/// inside `matches[0].track`; we try both so a valid match is not discarded.
fn extract_track(response: &Value) -> Option<&Value> {
    if let Some(t) = response.get("track") {
        return Some(t);
    }
    response
        .get("matches")
        .and_then(|m| m.as_array())
        .and_then(|arr| arr.first())
        .and_then(|first| first.get("track"))
}

/// Recognize a song from raw samples and, if a match is found, parse the
/// Shazam response into a `ShazamResult`.
fn recognize_and_parse(samples: &[i16], sample_rate: u32) -> Result<Option<ShazamResult>, String> {
    let response = recognize_with_retry(samples, sample_rate)?;

    if shazam_debug_enabled() {
        eprintln!(
            "[shazam] response has_top_track={} has_matches={}",
            response.get("track").is_some(),
            response
                .get("matches")
                .and_then(|m| m.as_array())
                .map(|a| a.len())
                .unwrap_or(0)
        );
    }

    let track = match extract_track(&response) {
        Some(t) => t,
        None => return Ok(None),
    };

    let title = track
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let artist = track
        .get("subtitle")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Extract album from sections
    let album = track
        .get("sections")
        .and_then(|s| s.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|section| {
                if section.get("type").and_then(|t| t.as_str()) == Some("SONG") {
                    section
                        .get("metadata")
                        .and_then(|m| m.as_array())
                        .and_then(|items| {
                            items.iter().find_map(|item| {
                                if item.get("title").and_then(|t| t.as_str()) == Some("Album") {
                                    item.get("text")
                                        .and_then(|t| t.as_str())
                                        .map(|s| s.to_string())
                                } else {
                                    None
                                }
                            })
                        })
                } else {
                    None
                }
            })
        })
        .unwrap_or_default();

    let isrc = track
        .get("isrc")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let cover_url = track
        .get("images")
        .and_then(|i| i.get("coverart"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let shazam_url = track
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Ok(Some(ShazamResult {
        title,
        artist,
        album,
        cover_url,
        shazam_url,
        isrc,
    }))
}

// ──────────────────── Resampling ───────────────────────────────────

/// Resampler from `src_rate` → 16000 Hz with boxcar anti-alias averaging when downsampling.
fn resample_to_16k(samples: &[i16], src_rate: u32) -> Vec<i16> {
    if src_rate == 16000 || samples.is_empty() {
        return samples.to_vec();
    }

    let ratio = src_rate as f64 / 16000.0;
    let output_len = (samples.len() as f64 / ratio) as usize;
    let mut output = Vec::with_capacity(output_len);

    if ratio > 1.0 {
        // Downsampling (e.g. 48 kHz / 44.1 kHz -> 16 kHz): boxcar average over
        // each source window to attenuate frequencies above the 8 kHz Nyquist limit.
        for i in 0..output_len {
            let start = i as f64 * ratio;
            let end = ((i + 1) as f64 * ratio).min(samples.len() as f64);
            let first = start.floor() as usize;
            let last = end.ceil() as usize;
            let mut acc = 0.0f64;
            let mut weight_sum = 0.0f64;
            for (idx, &sample) in samples
                .iter()
                .enumerate()
                .take(last.min(samples.len()))
                .skip(first)
            {
                let seg_start = (idx as f64).max(start);
                let seg_end = ((idx + 1) as f64).min(end);
                let w = (seg_end - seg_start).max(0.0);
                acc += sample as f64 * w;
                weight_sum += w;
            }
            let val = if weight_sum > 0.0 {
                (acc / weight_sum).round()
            } else {
                samples[first.min(samples.len() - 1)] as f64
            };
            output.push(val.clamp(i16::MIN as f64, i16::MAX as f64) as i16);
        }
    } else {
        // Upsampling (e.g. 8 kHz -> 16 kHz): linear interpolation.
        for i in 0..output_len {
            let src_idx = i as f64 * ratio;
            let idx = src_idx as usize;
            let frac = (src_idx - idx as f64) as f32;

            let s0 = samples[idx.min(samples.len() - 1)] as f32;
            let s1 = samples[(idx + 1).min(samples.len() - 1)] as f32;
            output.push((s0 + frac * (s1 - s0)) as i16);
        }
    }

    output
}

// ─────────────────── Microphone capture ────────────────────────────

/// Default recognition recording length. Can be overridden with
/// `OMNI_SHAZAM_DURATION` (seconds, float). Longer recordings improve
/// recognition in noisy environments at the cost of a slower response.
fn recording_duration_secs() -> f32 {
    std::env::var("OMNI_SHAZAM_DURATION")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v: &f32| *v >= 3.0 && *v <= 15.0)
        .unwrap_or(8.0)
}

/// Returns true if the recorded samples contain a non-silent signal.
/// A completely flat / near-zero recording cannot be recognized and should
/// be reported to the user instead of wasting a network round-trip.
fn has_audible_signal(samples: &[i16]) -> bool {
    if samples.is_empty() {
        return false;
    }
    let sum_abs: i64 = samples.iter().map(|s| s.abs() as i64).sum();
    let mean = sum_abs as f64 / samples.len() as f64;
    // ~ -40 dBFS average is enough to contain music/speech.
    mean > 50.0
}

/// Record audio from the default input device for `duration_secs`.
/// Returns mono i16 samples at the device's native sample rate.
fn record_from_microphone(
    duration_secs: f32,
    cancel: Arc<AtomicBool>,
) -> Result<(Vec<i16>, u32), String> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or("No microphone detected. Please connect a microphone.")?;

    let config = device
        .default_input_config()
        .map_err(|e| format!("Failed to get microphone config: {}", e))?;

    let sample_rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let total_samples = (sample_rate as f32 * duration_secs) as usize;

    let samples = Arc::new(std::sync::Mutex::new(Vec::<i16>::with_capacity(
        total_samples,
    )));
    let samples_clone = Arc::clone(&samples);
    let cancel_clone = Arc::clone(&cancel);

    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => {
            device.build_input_stream(
                &config.into(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    if cancel_clone.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut buf = samples_clone.lock().unwrap_or_else(|e| e.into_inner());
                    if buf.len() >= total_samples {
                        return;
                    }
                    // Mix to mono
                    for chunk in data.chunks(channels) {
                        let mono = chunk.iter().sum::<f32>() / channels as f32;
                        // Avoid clipping and convert to i16
                        let val = (mono * 32768.0).clamp(-32768.0, 32767.0);
                        buf.push(val as i16);
                    }
                },
                |err| eprintln!("Microphone stream error: {}", err),
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let samples_clone2 = Arc::clone(&samples);
            let cancel_clone2 = Arc::clone(&cancel);
            device.build_input_stream(
                &config.into(),
                move |data: &[i16], _: &cpal::InputCallbackInfo| {
                    if cancel_clone2.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut buf = samples_clone2.lock().unwrap_or_else(|e| e.into_inner());
                    if buf.len() >= total_samples {
                        return;
                    }
                    for chunk in data.chunks(channels) {
                        let mono: i32 =
                            chunk.iter().map(|&s| s as i32).sum::<i32>() / channels as i32;
                        buf.push(mono as i16);
                    }
                },
                |err| eprintln!("Microphone stream error: {}", err),
                None,
            )
        }
        cpal::SampleFormat::I32 => {
            let samples_clone3 = Arc::clone(&samples);
            let cancel_clone3 = Arc::clone(&cancel);
            device.build_input_stream(
                &config.into(),
                move |data: &[i32], _: &cpal::InputCallbackInfo| {
                    if cancel_clone3.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut buf = samples_clone3.lock().unwrap_or_else(|e| e.into_inner());
                    if buf.len() >= total_samples {
                        return;
                    }
                    for chunk in data.chunks(channels) {
                        let mono: i64 =
                            chunk.iter().map(|&s| (s >> 16) as i64).sum::<i64>() / channels as i64;
                        buf.push(mono.clamp(i16::MIN as i64, i16::MAX as i64) as i16);
                    }
                },
                |err| eprintln!("Microphone stream error: {}", err),
                None,
            )
        }
        cpal::SampleFormat::U8 => {
            let samples_clone4 = Arc::clone(&samples);
            let cancel_clone4 = Arc::clone(&cancel);
            device.build_input_stream(
                &config.into(),
                move |data: &[u8], _: &cpal::InputCallbackInfo| {
                    if cancel_clone4.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut buf = samples_clone4.lock().unwrap_or_else(|e| e.into_inner());
                    if buf.len() >= total_samples {
                        return;
                    }
                    for chunk in data.chunks(channels) {
                        let mono: i32 = chunk
                            .iter()
                            .map(|&s| ((s as i32) - 128) * 256)
                            .sum::<i32>()
                            / channels as i32;
                        buf.push(mono.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
                    }
                },
                |err| eprintln!("Microphone stream error: {}", err),
                None,
            )
        }
        other => {
            return Err(format!("Unsupported sample format: {:?}", other));
        }
    }
    .map_err(|e| format!("Failed to build input stream: {}", e))?;

    stream
        .play()
        .map_err(|e| format!("Failed to start recording: {}", e))?;

    // Wait for recording to complete or cancel
    let start = std::time::Instant::now();
    let duration = std::time::Duration::from_secs_f32(duration_secs + 0.5); // small buffer
    while start.elapsed() < duration {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let current_len = samples.lock().unwrap_or_else(|e| e.into_inner()).len();
        if current_len >= total_samples {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    drop(stream);

    let recorded = match Arc::try_unwrap(samples) {
        Ok(mutex) => mutex.into_inner().unwrap_or_default(),
        Err(arc) => arc.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    };

    if recorded.len() < (sample_rate as usize) {
        return Err("Recording too short. Please try again.".to_string());
    }

    Ok((recorded, sample_rate))
}

// ────────────────── Tauri commands ─────────────────────────────────

/// Global cancel flag for the recording thread.
static CANCEL_FLAG: std::sync::LazyLock<Arc<AtomicBool>> =
    std::sync::LazyLock::new(|| Arc::new(AtomicBool::new(false)));

/// Mutual-exclusion flag preventing concurrent `shazam_recognize` invocations
/// from clobbering `CANCEL_FLAG` or opening duplicate microphone streams.
static IS_RECORDING: AtomicBool = AtomicBool::new(false);

struct ActiveRecognitionGuard;

impl Drop for ActiveRecognitionGuard {
    fn drop(&mut self) {
        IS_RECORDING.store(false, Ordering::Release);
    }
}

/// Record from microphone, generate fingerprint, and recognize the song.
#[tauri::command]
pub async fn shazam_recognize(app: tauri::AppHandle) -> Result<Option<ShazamResult>, String> {
    if IS_RECORDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("Shazam recognition is already in progress.".to_string());
    }

    tauri::async_runtime::spawn_blocking(move || {
        let _guard = ActiveRecognitionGuard;
        CANCEL_FLAG.store(false, Ordering::Release);

        let duration = recording_duration_secs();
        if shazam_debug_enabled() {
            eprintln!("[shazam] recording for {} seconds", duration);
        }

        // Emit listening state
        crate::emit_all(&app, "shazam-state", "listening");

        let outcome: Result<Option<ShazamResult>, String> = (|| {
            // Record from microphone (default 8s, override via OMNI_SHAZAM_DURATION)
            let (raw_samples, device_rate) =
                record_from_microphone(duration, Arc::clone(&*CANCEL_FLAG))?;

            if CANCEL_FLAG.load(Ordering::Acquire) {
                return Err("Recognition cancelled".to_string());
            }

            if !has_audible_signal(&raw_samples) {
                return Err(
                    "Recording appears to be silent. Please check your microphone permission and try again in a quieter environment or closer to the speaker.".to_string(),
                );
            }

            // Emit processing state
            crate::emit_all(&app, "shazam-state", "processing");

            // Resample to 16kHz because songrec-lib FFT expects it
            let samples_16k = resample_to_16k(&raw_samples, device_rate);

            // Recognize in a dedicated thread to escape Tauri's tokio context
            // because songrec uses reqwest::blocking which panics inside tokio.
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(recognize_and_parse(&samples_16k, 16000));
            });

            rx.recv()
                .map_err(|e| format!("Worker thread panicked: {}", e))?
        })();

        // Always emit a terminal state so no listener stays stuck in "listening" / "processing".
        match &outcome {
            Ok(Some(_)) => crate::emit_all(&app, "shazam-state", "done"),
            Ok(None) => crate::emit_all(&app, "shazam-state", "idle"),
            Err(msg) if msg.contains("cancelled") || CANCEL_FLAG.load(Ordering::Acquire) => {
                crate::emit_all(&app, "shazam-state", "idle");
            }
            Err(_) => crate::emit_all(&app, "shazam-state", "error"),
        }

        outcome
    })
    .await
    .unwrap_or_else(|_| {
        IS_RECORDING.store(false, Ordering::Release);
        Err("Task panicked".to_string())
    })
}

/// Cancel an in-progress recognition.
#[tauri::command]
pub fn shazam_stop() -> Result<(), String> {
    CANCEL_FLAG.store(true, Ordering::Release);
    Ok(())
}

// ───────────────────────────── Tests ───────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classify_all_api_requests_failed() {
        let err = "Network error: All API requests failed";
        assert_eq!(
            classify_recognition_error(err),
            "Shazam's recognition service is unreachable right now. Please check your internet connection, VPN, or proxy settings and try again."
        );
    }

    #[test]
    fn classify_other_error() {
        let err = "JSON parse error";
        assert_eq!(
            classify_recognition_error(err),
            "Recognition failed: JSON parse error"
        );
    }

    #[test]
    fn transient_network_error_detection() {
        assert!(is_transient_network_error("All API requests failed"));
        assert!(is_transient_network_error("error sending request for url"));
        assert!(is_transient_network_error("HTTP error: 503"));
        assert!(is_transient_network_error("operation timed out"));
        assert!(!is_transient_network_error("No track found in response"));
        assert!(!is_transient_network_error("JSON parse error"));
    }

    #[test]
    fn resample_to_16k_identity() {
        let samples: Vec<i16> = vec![100, 200, 300, 400];
        assert_eq!(resample_to_16k(&samples, 16000), samples);
    }

    #[test]
    fn resample_to_16k_downsample_averages_and_build_signature_pads_tail() {
        // Constant DC signal at 48 kHz (3:1 downsample) must stay exact
        let samples_48k = vec![1200i16; 300];
        let down = resample_to_16k(&samples_48k, 48000);
        assert_eq!(down.len(), 100);
        assert!(down.iter().all(|&s| (s - 1200).abs() <= 1));

        // Non-128-multiple buffer must not panic inside build_signature
        let _sig = build_signature(&down, 16000);
    }

    #[test]
    fn extract_track_prefers_top_level_then_matches() {
        let top = json!({
            "track": { "title": "Top Level", "subtitle": "Artist A" },
            "matches": [{ "track": { "title": "Match", "subtitle": "Artist B" } }]
        });
        assert_eq!(
            extract_track(&top)
                .and_then(|t| t.get("title"))
                .and_then(|v| v.as_str()),
            Some("Top Level")
        );

        let matches_only = json!({
            "matches": [
                { "track": { "title": "First Match", "subtitle": "Artist C" } },
                { "track": { "title": "Second Match", "subtitle": "Artist D" } }
            ]
        });
        assert_eq!(
            extract_track(&matches_only)
                .and_then(|t| t.get("title"))
                .and_then(|v| v.as_str()),
            Some("First Match")
        );

        let empty = json!({ "tagid": "abc" });
        assert!(extract_track(&empty).is_none());
    }
}
