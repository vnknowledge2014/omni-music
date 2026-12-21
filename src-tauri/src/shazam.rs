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

/// True when `name` looks like a Bluetooth headset/earbuds mic (or matches the
/// active default output device name, which forces HFP/SCO downgrade and ENC).
fn is_likely_headset_or_bt_mic(name: &str, default_output_name: Option<&str>) -> bool {
    if default_output_name.is_some_and(|out| out.eq_ignore_ascii_case(name.trim())) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    [
        "airpods",
        "bluetooth",
        "hands-free",
        "headset",
        "earbuds",
        "buds",
        "wh-1000",
        "wf-1000",
        "w820",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_likely_virtual_input(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "blackhole",
        "soundflower",
        "loopback",
        "virtual",
        "vb-cable",
        "teams audio",
        "zoomaudio",
        "iphone",
        "continuity",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_likely_builtin_mic(name: &str) -> bool {
    if is_likely_virtual_input(name) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    [
        "macbook",
        "built-in",
        "internal",
        "mac mini",
        "imac",
        "studio display",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

/// Order input devices for Shazam recognition.
///
/// - When `preferred` matches an available device (case-insensitive), it goes first.
/// - Otherwise (auto), avoids Bluetooth headsets sharing the active output device
///   name and virtual audio devices, preferring built-in / physical mics first while
///   retaining every available device as fallback.
fn rank_input_device_names(
    available: &[String],
    default_input: Option<&str>,
    default_output: Option<&str>,
    preferred: Option<&str>,
) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for raw in available {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !unique.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
            unique.push(trimmed.to_string());
        }
    }

    let mut ranked: Vec<String> = Vec::with_capacity(unique.len());
    let push_if_new = |out: &mut Vec<String>, cand: &str| {
        if !out.iter().any(|e| e.eq_ignore_ascii_case(cand)) {
            out.push(cand.to_string());
        }
    };

    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(matched) = unique.iter().find(|n| n.eq_ignore_ascii_case(pref)) {
            push_if_new(&mut ranked, matched);
        }
    } else if let Some(def_in) = default_input.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(matched) = unique.iter().find(|n| n.eq_ignore_ascii_case(def_in)) {
            if !is_likely_headset_or_bt_mic(matched, default_output)
                && !is_likely_virtual_input(matched)
            {
                push_if_new(&mut ranked, matched);
            }
        }
    }

    for name in &unique {
        if is_likely_builtin_mic(name) {
            push_if_new(&mut ranked, name);
        }
    }
    for name in &unique {
        if !is_likely_virtual_input(name) && !is_likely_headset_or_bt_mic(name, default_output) {
            push_if_new(&mut ranked, name);
        }
    }
    if let Some(def_in) = default_input.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(matched) = unique.iter().find(|n| n.eq_ignore_ascii_case(def_in)) {
            push_if_new(&mut ranked, matched);
        }
    }
    for name in &unique {
        push_if_new(&mut ranked, name);
    }
    ranked
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SignalMetrics {
    mean_abs: f64,
    peak: i16,
    best_window_mean_abs: f64,
    is_all_zero: bool,
}

fn analyze_signal(samples: &[i16], sample_rate: u32) -> SignalMetrics {
    if samples.is_empty() {
        return SignalMetrics {
            mean_abs: 0.0,
            peak: 0,
            best_window_mean_abs: 0.0,
            is_all_zero: true,
        };
    }

    let mut sum_abs: u64 = 0;
    let mut peak: i16 = 0;
    for &s in samples {
        let abs_val = i32::from(s).abs().min(i32::from(i16::MAX)) as i16;
        if abs_val > peak {
            peak = abs_val;
        }
        sum_abs = sum_abs.saturating_add(abs_val as u64);
    }

    let window_len = (sample_rate / 2).max(1) as usize;
    let mut best_window_mean_abs = 0.0f64;
    for chunk in samples.chunks(window_len) {
        if chunk.is_empty() {
            continue;
        }
        let win_sum: u64 = chunk
            .iter()
            .map(|&s| i32::from(s).abs().min(i32::from(i16::MAX)) as u64)
            .sum();
        let win_mean = win_sum as f64 / chunk.len() as f64;
        if win_mean > best_window_mean_abs {
            best_window_mean_abs = win_mean;
        }
    }

    SignalMetrics {
        mean_abs: sum_abs as f64 / samples.len() as f64,
        peak,
        best_window_mean_abs,
        is_all_zero: peak == 0,
    }
}

fn has_audible_signal_metrics(m: &SignalMetrics) -> bool {
    m.peak >= 120 && (m.mean_abs > 35.0 || m.best_window_mean_abs > 55.0)
}

/// Returns true if the recorded samples contain a non-silent signal.
/// A completely flat / near-zero recording cannot be recognized and should
/// be reported to the user instead of wasting a network round-trip.
fn has_audible_signal(samples: &[i16]) -> bool {
    has_audible_signal_metrics(&analyze_signal(samples, 16_000))
}

fn format_silent_recording_error(tried_devices: &[String], metrics: &SignalMetrics) -> String {
    let device_label = if tried_devices.is_empty() {
        "default microphone".to_string()
    } else {
        tried_devices
            .iter()
            .map(|d| format!("\"{d}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };

    if metrics.is_all_zero {
        format!(
            "No audio samples received from {device_label} (all zeros). Please check macOS Microphone permission, hardware mute, or switch to a different input device."
        )
    } else {
        format!(
            "Recording from {device_label} was too quiet (peak {}/32767). Check Input Volume, move closer to the external speaker, or switch microphone (audio inside closed headphones cannot be picked up by an external mic).",
            metrics.peak
        )
    }
}

fn should_refresh_output_after_recording(
    tried_devices: &[String],
    default_output: Option<&str>,
) -> bool {
    tried_devices
        .iter()
        .any(|name| is_likely_headset_or_bt_mic(name, default_output))
}

struct StreamStopGuard(Option<cpal::Stream>);

impl Drop for StreamStopGuard {
    fn drop(&mut self) {
        if let Some(stream) = self.0.take() {
            let _ = stream.pause();
            drop(stream);
        }
    }
}

struct OutputRefreshGuard<'a> {
    app: &'a tauri::AppHandle,
    needs_refresh: bool,
}

impl Drop for OutputRefreshGuard<'_> {
    fn drop(&mut self) {
        if self.needs_refresh {
            use tauri::Manager;
            if let Some(engine) = self.app.try_state::<crate::audio_engine::AudioEngine>() {
                let _ = engine.refresh_output_device(std::time::Duration::from_millis(700));
            }
        }
    }
}

fn resolve_input_device(
    host: &cpal::Host,
    preferred_name: Option<&str>,
) -> Result<(cpal::Device, String), String> {
    let target_opt = preferred_name.map(str::trim).filter(|s| !s.is_empty());

    // Always prefer `host.default_input_device()` when it matches the request:
    // in `cpal 0.15.3` on macOS, `default_input_device()` sets `is_default = true`,
    // avoiding the `_disconnect_listener` `Arc` cycle that keeps non-default
    // `AudioUnit` instances alive (and pins Bluetooth headsets in 16 kHz HFP/SCO).
    if let Some(default_dev) = host.default_input_device() {
        let default_name = default_dev
            .name()
            .unwrap_or_else(|_| "Default Microphone".to_string());
        match target_opt {
            None => return Ok((default_dev, default_name)),
            Some(target) if default_name.eq_ignore_ascii_case(target) => {
                return Ok((default_dev, default_name));
            }
            Some(_) => {}
        }
    } else if target_opt.is_none() {
        return Err("No microphone detected. Please connect a microphone.".to_string());
    }

    if let Some(target) = target_opt {
        if let Ok(devices) = host.input_devices() {
            for dev in devices {
                if let Ok(name) = dev.name() {
                    if name.eq_ignore_ascii_case(target) {
                        return Ok((dev, name));
                    }
                }
            }
        }
        return Err(format!("Microphone \"{target}\" is no longer available."));
    }

    Err("No microphone detected. Please connect a microphone.".to_string())
}

fn emit_shazam_level(
    app: &tauri::AppHandle,
    level: f32,
    peak: i16,
    device: &str,
    devices: &[String],
    duration_secs: f32,
) {
    crate::emit_all(
        app,
        "shazam-level",
        serde_json::json!({
            "level": level.clamp(0.0, 1.0),
            "peak": peak,
            "device": device,
            "devices": devices,
            "duration_secs": duration_secs,
        }),
    );
}

/// Record audio from the chosen input device for `duration_secs`.
/// Returns `(mono_i16_samples, sample_rate, device_name)`.
fn record_from_microphone(
    app: &tauri::AppHandle,
    device_name: Option<&str>,
    available_names: &[String],
    duration_secs: f32,
    cancel: Arc<AtomicBool>,
    allow_early_zero_bail: bool,
) -> Result<(Vec<i16>, u32, String), String> {
    let host = cpal::default_host();
    let (device, chosen_name) = resolve_input_device(&host, device_name)?;

    let config = device
        .default_input_config()
        .map_err(|e| format!("Failed to get microphone config for \"{chosen_name}\": {e}"))?;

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
    .map_err(|e| format!("Failed to build input stream for \"{chosen_name}\": {e}"))?;

    let stream_guard = StreamStopGuard(Some(stream));
    stream_guard
        .0
        .as_ref()
        .expect("stream guard holds active stream")
        .play()
        .map_err(|e| format!("Failed to start recording from \"{chosen_name}\": {e}"))?;

    emit_shazam_level(app, 0.0, 0, &chosen_name, available_names, duration_secs);

    // Wait for recording to complete or cancel, emitting live level snapshots ~10Hz.
    let start = std::time::Instant::now();
    let mut last_level_emit = start;
    let duration = std::time::Duration::from_secs_f32(duration_secs + 0.5); // small buffer
    let meter_window = (sample_rate / 10).max(1) as usize;
    while start.elapsed() < duration {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let now = std::time::Instant::now();
        let should_emit = now.saturating_duration_since(last_level_emit)
            >= std::time::Duration::from_millis(100);
        let (current_len, recent_rms, recent_peak, all_zero_so_far) = {
            let buf = samples.lock().unwrap_or_else(|e| e.into_inner());
            let len = buf.len();
            if should_emit || (allow_early_zero_bail && start.elapsed() >= std::time::Duration::from_secs(2) && len >= sample_rate as usize) {
                let tail_start = len.saturating_sub(meter_window);
                let tail = &buf[tail_start..];
                let mut sum_sq = 0.0f64;
                let mut pk: i16 = 0;
                for &s in tail {
                    let abs_val = i32::from(s).abs().min(i32::from(i16::MAX)) as i16;
                    if abs_val > pk {
                        pk = abs_val;
                    }
                    let sf = s as f64;
                    sum_sq += sf * sf;
                }
                let rms = if tail.is_empty() {
                    0.0
                } else {
                    (sum_sq / tail.len() as f64).sqrt()
                };
                let all_zero = allow_early_zero_bail
                    && start.elapsed() >= std::time::Duration::from_secs(2)
                    && len >= sample_rate as usize
                    && buf.iter().all(|&s| s == 0);
                (len, rms, pk, all_zero)
            } else {
                (len, 0.0, 0, false)
            }
        };

        if should_emit {
            last_level_emit = now;
            let level = ((recent_rms / 6000.0).sqrt() as f32).clamp(0.0, 1.0);
            emit_shazam_level(
                app,
                level,
                recent_peak,
                &chosen_name,
                available_names,
                duration_secs,
            );
        }

        if all_zero_so_far {
            break;
        }
        if current_len >= total_samples {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    drop(stream_guard);

    let recorded = match Arc::try_unwrap(samples) {
        Ok(mutex) => mutex.into_inner().unwrap_or_default(),
        // If `cpal` retained the callback on a non-default device `Arc` cycle,
        // move out the recorded buffer instead of cloning ~800 KB and leaking it.
        Err(arc) => std::mem::take(&mut *arc.lock().unwrap_or_else(|e| e.into_inner())),
    };

    if recorded.len() < (sample_rate as usize) {
        return Err(format!(
            "Recording from \"{chosen_name}\" was too short. Please try again."
        ));
    }

    Ok((recorded, sample_rate, chosen_name))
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
pub async fn shazam_recognize(
    app: tauri::AppHandle,
    device_name: Option<String>,
) -> Result<Option<ShazamResult>, String> {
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

        let host = cpal::default_host();
        let available_names: Vec<String> = host
            .input_devices()
            .map(|devs| devs.filter_map(|d| d.name().ok()).collect())
            .unwrap_or_default();
        let default_input = host.default_input_device().and_then(|d| d.name().ok());
        let default_output = host.default_output_device().and_then(|d| d.name().ok());
        let candidates = rank_input_device_names(
            &available_names,
            default_input.as_deref(),
            default_output.as_deref(),
            device_name.as_deref(),
        );
        let max_attempts = candidates.len().clamp(1, 2);

        // Emit listening state
        crate::emit_all(&app, "shazam-state", "listening");

        let mut last_active_device = String::new();
        let outcome: Result<Option<ShazamResult>, String> = (|| {
            let mut tried_devices: Vec<String> = Vec::new();
            let mut last_open_error: Option<String> = None;
            let mut last_metrics: Option<SignalMetrics> = None;
            let mut chosen_recording: Option<(Vec<i16>, u32)> = None;
            // Ensures CoreAudio drops & renegotiates Bluetooth A2DP stereo right
            // after mic capture finishes (even on error, cancel, or panic).
            let mut refresh_guard = OutputRefreshGuard {
                app: &app,
                needs_refresh: false,
            };

            for attempt_idx in 0..max_attempts {
                if CANCEL_FLAG.load(Ordering::Acquire) {
                    return Err("Recognition cancelled".to_string());
                }
                let target_name = candidates.get(attempt_idx).map(String::as_str);
                if target_name
                    .is_some_and(|n| is_likely_headset_or_bt_mic(n, default_output.as_deref()))
                {
                    refresh_guard.needs_refresh = true;
                }
                let has_fallback = attempt_idx + 1 < max_attempts;
                match record_from_microphone(
                    &app,
                    target_name,
                    &available_names,
                    duration,
                    Arc::clone(&*CANCEL_FLAG),
                    has_fallback,
                ) {
                    Ok((raw_samples, device_rate, used_name)) => {
                        if is_likely_headset_or_bt_mic(&used_name, default_output.as_deref()) {
                            refresh_guard.needs_refresh = true;
                        }
                        if CANCEL_FLAG.load(Ordering::Acquire) {
                            return Err("Recognition cancelled".to_string());
                        }
                        last_active_device = used_name.clone();
                        tried_devices.push(used_name);
                        let metrics = analyze_signal(&raw_samples, device_rate);
                        if has_audible_signal_metrics(&metrics) {
                            chosen_recording = Some((raw_samples, device_rate));
                            break;
                        }
                        if shazam_debug_enabled() {
                            eprintln!(
                                "[shazam] silent recording on {:?}: {:?}",
                                tried_devices.last(),
                                metrics
                            );
                        }
                        last_metrics = Some(metrics);
                    }
                    Err(e) => {
                        if CANCEL_FLAG.load(Ordering::Acquire) {
                            return Err("Recognition cancelled".to_string());
                        }
                        if let Some(name) = target_name {
                            tried_devices.push(name.to_string());
                        }
                        last_open_error = Some(e);
                    }
                }
            }

            if should_refresh_output_after_recording(&tried_devices, default_output.as_deref()) {
                refresh_guard.needs_refresh = true;
            }
            drop(refresh_guard);

            let Some((raw_samples, device_rate)) = chosen_recording else {
                if let Some(metrics) = last_metrics {
                    return Err(format_silent_recording_error(&tried_devices, &metrics));
                }
                return Err(last_open_error.unwrap_or_else(|| {
                    "No microphone detected. Please connect a microphone.".to_string()
                }));
            };

            // Emit processing state
            crate::emit_all(&app, "shazam-state", "processing");
            emit_shazam_level(
                &app,
                0.0,
                0,
                &last_active_device,
                &available_names,
                duration,
            );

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

        // Always settle the live meter and emit a terminal state so no listener stays stuck.
        emit_shazam_level(
            &app,
            0.0,
            0,
            &last_active_device,
            &available_names,
            duration,
        );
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

    #[test]
    fn rank_input_devices_prefers_builtin_over_active_bluetooth_headset() {
        let available = vec![
            "EDIFIER W820NB".to_string(),
            "MacBook Pro Microphone".to_string(),
        ];
        assert_eq!(
            rank_input_device_names(
                &available,
                Some("EDIFIER W820NB"),
                Some("EDIFIER W820NB"),
                None
            ),
            vec![
                "MacBook Pro Microphone".to_string(),
                "EDIFIER W820NB".to_string()
            ]
        );

        // Explicit user selection overrides auto heuristic.
        assert_eq!(
            rank_input_device_names(
                &available,
                Some("MacBook Pro Microphone"),
                Some("EDIFIER W820NB"),
                Some("edifier w820nb")
            ),
            vec![
                "EDIFIER W820NB".to_string(),
                "MacBook Pro Microphone".to_string()
            ]
        );

        // Non-BT external USB mic set as default stays first in auto mode.
        let with_usb = vec![
            "MacBook Pro Microphone".to_string(),
            "Blue Yeti".to_string(),
            "BlackHole 2ch".to_string(),
        ];
        assert_eq!(
            rank_input_device_names(
                &with_usb,
                Some("Blue Yeti"),
                Some("MacBook Pro Speakers"),
                None
            )
            .first()
            .map(String::as_str),
            Some("Blue Yeti")
        );
    }

    #[test]
    fn analyze_signal_distinguishes_all_zero_warmup_and_audible_audio() {
        let all_zero = vec![0i16; 16_000];
        let zero_metrics = analyze_signal(&all_zero, 16_000);
        assert!(zero_metrics.is_all_zero);
        assert!(!has_audible_signal_metrics(&zero_metrics));

        // 1.5s of zeros (e.g. Bluetooth SCO warmup) followed by 0.5s of audible signal
        let mut with_warmup = vec![0i16; 24_000];
        with_warmup.extend(std::iter::repeat_n(200i16, 8_000));
        let warmup_metrics = analyze_signal(&with_warmup, 16_000);
        assert!(!warmup_metrics.is_all_zero);
        assert_eq!(warmup_metrics.peak, 200);
        assert!(warmup_metrics.best_window_mean_abs >= 200.0);
        assert!(has_audible_signal_metrics(&warmup_metrics));

        // Quiet hiss below peak threshold stays non-audible.
        let quiet = vec![40i16; 16_000];
        assert!(!has_audible_signal_metrics(&analyze_signal(&quiet, 16_000)));
    }

    #[test]
    fn format_silent_recording_error_names_device_and_zero_vs_low_signal() {
        let devices = vec![
            "MacBook Pro Microphone".to_string(),
            "EDIFIER W820NB".to_string(),
        ];
        let zero_err = format_silent_recording_error(
            &devices,
            &SignalMetrics {
                mean_abs: 0.0,
                peak: 0,
                best_window_mean_abs: 0.0,
                is_all_zero: true,
            },
        );
        assert!(zero_err.contains("MacBook Pro Microphone"));
        assert!(zero_err.contains("EDIFIER W820NB"));
        assert!(zero_err.contains("all zeros"));

        let quiet_err = format_silent_recording_error(
            &["EDIFIER W820NB".to_string()],
            &SignalMetrics {
                mean_abs: 12.0,
                peak: 95,
                best_window_mean_abs: 20.0,
                is_all_zero: false,
            },
        );
        assert!(quiet_err.contains("EDIFIER W820NB"));
        assert!(quiet_err.contains("95/32767"));
        assert!(quiet_err.contains("headphones"));
    }

    #[test]
    fn should_refresh_output_only_when_headset_or_bt_mic_was_used() {
        assert!(should_refresh_output_after_recording(
            &["EDIFIER W820NB".to_string()],
            Some("EDIFIER W820NB")
        ));
        assert!(should_refresh_output_after_recording(
            &["AirPods Pro".to_string()],
            Some("MacBook Pro Speakers")
        ));
        assert!(!should_refresh_output_after_recording(
            &["MacBook Pro Microphone".to_string()],
            Some("EDIFIER W820NB")
        ));
        assert!(!should_refresh_output_after_recording(
            &[],
            Some("EDIFIER W820NB")
        ));
    }
}
