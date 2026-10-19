#![allow(dead_code)]
#![allow(unused_assignments)]
//! Native audio engine using `rodio` (symphonia decode + cpal output) with
//! real-time 10-band biquad EQ.
//!
//! Architecture:
//!   - A dedicated **engine thread** owns the `OutputStream` and `Sink` (both
//!     are `!Send` on some platforms, so they must stay on one thread).
//!   - The rest of the app communicates via a `crossbeam_channel::Sender` of
//!     `EngineCommand` messages.
//!   - Real-time EQ parameters live in `SharedAudioState` behind atomics
//!     (lock-free reads from the audio callback).
//!   - A 150 ms timer on the engine thread emits Tauri `audio-position` events
//!     back to the frontend for progress-bar updates.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{self, Receiver, Sender, TryRecvError};
use rodio::{Decoder, OutputStream, Sink, Source};
use tauri::Emitter;

use crate::eq::EqChain;

// ────────────────────────── Duration Sanity ─────────────────────────────────

/// Longest length we accept as a real track length.
const MAX_PLAUSIBLE_DURATION_SECS: f64 = 24.0 * 60.0 * 60.0;

/// Normalises a decoder's reported length, mapping "unknown" onto 0.
///
/// A container that does not know its own length — YouTube's fragmented
/// streams among them — reports `u64::MAX` frames, which `rodio` faithfully
/// converts into a ~13-million-year `Duration`. Emitting that verbatim put
/// `6971558606844:07` (`u64::MAX` / 44100 Hz) in the player's end-time slot.
/// 0 is the value the frontend already understands as "length not known yet".
fn plausible_duration_secs(total: Option<Duration>) -> f64 {
    match total {
        Some(d) => {
            let secs = d.as_secs_f64();
            if secs.is_finite() && secs > 0.0 && secs <= MAX_PLAUSIBLE_DURATION_SECS {
                secs
            } else {
                0.0
            }
        }
        None => 0.0,
    }
}

// ────────────────────────── File Helpers ────────────────────────────────────

/// Opens a file with FILE_SHARE_DELETE on Windows to allow deletion while playing.
fn open_file_share_delete<P: AsRef<std::path::Path>>(path: P) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (1) | FILE_SHARE_WRITE (2) | FILE_SHARE_DELETE (4) = 7
        options.share_mode(7);
    }

    options.open(path)
}

// ────────────────────────── Shared (lock-free) state ──────────────────────────

/// Atomic-backed state shared between the engine thread and the audio callback.
pub struct SharedAudioState {
    eq_gains: [AtomicU32; 10],  // f32 bits
    volume: AtomicU32,          // 0.0–1.0 as f32 bits
    pre_gain: AtomicU32,        // headroom attenuation as f32 bits
    position_frames: AtomicU64, // frames played (divide by sample_rate for secs)
    /// Bumped every time a new source becomes "the" playing source. Only the
    /// source holding the current generation advances `position_frames` — during
    /// a crossfade the outgoing source is still being polled, and having both
    /// increment made the progress bar advance at double speed.
    position_generation: AtomicU64,
    eq_dirty: AtomicBool, // set when gains change; cleared by audio callback
}

impl SharedAudioState {
    fn new() -> Self {
        Self {
            eq_gains: std::array::from_fn(|_| AtomicU32::new(0f32.to_bits())),
            volume: AtomicU32::new(0.8f32.to_bits()),
            pre_gain: AtomicU32::new(1.0f32.to_bits()),
            position_frames: AtomicU64::new(0),
            position_generation: AtomicU64::new(0),
            eq_dirty: AtomicBool::new(false),
        }
    }

    pub fn set_eq_gain(&self, index: usize, gain_db: f32) {
        if index < 10 {
            self.eq_gains[index].store(gain_db.to_bits(), Ordering::Relaxed);
            self.eq_dirty.store(true, Ordering::Release);
            self.recalc_pre_gain();
        }
    }

    pub fn get_eq_gains(&self) -> [f32; 10] {
        std::array::from_fn(|i| f32::from_bits(self.eq_gains[i].load(Ordering::Relaxed)))
    }

    fn recalc_pre_gain(&self) {
        let max_boost: f32 = (0..10)
            .map(|i| f32::from_bits(self.eq_gains[i].load(Ordering::Relaxed)))
            .fold(0.0f32, f32::max);
        let pg = if max_boost > 0.0 {
            10f32.powf(-max_boost / 20.0)
        } else {
            1.0
        };
        self.pre_gain.store(pg.to_bits(), Ordering::Relaxed);
    }

