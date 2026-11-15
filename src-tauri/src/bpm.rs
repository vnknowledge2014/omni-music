//! Real audio DSP tempo (BPM) estimation and metadata tag extraction.
//!
//! Previously `analyze_track` sent only the track's `title` and `artist` strings
//! to the LLM and asked it to invent a `'115 BPM • ...'` string — causing the
//! model to hallucinate wildly wrong tempos (e.g. 82 BPM for Madison Beer's
//! "bittersweet", whose true tempo is 110 BPM).
//!
//! This module measures the real tempo from the audio file (or cached YouTube
//! stream buffer) using:
//! 1. ID3 / container metadata (`TBPM` / `BPM`) via `lofty`, when present.
//! 2. Multi-band Onset Strength Envelope (low-pass percussive kick/bass +
//!    high-pass transient snare/hi-hat) + energy-gated windowing (to skip
//!    spoken/ambient music-video intros and outros) + comb-enhanced
//!    autocorrelation with a perceptual tempo prior.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::ItemKey;
use rodio::{Decoder, Source};
use tauri::Manager;

/// Target sample rate after downsampling for envelope extraction.
const TARGET_SR: u32 = 11_025;
/// Hop size in samples at `TARGET_SR` (~86.13 Hz envelope frame rate).
const HOP_SIZE: usize = 128;
/// Seconds to skip at the start of long tracks to bypass beatless/spoken intros.
const INTRO_SKIP_SECS: u64 = 25;
/// Maximum seconds of audio to analyze after skipping the intro.
const MAX_ANALYZE_SECS: u64 = 90;

/// Attempt to read an explicit BPM tag (`TBPM` / `BPM`) from an audio file's metadata.
pub fn read_tag_bpm(path: &Path) -> Option<u32> {
    let tagged = Probe::open(path).ok()?.read().ok()?;
    for tag in tagged.tags() {
        for key in [ItemKey::Bpm, ItemKey::IntegerBpm] {
            if let Some(val) = tag.get_string(&key) {
                if let Ok(parsed) = val.trim().parse::<f32>() {
                    let rounded = parsed.round() as u32;
                    if (45..=230).contains(&rounded) {
                        return Some(rounded);
                    }
                }
            }
        }
    }
    None
}

/// Decode mono `f32` samples at roughly `TARGET_SR` Hz using pure-Rust `rodio::Decoder`.
fn decode_mono_rodio(path: &Path) -> Option<(Vec<f32>, f32)> {
    let path_owned = path.to_path_buf();
    let res = std::panic::catch_unwind(move || -> Option<(Vec<f32>, f32)> {
        let file = File::open(&path_owned).ok()?;
        let reader = BufReader::new(file);
        let decoder = Decoder::new(reader).ok()?;
        let sr = decoder.sample_rate().max(1);
        let channels = decoder.channels().max(1) as usize;
        let total_dur = decoder.total_duration();

        // Only skip the intro if we know the track is at least 60s long (or file > 1.2 MB).
        let file_len = std::fs::metadata(&path_owned).map(|m| m.len()).unwrap_or(0);
        let skip_secs = match total_dur {
            Some(d) if d.as_secs() >= 65 => INTRO_SKIP_SECS,
            None if file_len >= 1_200_000 => INTRO_SKIP_SECS,
            _ => 0,
        };

        let decimate = (sr / TARGET_SR).max(1) as usize;
        let effective_sr = sr as f32 / decimate as f32;

        let skip_frames = (skip_secs as usize) * (sr as usize);
        let max_frames = (MAX_ANALYZE_SECS as usize) * (sr as usize);

        let mut mono = Vec::with_capacity(max_frames / decimate + 1024);
        let mut iter = decoder.into_iter();

        // Advance past intro samples
        let samples_to_skip = skip_frames.saturating_mul(channels);
        for _ in 0..samples_to_skip {
            if iter.next().is_none() {
                break;
            }
        }

        let mut frame_idx = 0usize;
        let mut accum = 0.0f32;
        let mut accum_count = 0usize;

        while frame_idx < max_frames {
            let mut frame_sum = 0.0f32;
            let mut ch_read = 0usize;
            for _ in 0..channels {
                if let Some(s) = iter.next() {
                    frame_sum += (s as f32) / 32768.0;
                    ch_read += 1;
                } else {
                    break;
                }
            }
            if ch_read == 0 {
                break;
            }
            accum += frame_sum / (ch_read as f32);
            accum_count += 1;
            if accum_count == decimate {
                mono.push(accum / (decimate as f32));
                accum = 0.0;
                accum_count = 0;
            }
            frame_idx += 1;
        }

        if mono.len() < (effective_sr as usize) * 8 {
            return None;
        }
        Some((mono, effective_sr))
    });
    res.ok().flatten()
}

