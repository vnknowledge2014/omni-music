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

// ──────────────────── Resampling ───────────────────────────────────

/// Simple linear interpolation resampler from `src_rate` → 16000 Hz.
fn resample_to_16k(samples: &[i16], src_rate: u32) -> Vec<i16> {
    if src_rate == 16000 {
        return samples.to_vec();
    }

    let ratio = src_rate as f64 / 16000.0;
    let output_len = (samples.len() as f64 / ratio) as usize;
    let mut output = Vec::with_capacity(output_len);

    for i in 0..output_len {
        let src_idx = i as f64 * ratio;
        let idx = src_idx as usize;
        let frac = (src_idx - idx as f64) as f32;

        let s0 = samples[idx.min(samples.len() - 1)] as f32;
        let s1 = samples[(idx + 1).min(samples.len() - 1)] as f32;
        output.push((s0 + frac * (s1 - s0)) as i16);
    }

    output
}

// ─────────────────── Microphone capture ────────────────────────────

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

/// Record from microphone, generate fingerprint, and recognize the song.
#[tauri::command]
pub async fn shazam_recognize(app: tauri::AppHandle) -> Result<Option<ShazamResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        CANCEL_FLAG.store(false, Ordering::Relaxed);

        // Emit listening state
        crate::emit_all(&app, "shazam-state", "listening");

        // Record ~5 seconds from microphone
        let (raw_samples, device_rate) = record_from_microphone(5.0, Arc::clone(&*CANCEL_FLAG))?;

        if CANCEL_FLAG.load(Ordering::Relaxed) {
            return Err("Recognition cancelled".to_string());
        }

        // Emit processing state
        crate::emit_all(&app, "shazam-state", "processing");

        // Resample to 16kHz because songrec-lib FFT expects it
        let mut samples_16k = resample_to_16k(&raw_samples, device_rate);

        // Pad to a multiple of 128 to prevent panic in songrec-lib's copy_from_slice
        let remainder = samples_16k.len() % 128;
        if remainder != 0 {
            samples_16k.resize(samples_16k.len() + (128 - remainder), 0);
        }

        // Use songrec to recognize in a dedicated thread to escape Tauri's tokio context
        // because songrec uses reqwest::blocking which panics inside tokio.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let config = songrec::Config::default();
            let songrec = songrec::SongRec::new(config);
            let res = songrec.recognize_from_samples(&samples_16k, 16000);
            let _ = tx.send(res);
        });

        let recog_result = match rx.recv() {
            Ok(Ok(res)) => res,
            Ok(Err(e)) => {
                let msg = e.to_string();
                if msg.contains("No track found") {
                    return Ok(None);
                }
                return Err(format!("Recognition failed: {}", msg));
            }
            Err(e) => return Err(format!("Worker thread panicked: {}", e)),
        };

        let track = match recog_result.raw_response.get("track") {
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

        // Extract ISRC from sections
        let isrc = track
            .get("isrc")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Cover art
        let cover_url = track
            .get("images")
            .and_then(|i| i.get("coverart"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Shazam URL
        let shazam_url = track
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Emit done state
        crate::emit_all(&app, "shazam-state", "done");

        Ok(Some(ShazamResult {
            title,
            artist,
            album,
            cover_url,
            shazam_url,
            isrc,
        }))
    })
    .await
    .unwrap_or_else(|_| Err("Task panicked".to_string()))
}

/// Cancel an in-progress recognition.
#[tauri::command]
pub fn shazam_stop() -> Result<(), String> {
    CANCEL_FLAG.store(true, Ordering::Relaxed);
    Ok(())
}