    fn pre_gain(&self) -> f32 {
        f32::from_bits(self.pre_gain.load(Ordering::Relaxed))
    }
}

// ──────────────────────────── EQ-wrapped Source ───────────────────────────────

/// Wraps any `rodio::Source<Item = f32>` and applies a 10-band EQ per sample.
struct EqSource<S: Source<Item = f32>> {
    inner: S,
    shared: Arc<SharedAudioState>,
    eq_l: EqChain,
    eq_r: EqChain,
    channels: u16,
    cur_ch: u16,
    sample_rate: u32,
    /// Generation this source was created for; see `position_generation`.
    generation: u64,
}

impl<S: Source<Item = f32>> EqSource<S> {
    fn new(inner: S, shared: Arc<SharedAudioState>) -> Self {
        let shared_generation = shared.position_generation.load(Ordering::Acquire);
        let sr = inner.sample_rate();
        // A malformed file can report 0 channels; `% 0` would panic in `next()`.
        let ch = inner.channels().max(1);
        let mut src = Self {
            inner,
            shared,
            eq_l: EqChain::new(),
            eq_r: EqChain::new(),
            channels: ch,
            cur_ch: 0,
            sample_rate: sr,
            generation: shared_generation,
        };
        src.refresh_filters();
        src
    }

    fn refresh_filters(&mut self) {
        let gains = self.shared.get_eq_gains();
        self.eq_l.update(&gains, self.sample_rate as f64);
        self.eq_r.update(&gains, self.sample_rate as f64);
    }
}

impl<S: Source<Item = f32>> Iterator for EqSource<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        let raw = self.inner.next()?;

        // Lazily refresh filter coefficients when the UI changed a slider.
        if self
            .shared
            .eq_dirty
            .compare_exchange(true, false, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            self.refresh_filters();
        }

        let pg = self.shared.pre_gain() as f64;
        let s = raw as f64 * pg;

        let processed = if self.cur_ch == 0 {
            self.eq_l.process(s)
        } else {
            self.eq_r.process(s)
        };

        // Advance channel counter & frame counter.
        let ch = self.cur_ch;
        self.cur_ch = (self.cur_ch + 1) % self.channels.max(1);
        if ch == 0 && self.generation == self.shared.position_generation.load(Ordering::Relaxed) {
            self.shared.position_frames.fetch_add(1, Ordering::Relaxed);
        }

        Some(processed.clamp(-1.0, 1.0) as f32)
    }
}

impl<S: Source<Item = f32>> Source for EqSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }
    fn channels(&self) -> u16 {
        self.inner.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.inner.try_seek(pos)
    }
}

// ────────────────────────── Engine commands ───────────────────────────────────

pub enum EngineCommand {
    /// path, crossfade seconds, position to start at (0 = the beginning)
    Play(String, f64, f64),
    SwitchSource(String, f64, String),
    Pause,
    Resume,
    Stop,
    Seek(f64),      // seconds
    SetVolume(f32), // 0.0 – 1.0
    Shutdown,
}

// ─────────────────────── Public handle (Send + Sync) ─────────────────────────

/// Lightweight handle given to Tauri as managed state.
/// All it holds is a channel sender and the shared atomic state.
pub struct AudioEngine {
    cmd_tx: Sender<EngineCommand>,
    shared: Arc<SharedAudioState>,
}

// Safety: Sender and Arc are both Send + Sync.
unsafe impl Send for AudioEngine {}
unsafe impl Sync for AudioEngine {}

impl AudioEngine {
    /// Spawn the engine thread and return the handle.
    pub fn start(app_handle: tauri::AppHandle) -> Self {
        let shared = Arc::new(SharedAudioState::new());
        let (tx, rx) = crossbeam_channel::unbounded();

        let shared_clone = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("audio-engine".into())
            .spawn(move || engine_loop(rx, shared_clone, app_handle))
            .expect("failed to spawn audio-engine thread");

        Self { cmd_tx: tx, shared }
    }

    // ── Thin command forwarders ──────────────────────────────────────────

    pub fn play(
        &self,
        file_path: &str,
        crossfade_duration: f64,
        start_offset: f64,
    ) -> Result<(), String> {
        self.cmd_tx
            .send(EngineCommand::Play(
                file_path.to_string(),
                crossfade_duration,
                start_offset,
            ))
            .map_err(|e| e.to_string())
    }