/// Fallback decoder using `ffmpeg` (handles `.webm` / `.opus` or containers `rodio` rejects).
fn decode_mono_ffmpeg(path: &Path) -> Option<(Vec<f32>, f32)> {
    let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let skip_secs = if file_len >= 1_200_000 {
        INTRO_SKIP_SECS
    } else {
        0
    };

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-v",
        "error",
        "-ss",
        &skip_secs.to_string(),
        "-t",
        &MAX_ANALYZE_SECS.to_string(),
        "-i",
    ])
    .arg(path)
    .args([
        "-ac",
        "1",
        "-ar",
        &TARGET_SR.to_string(),
        "-f",
        "f32le",
        "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    std::thread::spawn(move || {
        use std::io::Read;
        // 44s * 16kHz * 4 bytes is ~2.8 MB; cap at 8 MB so malformed streams cannot OOM.
        let mut buf = Vec::new();
        let _ = stdout.take(8 * 1024 * 1024).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let raw = match rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(data) => {
            let _ = child.wait();
            data
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };

    let n = raw.len() / 4;
    if n < (TARGET_SR as usize) * 8 {
        return None;
    }
    let mut samples = Vec::with_capacity(n);
    for chunk in raw.chunks_exact(4) {
        let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        samples.push(if v.is_finite() { v } else { 0.0 });
    }
    Some((samples, TARGET_SR as f32))
}

/// Estimate BPM from mono `f32` audio samples at `sample_rate` Hz.
pub fn estimate_bpm_from_mono_samples(samples: &[f32], sample_rate: f32) -> Option<u32> {
    let hop = ((sample_rate / (TARGET_SR as f32)) * (HOP_SIZE as f32))
        .round()
        .max(32.0) as usize;
    let env_sr = sample_rate / (hop as f32);
    let n_frames = samples.len() / hop;
    if n_frames < 200 {
        return None;
    }

    // 1. Split into low-pass (<160 Hz kick/bass) and high-pass (>160 Hz snare/hi-hat)
    //    and compute log-compressed frame energies.
    let alpha_lp = 1.0 - (-2.0 * std::f32::consts::PI * 160.0 / sample_rate).exp();
    let mut lp = 0.0f32;
    let mut low_e = vec![0.0f32; n_frames];
    let mut high_e = vec![0.0f32; n_frames];

    for f in 0..n_frames {
        let base = f * hop;
        let mut le = 0.0f32;
        let mut he = 0.0f32;
        for i in 0..hop {
            let x = samples[base + i];
            lp += alpha_lp * (x - lp);
            let hp = x - lp;
            le += lp * lp;
            he += hp * hp;
        }
        low_e[f] = (1000.0 * (le / (hop as f32))).ln_1p();
        high_e[f] = (1000.0 * (he / (hop as f32))).ln_1p();
    }

    // 2. Half-wave rectified first-order difference (Onset Strength Envelope).
    let mut ose = vec![0.0f32; n_frames];
    for f in 1..n_frames {
        let dl = (low_e[f] - low_e[f - 1]).max(0.0);
        let dh = (high_e[f] - high_e[f - 1]).max(0.0);
        ose[f] = 1.6 * dl + 1.0 * dh;
    }

    // 3. Subtract local running mean (0.5s window) to emphasize sharp rhythmic peaks.
    let win = ((0.5 * env_sr) as usize).max(1);
    let mut clean_ose = vec![0.0f32; n_frames];
    for f in 0..n_frames {
        let start = f.saturating_sub(win);
        let end = (f + win + 1).min(n_frames);
        let sum: f32 = ose[start..end].iter().sum();
        let mean = sum / ((end - start) as f32);
        clean_ose[f] = (ose[f] - mean).max(0.0);
    }

    // 4. Segment into 12-second windows (6-second stride) and keep the top 75%
    //    highest-energy windows so beatless/spoken music-video intros are ignored.
    let w_len = ((12.0 * env_sr) as usize).min(n_frames);
    let w_step = ((6.0 * env_sr) as usize).max(1);
    let mut windows: Vec<(f32, &[f32])> = Vec::new();
    if n_frames <= w_len {
        let energy: f32 = clean_ose.iter().map(|v| v * v).sum();
        if energy > 1e-6 {
            windows.push((energy, &clean_ose[..]));
        }
    } else {
        let mut start = 0;
        while start + w_len <= n_frames {
            let seg = &clean_ose[start..start + w_len];
            let energy: f32 = seg.iter().map(|v| v * v).sum();
            if energy > 1e-6 {
                windows.push((energy, seg));
            }
            start += w_step;
        }
    }
    if windows.is_empty() {
        return None;
    }
    windows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let keep = ((windows.len() * 3) / 4).max(1);
    let top_windows = &windows[..keep];

    // 5. Normalized autocorrelation over lags corresponding to 30..=240 BPM.
    let min_lag = ((env_sr * 60.0 / 240.0) as usize).max(1);
    let max_lag = ((env_sr * 60.0 / 30.0) as usize).min(w_len / 2);
    if max_lag <= min_lag {
        return None;
    }

    let mut ac_total = vec![0.0f32; max_lag + 1];
    for &(energy, seg) in top_windows {
        let norm = energy.max(1e-6);
        let seg_len = seg.len();
        for lag in min_lag..=max_lag {
            let mut s = 0.0f32;
            for i in 0..(seg_len - lag) {
                s += seg[i] * seg[i + lag];
            }
            ac_total[lag] += s / norm;
        }
    }

    let interp_ac = |lag_f: f32| -> f32 {
        let idx = lag_f as usize;
        let frac = lag_f - (idx as f32);
        if idx >= min_lag && idx < max_lag {
            ac_total[idx] * (1.0 - frac) + ac_total[idx + 1] * frac
        } else {
            0.0
        }
    };

    // 6. Score candidate BPMs in [68.0, 175.0] at 0.5 BPM resolution using
    //    comb harmonics (1x beat, 2x half-bar, 4x bar, 0.5x eighth-note)
    //    weighted by a log-Gaussian perceptual tempo prior centered at 120 BPM.
    let mut best_bpm = 120.0f32;
    let mut best_score = -1.0f32;
    for bpm_x2 in 136..=350 {
        let bpm = (bpm_x2 as f32) * 0.5;
        let lag_f = env_sr * 60.0 / bpm;
        let comb_score = 1.00 * interp_ac(lag_f)
            + 0.65 * interp_ac(lag_f * 2.0)
            + 0.45 * interp_ac(lag_f * 4.0)
            + 0.30 * interp_ac(lag_f * 0.5);
        let log_oct = (bpm / 120.0).log2() / 0.45;
        let prior = (-0.5 * log_oct * log_oct).exp();
        let total = comb_score * prior;
        if total > best_score {
            best_score = total;
            best_bpm = bpm;
        }
    }

    Some(best_bpm.round() as u32)
}

/// Detect BPM from a local or cached-stream audio file path.
pub fn detect_bpm_from_path(path: &Path) -> Option<u32> {
    if !path.exists() {
        return None;
    }
    if let Some(tag_bpm) = read_tag_bpm(path) {
        return Some(tag_bpm);
    }
    let (samples, sr) = decode_mono_rodio(path).or_else(|| decode_mono_ffmpeg(path))?;
    estimate_bpm_from_mono_samples(&samples, sr)
}

/// Resolve the physical audio file for a track (supporting both local files and
/// active YouTube streams) and compute its BPM.
pub async fn resolve_and_detect_bpm(
    app: &tauri::AppHandle,
    track_id: Option<&str>,
    file_path: Option<&str>,
    video_id: Option<&str>,
    title: &str,
    artist: &str,
) -> Option<u32> {
    let mut resolved_file: Option<PathBuf> = None;
    let mut resolved_vid: Option<String> = video_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(fp) = file_path.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(vid) = fp.strip_prefix("yt:") {
            if resolved_vid.is_none() {
                resolved_vid = Some(vid.to_string());
            }
        } else if let Some(p) = crate::omni_resolve_path(app, fp) {
            resolved_file = Some(p);
        }
    }

    // Consult SQLite library if we still need file_path or video_id.
    if resolved_file.is_none() && resolved_vid.is_none() {
        if let Some(db_state) = app.try_state::<crate::db::DbState>() {
            if let Ok(conn) = db_state.reader() {
                let track_opt = track_id
                    .filter(|id| !id.trim().is_empty())
                    .and_then(|id| crate::db::get_track_by_id(&conn, id).ok().flatten())
                    .or_else(|| {
                        let all = crate::db::get_all_tracks(&conn).ok()?;
                        all.into_iter().find(|t| {
                            t.title.eq_ignore_ascii_case(title)
                                && (artist.is_empty() || t.artist.eq_ignore_ascii_case(artist))
                        })
                    });

                if let Some(t) = track_opt {
                    if let Some(vid) = t.video_id.filter(|v| !v.is_empty()) {
                        resolved_vid = Some(vid);
                    } else if let Some(vid) = t.file_path.strip_prefix("yt:") {
                        resolved_vid = Some(vid.to_string());
                    } else {
                        let p = PathBuf::from(&t.file_path);
                        if p.exists() {
                            resolved_file = Some(p);
                        }
                    }
                }
            }
        }
    }

    // Also check active playback state if still unresolved.
    if resolved_file.is_none() && resolved_vid.is_none() {
        if let Some(pb) = app.try_state::<crate::playback_sync::PlaybackSyncState>() {
            if let Ok(guard) = pb.snapshot.lock() {
                if let Some(ref snap) = *guard {
                    if let Some(ref ct) = snap.track {
                        if let Some(vid) = ct
                            .get("video_id")
                            .or_else(|| ct.get("videoId"))
                            .and_then(|v| v.as_str())
                        {
                            if !vid.is_empty() {
                                resolved_vid = Some(vid.to_string());
                            }
                        }
                        if resolved_vid.is_none() {
                            if let Some(fp) = ct
                                .get("file_path")
                                .or_else(|| ct.get("filePath"))
                                .and_then(|v| v.as_str())
                            {
                                if let Some(vid) = fp.strip_prefix("yt:") {
                                    resolved_vid = Some(vid.to_string());
                                } else {
                                    let p = PathBuf::from(fp);
                                    if p.exists() {
                                        resolved_file = Some(p);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // If this is a YouTube stream, check for a local fingerprint match or wait briefly
    // for the temp stream buffer to accumulate enough audio to analyze the body of the song.
    if resolved_file.is_none() {
        if let Some(ref vid) = resolved_vid {
            if let Some((_, local_path)) = crate::worker::get_cached_stream_match(app, vid) {
                let p = PathBuf::from(local_path);
                if p.exists() {
                    resolved_file = Some(p);
                }
            }
            if resolved_file.is_none() {
                // Poll up to ~8 seconds while the stream is actively buffering so we have
                // at least ~1.8 MB (or completed download) before running DSP beat tracking.
                for _ in 0..32 {
                    if let Some(p) = crate::streamer::find_temp_stream(vid) {
                        let still_writing = crate::stream_buffer::lookup(&p).is_some();
                        let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                        if (!still_writing && len > 256 * 1024) || len >= 1_800_000 {
                            resolved_file = Some(p);
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                if resolved_file.is_none() {
                    resolved_file = crate::streamer::find_temp_stream(vid);
                }
            }
        }
    }

    let path = resolved_file?;
    tokio::task::spawn_blocking(move || detect_bpm_from_path(&path))
        .await
        .ok()
        .flatten()
}

/// Ensure the `vibe` string in the AI analysis JSON starts with the real measured BPM
/// (e.g. `"110 BPM • Dreamy • Synth-Pop"`) instead of a hallucinated number.
pub fn enforce_bpm_in_vibe(vibe: &str, bpm: u32) -> String {
    let parts: Vec<&str> = vibe
        .split('•')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let mut descriptor_parts: Vec<&str> = Vec::new();
    for part in parts {
        if part.to_ascii_lowercase().contains("bpm") {
            continue;
        }
        descriptor_parts.push(part);
    }

    if descriptor_parts.is_empty() {
        format!("{} BPM • Balanced • Modern", bpm)
    } else {
        format!("{} BPM • {}", bpm, descriptor_parts.join(" • "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generate a synthetic kick+snare pulse train at `target_bpm` and verify
    /// that `estimate_bpm_from_mono_samples` recovers the exact tempo.
    #[test]
    fn test_synthetic_click_tracks_recover_exact_bpm() {
        let sr = 11_025.0f32;
        let duration_secs = 30.0f32;
        let n_samples = (sr * duration_secs) as usize;

        for &target_bpm in &[90u32, 110, 120, 128, 140] {
            let mut samples = vec![0.0f32; n_samples];
            let beat_period = 60.0 / (target_bpm as f32);
            let mut t = 0.2f32;
            let mut beat_idx = 0usize;
            while t + 0.08 < duration_secs {
                let start = (t * sr) as usize;
                let pulse_len = (0.04 * sr) as usize;
                // Alternate low-frequency kick (80 Hz) and higher snare burst (400 Hz)
                let freq = if beat_idx % 2 == 0 { 80.0 } else { 400.0 };
                for i in 0..pulse_len {
                    let env = (-8.0 * (i as f32) / (pulse_len as f32)).exp();
                    let phase = 2.0 * std::f32::consts::PI * freq * (i as f32) / sr;
                    samples[start + i] += 0.8 * env * phase.sin();
                }
                t += beat_period;
                beat_idx += 1;
            }

            let detected =
                estimate_bpm_from_mono_samples(&samples, sr).expect("should detect BPM");
            assert!(
                (detected as i32 - target_bpm as i32).abs() <= 1,
                "expected ~{} BPM, got {} BPM",
                target_bpm,
                detected
            );
        }
    }

    #[test]
    fn test_enforce_bpm_in_vibe_replaces_hallucinated_number() {
        assert_eq!(
            enforce_bpm_in_vibe("82 BPM • Dreamy • Atmospheric", 110),
            "110 BPM • Dreamy • Atmospheric"
        );
        assert_eq!(
            enforce_bpm_in_vibe("Dreamy • Atmospheric", 110),
            "110 BPM • Dreamy • Atmospheric"
        );
    }

    #[test]
    fn test_real_bittersweet_stream_if_present() {
        if let Some(path) = crate::streamer::find_temp_stream("YcpMVsvK8pk") {
            let bpm = detect_bpm_from_path(&path).expect("should detect BPM from bittersweet");
            assert!(
                (bpm as i32 - 110).abs() <= 2,
                "Madison Beer - bittersweet should be ~110 BPM, got {} BPM",
                bpm
            );
        }
    }
}