    pub fn switch_source(
        &self,
        file_path: &str,
        offset_seconds: f64,
        expected_current_substring: &str,
    ) -> Result<(), String> {
        self.cmd_tx
            .send(EngineCommand::SwitchSource(
                file_path.to_string(),
                offset_seconds,
                expected_current_substring.to_string(),
            ))
            .map_err(|e| e.to_string())
    }

    pub fn pause(&self) -> Result<(), String> {
        self.cmd_tx
            .send(EngineCommand::Pause)
            .map_err(|e| e.to_string())
    }

    pub fn resume(&self) -> Result<(), String> {
        self.cmd_tx
            .send(EngineCommand::Resume)
            .map_err(|e| e.to_string())
    }

    pub fn stop(&self) -> Result<(), String> {
        self.cmd_tx
            .send(EngineCommand::Stop)
            .map_err(|e| e.to_string())
    }

    pub fn seek(&self, seconds: f64) -> Result<(), String> {
        self.cmd_tx
            .send(EngineCommand::Seek(seconds))
            .map_err(|e| e.to_string())
    }

    pub fn set_volume(&self, value: f32) -> Result<(), String> {
        // Defensive clamp: callers are supposed to pass 0.0-1.0, and a stray
        // 0-100 value would otherwise be applied as a huge linear gain.
        let value = if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.shared.volume.store(value.to_bits(), Ordering::Relaxed);
        self.cmd_tx
            .send(EngineCommand::SetVolume(value))
            .map_err(|e| e.to_string())
    }

    pub fn set_eq_band(&self, index: usize, gain_db: f32) {
        self.shared.set_eq_gain(index, gain_db);
        // No command needed — the audio callback reads atomics directly.
    }

    pub fn get_position(&self) -> f64 {
        // We don't know the sample rate here, so the engine thread stores it
        // and we approximate. The actual position event is authoritative.
        0.0
    }

    pub fn get_eq_gains(&self) -> [f32; 10] {
        self.shared.get_eq_gains()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(EngineCommand::Shutdown);
    }
}

struct FadingSink {
    sink: Sink,
    current_vol: f32,
    step: f32,
}

fn engine_loop(
    rx: Receiver<EngineCommand>,
    shared: Arc<SharedAudioState>,
    app_handle: tauri::AppHandle,
) {
    let (_stream, stream_handle) = match OutputStream::try_default() {
        Ok(s) => s,
        Err(e) => {
            log::error!("Audio output init failed: {e}");
            crate::emit_all(
                &app_handle,
                "audio-error",
                format!("Audio output init failed: {e}"),
            );
            return;
        }
    };

    let mut sink: Option<Sink> = None;
    let mut sink_fader: Option<(f32, f32)> = None; // (current_vol_multiplier, step)
    let mut fading_out_sinks: Vec<FadingSink> = Vec::new();
    let tick_ms = 50.0;
    let mut sample_rate: u32 = 44100;
    let mut duration_secs: f64 = 0.0;
    let mut was_empty = true;
    let mut current_playing_path: Option<String> = None;

    loop {
        // Process all pending commands (non-blocking).
        loop {
            match rx.try_recv() {
                Ok(cmd) => match cmd {
                    EngineCommand::Play(path, crossfade_duration, start_offset) => {
                        let global_vol = f32::from_bits(shared.volume.load(Ordering::Relaxed));

                        // `Play` means "start this file now", so the outgoing
                        // sink's paused flag must NOT carry over to the new one.
                        // It used to, and that is what silenced a desktop taking
                        // playback back from another device: entering mirror mode
                        // paused the sink, so the take-over `Play` built a sink
                        // that was already paused, the next position tick reported
                        // `playing: false`, and every device ended up stopped.
                        // `SwitchSource` still inherits it — that swap is meant to
                        // be seamless and must keep a paused track paused.

                        if let Some(s) = sink.take() {
                            if crossfade_duration > 0.0 {
                                let step = 1.0 / (crossfade_duration as f32 * 1000.0 / tick_ms);
                                let current_multiplier = sink_fader.map(|f| f.0).unwrap_or(1.0);
                                fading_out_sinks.push(FadingSink {
                                    sink: s,
                                    current_vol: current_multiplier,
                                    step,
                                });
                                sink_fader = Some((0.0, step));
                            } else {
                                s.stop();
                                sink_fader = None;
                            }
                        } else {
                            sink_fader = None;
                        }

                        // A path that names a download still in flight gets a
                        // blocking reader instead of a plain file: a `File`
                        // reports EOF as soon as it catches up with the writer,
                        // and the decoder would treat that as the end of the
                        // song. Everything after this line is identical for a
                        // local track and a live stream.
                        let source: Box<dyn crate::stream_buffer::MediaSource> =
                            match crate::stream_buffer::lookup(std::path::Path::new(&path)) {
                                Some(buffer) => {
                                    match crate::stream_buffer::StreamReader::open(buffer) {
                                        Ok(r) => Box::new(r),
                                        Err(e) => {
                                            let _ = app_handle.emit(
                                                "audio-error",
                                                format!("Cannot read stream: {e}"),
                                            );
                                            continue;
                                        }
                                    }
                                }
                                None => match open_file_share_delete(&path) {
                                    Ok(f) => Box::new(f),
                                    Err(e) => {
                                        let _ = app_handle
                                            .emit("audio-error", format!("Cannot open file: {e}"));
                                        continue;
                                    }
                                },
                            };
                        let reader = std::io::BufReader::new(source);

                        let rodio_decoder =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                Decoder::new(reader)
                            }))
                            .ok()
                            .and_then(|r| r.ok());

                        let decoder = match rodio_decoder {
                            Some(d) => d,
                            None => {
                                let _ = app_handle
                                    .emit("audio-error", "Failed to decode format".to_string());
                                continue;
                            }
                        };

                        let new_sample_rate = decoder.sample_rate();
                        let new_duration_secs = plausible_duration_secs(decoder.total_duration());

                        // Claim the position counter for the incoming source so the
                        // outgoing (fading) one stops advancing it.
                        shared.position_generation.fetch_add(1, Ordering::Release);
                        let eq_src =
                            EqSource::new(decoder.convert_samples::<f32>(), Arc::clone(&shared));

                        let new_sink = match Sink::try_new(&stream_handle) {
                            Ok(s) => s,
                            Err(e) => {
                                let _ =
                                    app_handle.emit("audio-error", format!("Play Sink error: {e}"));
                                continue;
                            }
                        };

                        if sink_fader.is_some() {
                            new_sink.set_volume(0.0);
                        } else {
                            new_sink.set_volume(global_vol);
                        }

                        // Hold the sink silent until it is at the requested
                        // position. Starting at 0 and seeking a round-trip
                        // later meant every resume and every device take-over
                        // opened with a burst of the first bar.
                        if start_offset > 0.0 {
                            new_sink.pause();
                        }
                        new_sink.append(eq_src);
                        if start_offset > 0.0 {
                            if let Err(e) = new_sink.try_seek(Duration::from_secs_f64(start_offset))
                            {
                                log::warn!("Play start offset {start_offset}s failed: {e}");
                            }
                            // Unconditional: a failed seek must not leave a
                            // paused sink behind, which is silence with a play
                            // button showing.
                            new_sink.play();
                        }

                        was_empty = false;
                        sink = Some(new_sink);
                        sample_rate = new_sample_rate;
                        duration_secs = new_duration_secs;
                        current_playing_path = Some(path);
                        let start_frames = if start_offset > 0.0 {
                            (start_offset * new_sample_rate as f64) as u64
                        } else {
                            0
                        };
                        shared
                            .position_frames
                            .store(start_frames, Ordering::Relaxed);

                        crate::emit_all(&app_handle, "audio-duration", duration_secs);
                    }
                    EngineCommand::SwitchSource(path, offset_seconds, expected_substring) => {
                        if let Some(ref curr) = current_playing_path {
                            if !curr.contains(&expected_substring) {
                                log::info!("Ignoring SwitchSource because current path {} does not contain expected substring {}", curr, expected_substring);
                                continue;
                            }
                        }
                        // If current_playing_path is None, it means the audio hasn't started playing yet (e.g. still downloading),
                        // but Svelte already verified this is the current track. So we accept the switch!

                        let global_vol = f32::from_bits(shared.volume.load(Ordering::Relaxed));
                        let frames = shared.position_frames.load(Ordering::Relaxed);
                        let current_pos = if sample_rate > 0 {
                            frames as f64 / sample_rate as f64
                        } else {
                            0.0
                        };

                        let target_time = current_pos + offset_seconds;

                        println!("[SwitchSource] offset_seconds={}, frames={}, old_sample_rate={}, current_pos={}, target_time={}", offset_seconds, frames, sample_rate, current_pos, target_time);

                        if target_time < 0.0 {
                            continue;
                        }

                        let file = match open_file_share_delete(&path) {
                            Ok(f) => f,
                            Err(e) => {
                                let _ = app_handle
                                    .emit("audio-error", format!("Cannot open file: {e}"));
                                continue;
                            }
                        };
                        let reader = std::io::BufReader::new(file);

                        let rodio_decoder =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                Decoder::new(reader)
                            }))
                            .ok()
                            .and_then(|r| r.ok());

                        let decoder = match rodio_decoder {
                            Some(d) => d,
                            None => {
                                crate::emit_all(
                                    &app_handle,
                                    "audio-error",
                                    "SwitchSource failed to decode format".to_string(),
                                );
                                continue;
                            }
                        };

                        let new_sample_rate = decoder.sample_rate();
                        let new_duration_secs = plausible_duration_secs(decoder.total_duration());

                        if new_duration_secs > 0.0 && target_time > new_duration_secs {
                            continue;
                        }

                        shared.position_generation.fetch_add(1, Ordering::Release);
                        let mut eq_src =
                            EqSource::new(decoder.convert_samples::<f32>(), Arc::clone(&shared));

                        if target_time > 0.0 {
                            let mut seek_success = false;

                            // For MP3s, rodio/Symphonia try_seek often fails or silently seeks to EOF.
                            // We attempt try_seek, and if it fails or if the next sample is None (EOF bug),
                            // we fall back to manually decoding and skipping samples.
                            if let Err(e) = eq_src.try_seek(Duration::from_secs_f64(target_time)) {
                                log::warn!("SwitchSource try_seek failed: {e}");
                            } else {
                                // Peek the next sample to see if it reached EOF prematurely
                                if eq_src.next().is_none() {
                                    log::warn!("try_seek reached EOF prematurely (MP3 bug?), falling back to manual skip");
                                } else {
                                    seek_success = true;
                                }
                            }

                            if !seek_success {
                                // Fallback: reopen and manually skip
                                log::info!(
                                    "Manually skipping to {}s (seek workaround)",
                                    target_time
                                );
                                let file = match open_file_share_delete(&path) {
                                    Ok(f) => f,
                                    Err(e) => {
                                        crate::emit_all(
                                            &app_handle,
                                            "audio-error",
                                            format!(
                                                "Failed to reopen track for manual skip: {}",
                                                e
                                            ),
                                        );
                                        continue;
                                    }
                                };
                                let decoder = match Decoder::new(std::io::BufReader::new(file)) {
                                    Ok(d) => d,
                                    Err(e) => {
                                        crate::emit_all(
                                            &app_handle,
                                            "audio-error",
                                            format!(
                                                "Failed to reopen decoder for manual skip: {}",
                                                e
                                            ),
                                        );
                                        continue;
                                    }
                                };
                                // Same generation as the source it replaces.
                                eq_src = EqSource::new(
                                    decoder.convert_samples::<f32>(),
                                    Arc::clone(&shared),
                                );

                                let frames_to_skip =
                                    (target_time * new_sample_rate as f64) as usize;
                                let channels = eq_src.channels() as usize;
                                let samples_to_skip = frames_to_skip * channels;
                                for _ in 0..samples_to_skip {
                                    if eq_src.next().is_none() {
                                        break;
                                    }
                                }
                            }
                        }

                        let is_paused = sink.as_ref().map(|s| s.is_paused()).unwrap_or(false);

                        if let Some(s) = sink.take() {
                            let crossfade_duration = 0.5; // Increased to 0.5s for seamless transition (hides buffer init gap)
                            let step = 1.0 / (crossfade_duration as f32 * 1000.0 / tick_ms);
                            let current_multiplier = sink_fader.map(|f| f.0).unwrap_or(1.0);
                            fading_out_sinks.push(FadingSink {
                                sink: s,
                                current_vol: current_multiplier,
                                step,
                            });
                            sink_fader = Some((0.0, step));
                        } else {
                            sink_fader = None;
                        }

                        let new_sink = match Sink::try_new(&stream_handle) {
                            Ok(s) => s,
                            Err(e) => {
                                let _ = app_handle
                                    .emit("audio-error", format!("SwitchSource Sink error: {e}"));
                                continue;
                            }
                        };

                        if sink_fader.is_some() {
                            new_sink.set_volume(0.0);
                        } else {
                            new_sink.set_volume(global_vol);
                        }

                        new_sink.append(eq_src);
                        if is_paused {
                            new_sink.pause();
                        }

                        was_empty = false;
                        sink = Some(new_sink);
                        sample_rate = new_sample_rate;
                        duration_secs = new_duration_secs;
                        current_playing_path = Some(path);

                        let target_frames = (target_time * new_sample_rate as f64) as u64;
                        shared
                            .position_frames
                            .store(target_frames, Ordering::Relaxed);

                        crate::emit_all(&app_handle, "audio-duration", duration_secs);
                    }
                    EngineCommand::Pause => {
                        if let Some(ref s) = sink {
                            s.pause();
                        }
                        for fs in &fading_out_sinks {
                            fs.sink.pause();
                        }
                    }
                    EngineCommand::Resume => {
                        if let Some(ref s) = sink {
                            s.play();
                        }
                        for fs in &fading_out_sinks {
                            fs.sink.play();
                        }
                    }
                    EngineCommand::Stop => {
                        if let Some(s) = sink.take() {
                            s.stop();
                        }
                        for fs in fading_out_sinks.drain(..) {
                            fs.sink.stop();
                        }
                        current_playing_path = None;
                    }
                    EngineCommand::Seek(secs) => {
                        if let Some(ref s) = sink {
                            if let Err(e) = s.try_seek(Duration::from_secs_f64(secs)) {
                                log::warn!("Seek failed: {e}");
                            } else {
                                let target_frames = (secs * sample_rate as f64) as u64;
                                shared
                                    .position_frames
                                    .store(target_frames, Ordering::Relaxed);
                            }
                        }
                    }
                    EngineCommand::SetVolume(v) => {
                        if let Some(ref s) = sink {
                            let mult = sink_fader.map(|f| f.0).unwrap_or(1.0);
                            s.set_volume(v * mult);
                        }
                        for fs in &mut fading_out_sinks {
                            fs.sink.set_volume(v * fs.current_vol);
                        }
                    }
                    EngineCommand::Shutdown => return,
                },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        let global_vol = f32::from_bits(shared.volume.load(Ordering::Relaxed));

        // Update fading out sinks
        fading_out_sinks.retain_mut(|fs| {
            fs.current_vol -= fs.step;
            if fs.current_vol <= 0.0 {
                fs.sink.stop();
                false // remove
            } else {
                fs.sink.set_volume(global_vol * fs.current_vol);
                true // keep
            }
        });

        // Update fading in sink
        if let Some(ref mut fader) = sink_fader {
            fader.0 += fader.1;
            if fader.0 >= 1.0 {
                fader.0 = 1.0;
                if let Some(ref s) = sink {
                    s.set_volume(global_vol);
                }
            } else {
                if let Some(ref s) = sink {
                    s.set_volume(global_vol * fader.0);
                }
            }
        }
        if sink_fader.map(|f| f.0 >= 1.0).unwrap_or(false) {
            sink_fader = None;
        }

        // Emit position update to frontend.
        if let Some(ref s) = sink {
            let frames = shared.position_frames.load(Ordering::Relaxed);
            let pos = if sample_rate > 0 {
                frames as f64 / sample_rate as f64
            } else {
                0.0
            };
            let playing = !s.is_paused() && !s.empty();
            crate::emit_all(&app_handle, "audio-position", (pos, playing));

            // Detect track ended.
            if s.empty() && !was_empty {
                was_empty = true;
                crate::emit_all(&app_handle, "audio-ended", ());
            }
            if !s.empty() {
                was_empty = false;
            }
        }

        // Sleep ~50 ms before the next tick for smooth fading
        std::thread::sleep(Duration::from_millis(tick_ms as u64));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plausible_duration_accepts_a_real_track_length() {
        let secs = plausible_duration_secs(Some(Duration::from_secs_f64(290.5)));
        assert!((secs - 290.5).abs() < f64::EPSILON);
    }

    #[test]
    fn plausible_duration_rejects_the_unknown_length_sentinel() {
        // What a stream with `n_frames == u64::MAX` at 44.1 kHz decodes to.
        let sentinel = Duration::from_secs_f64(u64::MAX as f64 / 44_100.0);
        assert_eq!(plausible_duration_secs(Some(sentinel)), 0.0);
    }

    #[test]
    fn plausible_duration_rejects_missing_zero_and_nonsense() {
        assert_eq!(plausible_duration_secs(None), 0.0);
        assert_eq!(plausible_duration_secs(Some(Duration::ZERO)), 0.0);
        assert_eq!(
            plausible_duration_secs(Some(Duration::from_secs(24 * 60 * 60 + 1))),
            0.0
        );
    }
}
