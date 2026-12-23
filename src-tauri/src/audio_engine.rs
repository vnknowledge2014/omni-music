#![allow(dead_code)]
#![allow(unused_assignments)]
//! Native audio engine using `rodio` (symphonia decode + cpal output) with
//! real-time 10-band biquad EQ.
//!
//! Architecture:
//!   - A dedicated **engine thread** owns the `OutputStream` and `Sink` (both
//!     are `!Send` on some platforms, so they must stay on one thread).
//!   - `OutputStream` is opened **on demand** only when audio actually needs to
//!     play and automatically released after `IDLE_STREAM_RELEASE_DURATION` (5s)
//!     of inactivity across both channels, hibernating paused tracks for
//!     seamless rehydration while keeping CoreAudio idle at 0% CPU when quiet.
//!   - The rest of the app communicates via a `crossbeam_channel::Sender` of
//!     `EngineCommand` messages.
//!   - Real-time EQ parameters live in `SharedAudioState` behind atomics
//!     (lock-free reads from the audio callback).
//!   - When active, a 50 ms timer on the engine thread emits Tauri position
//!     events back to the frontend and drives crossfades; when idle with no
//!     open stream, the thread blocks completely on `rx.recv()`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use rodio::{Decoder, OutputStream, Sink, Source};

use crate::eq::EqChain;

const TICK_MS: u64 = 50;
const IDLE_STREAM_RELEASE_DURATION: Duration = Duration::from_secs(5);
const DEVICE_POLL_INTERVAL: Duration = Duration::from_secs(1);

fn current_default_output_device_id() -> Option<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let name = device.name().ok()?;
    let (rate, channels) = device
        .default_output_config()
        .map(|c| (c.sample_rate().0, c.channels()))
        .unwrap_or((0, 0));
    Some(format!("{name}@{rate}x{channels}"))
}

fn has_output_device_changed(
    active_device: &Option<String>,
    current_device: &Option<String>,
) -> bool {
    match (active_device, current_device) {
        (Some(active), Some(current)) => active != current,
        _ => false,
    }
}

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

// ────────────────────────── Audio Channels & Shared State ────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AudioChannel {
    #[default]
    Personal,
    Room,
}

impl AudioChannel {
    pub fn from_opt(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some(s) if s.eq_ignore_ascii_case("room") => Self::Room,
            _ => Self::Personal,
        }
    }

    pub const fn is_room(self) -> bool {
        matches!(self, Self::Room)
    }

    pub const fn position_event(self) -> &'static str {
        match self {
            Self::Personal => "audio-position",
            Self::Room => "room-audio-position",
        }
    }

    pub const fn duration_event(self) -> &'static str {
        match self {
            Self::Personal => "audio-duration",
            Self::Room => "room-audio-duration",
        }
    }

    pub const fn ended_event(self) -> &'static str {
        match self {
            Self::Personal => "audio-ended",
            Self::Room => "room-audio-ended",
        }
    }

    pub const fn error_event(self) -> &'static str {
        match self {
            Self::Personal => "audio-error",
            Self::Room => "room-audio-error",
        }
    }
}

pub struct ChannelSharedState {
    volume: AtomicU32,          // 0.0–1.0 as f32 bits
    position_frames: AtomicU64, // frames played (divide by sample_rate for secs)
    /// Bumped every time a new source becomes "the" playing source on this channel.
    position_generation: AtomicU64,
    /// Monotonic command sequence incremented on every Play / SwitchSource / Stop.
    cmd_seq: AtomicU64,
    /// Monotonic seek sequence incremented on every Seek request.
    seek_seq: AtomicU64,
    /// Active play generation tag passed from frontend/caller.
    play_gen: AtomicU64,
    /// Desired pause state persisted across background decode hand-offs.
    desired_paused: AtomicBool,
    /// Pending seek requested while a new track for `cmd_seq` is still decoding: `(cmd_seq, seek_seq, secs)`.
    pending_seek: std::sync::Mutex<Option<(u64, u64, f64)>>,
    /// Active sample rate of the installed sink (used for switch_source calculations).
    sample_rate: AtomicU32,
    /// Path currently active or loading for this channel.
    playing_path: std::sync::Mutex<Option<String>>,
}

impl ChannelSharedState {
    fn new() -> Self {
        Self {
            volume: AtomicU32::new(0.8f32.to_bits()),
            position_frames: AtomicU64::new(0),
            position_generation: AtomicU64::new(0),
            cmd_seq: AtomicU64::new(0),
            seek_seq: AtomicU64::new(0),
            play_gen: AtomicU64::new(0),
            desired_paused: AtomicBool::new(false),
            pending_seek: std::sync::Mutex::new(None),
            sample_rate: AtomicU32::new(44100),
            playing_path: std::sync::Mutex::new(None),
        }
    }

    fn has_loaded_track(&self) -> bool {
        self.playing_path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    fn clear_playing_path(&self) {
        *self.playing_path.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Atomic-backed state shared between the engine thread and the audio callback.
pub struct SharedAudioState {
    eq_gains: [AtomicU32; 10], // f32 bits
    pre_gain: AtomicU32,       // headroom attenuation as f32 bits
    personal: ChannelSharedState,
    room: ChannelSharedState,
    eq_dirty_personal: AtomicBool,
    eq_dirty_room: AtomicBool,
}

impl SharedAudioState {
    fn new() -> Self {
        Self {
            eq_gains: std::array::from_fn(|_| AtomicU32::new(0f32.to_bits())),
            pre_gain: AtomicU32::new(1.0f32.to_bits()),
            personal: ChannelSharedState::new(),
            room: ChannelSharedState::new(),
            eq_dirty_personal: AtomicBool::new(false),
            eq_dirty_room: AtomicBool::new(false),
        }
    }

    fn channel_state(&self, channel: AudioChannel) -> &ChannelSharedState {
        match channel {
            AudioChannel::Personal => &self.personal,
            AudioChannel::Room => &self.room,
        }
    }

    fn eq_dirty_flag(&self, channel: AudioChannel) -> &AtomicBool {
        match channel {
            AudioChannel::Personal => &self.eq_dirty_personal,
            AudioChannel::Room => &self.eq_dirty_room,
        }
    }

    pub fn set_eq_gain(&self, index: usize, gain_db: f32) {
        if index < 10 {
            self.eq_gains[index].store(gain_db.to_bits(), Ordering::Relaxed);
            self.eq_dirty_personal.store(true, Ordering::Release);
            self.eq_dirty_room.store(true, Ordering::Release);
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
    channel: AudioChannel,
    eq_chains: Vec<EqChain>,
    channels: u16,
    cur_ch: u16,
    sample_rate: u32,
    /// Generation this source was created for; see `position_generation`.
    generation: u64,
    /// One-sample lookahead used by `has_more_samples()` so probing after
    /// `try_seek` never drops channel 0 (which previously swapped L/R stereo).
    peeked_raw: Option<f32>,
}

impl<S: Source<Item = f32>> EqSource<S> {
    fn new(inner: S, shared: Arc<SharedAudioState>, channel: AudioChannel) -> Self {
        let shared_generation = shared
            .channel_state(channel)
            .position_generation
            .load(Ordering::Acquire);
        let sr = inner.sample_rate();
        // A malformed file can report 0 channels; `% 0` would panic in `next()`.
        let ch = inner.channels().max(1);
        let eq_chains = (0..ch as usize).map(|_| EqChain::new()).collect();
        let mut src = Self {
            inner,
            shared,
            channel,
            eq_chains,
            channels: ch,
            cur_ch: 0,
            sample_rate: sr,
            generation: shared_generation,
            peeked_raw: None,
        };
        src.refresh_filters();
        src
    }

    fn refresh_filters(&mut self) {
        let gains = self.shared.get_eq_gains();
        for chain in &mut self.eq_chains {
            chain.update(&gains, self.sample_rate as f64);
        }
    }

    /// Non-destructively check whether at least one sample remains after `try_seek`.
    fn has_more_samples(&mut self) -> bool {
        if self.peeked_raw.is_some() {
            return true;
        }
        self.peeked_raw = self.inner.next();
        self.peeked_raw.is_some()
    }

    fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
    }
}

impl<S: Source<Item = f32>> Iterator for EqSource<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        let raw = match self.peeked_raw.take() {
            Some(v) => v,
            None => self.inner.next()?,
        };

        // Lazily refresh filter coefficients when the UI changed a slider.
        if self
            .shared
            .eq_dirty_flag(self.channel)
            .compare_exchange(true, false, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            self.refresh_filters();
        }

        let pg = self.shared.pre_gain() as f64;
        let s = raw as f64 * pg;

        let ch_idx = (self.cur_ch as usize) % self.eq_chains.len().max(1);
        let processed = self.eq_chains[ch_idx].process(s);

        // Advance channel counter & frame counter on this channel's isolated counter.
        let ch = self.cur_ch;
        self.cur_ch = (self.cur_ch + 1) % self.channels.max(1);
        let ch_state = self.shared.channel_state(self.channel);
        if ch == 0 && self.generation == ch_state.position_generation.load(Ordering::Relaxed) {
            ch_state.position_frames.fetch_add(1, Ordering::Relaxed);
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
        self.peeked_raw = None;
        self.cur_ch = 0;
        self.inner.try_seek(pos)
    }
}

// ────────────────────────── Engine commands ───────────────────────────────────

type DecodedMediaSource =
    rodio::source::SamplesConverter<Decoder<std::io::BufReader<Box<dyn crate::stream_buffer::MediaSource>>>, f32>;

pub struct PreparedPlay {
    eq_src: EqSource<DecodedMediaSource>,
    sample_rate: u32,
    duration_secs: f64,
    actual_start_secs: f64,
    position_base_offset: f64,
    crossfade_duration: f64,
    path: String,
    play_gen: u64,
    cmd_seq: u64,
    preserve_paused: bool,
}

pub enum EngineCommand {
    InstallPrepared(AudioChannel, Box<PreparedPlay>),
    Pause(AudioChannel),
    Resume(AudioChannel),
    Stop(AudioChannel),
    Seek(AudioChannel, u64, u64, f64), // cmd_seq, seek_seq, seconds
    SetVolume(AudioChannel, f32),      // 0.0 – 1.0
    RehydrateAborted(AudioChannel, u64),
    RehydrateFailed(AudioChannel, u64, String),
    RefreshOutputDevice(Duration),
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeferredRehydrate {
    due_at: Instant,
    personal: bool,
    room: bool,
}

impl DeferredRehydrate {
    fn clear_channel(&mut self, ch: AudioChannel) -> bool {
        match ch {
            AudioChannel::Personal => self.personal = false,
            AudioChannel::Room => self.room = false,
        }
        !self.personal && !self.room
    }

    fn merge(&mut self, due_at: Instant, personal: bool, room: bool) {
        self.due_at = self.due_at.max(due_at);
        self.personal |= personal;
        self.room |= room;
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_source_for_channel(
    shared: &Arc<SharedAudioState>,
    channel: AudioChannel,
    path: &str,
    seek_secs: f64,
    position_base_offset: f64,
    crossfade_duration: f64,
    play_gen: u64,
    cmd_seq: u64,
    preserve_paused: bool,
    bail_if_past_duration: bool,
) -> Result<Option<PreparedPlay>, String> {
    let ch_state = shared.channel_state(channel);
    let source = crate::stream_buffer::open_media_source(std::path::Path::new(path))?;
    let reader = std::io::BufReader::new(source);
    let decoder = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Decoder::new(reader)))
        .ok()
        .and_then(|r| r.ok())
        .ok_or_else(|| "Failed to decode format".to_string())?;

    let sample_rate = decoder.sample_rate().max(1);
    let duration_secs = plausible_duration_secs(decoder.total_duration());
    if bail_if_past_duration && duration_secs > 0.0 && seek_secs > duration_secs {
        return Ok(None);
    }

    let mut eq_src = EqSource::new(
        decoder.convert_samples::<f32>(),
        Arc::clone(shared),
        channel,
    );

    let mut actual_start_secs = 0.0;
    if seek_secs > 0.0 && seek_secs.is_finite() {
        let mut seek_ok = false;
        match eq_src.try_seek(Duration::from_secs_f64(seek_secs)) {
            Ok(()) if eq_src.has_more_samples() => {
                seek_ok = true;
                actual_start_secs = seek_secs;
            }
            Ok(()) => {
                log::warn!(
                    "try_seek({seek_secs}s) reached EOF prematurely (MP3 bug?); trying fallback"
                );
            }
            Err(e) => {
                log::warn!("try_seek({seek_secs}s) failed: {e}");
            }
        }

        if !seek_ok {
            let is_live_stream =
                crate::stream_buffer::lookup(std::path::Path::new(path)).is_some();
            if !is_live_stream {
                if let Ok(src2) = crate::stream_buffer::open_media_source(std::path::Path::new(path))
                {
                    if let Ok(Ok(dec2)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        Decoder::new(std::io::BufReader::new(src2))
                    })) {
                        let channels = dec2.channels().max(1) as usize;
                        let frames_to_skip = (seek_secs * sample_rate as f64) as usize;
                        let samples_to_skip = frames_to_skip.saturating_mul(channels);
                        let mut raw_samples = dec2.convert_samples::<f32>();
                        for _ in 0..samples_to_skip {
                            if ch_state.cmd_seq.load(Ordering::Acquire) != cmd_seq {
                                return Ok(None);
                            }
                            if raw_samples.next().is_none() {
                                break;
                            }
                        }
                        let mut fallback_src =
                            EqSource::new(raw_samples, Arc::clone(shared), channel);
                        if fallback_src.has_more_samples() {
                            eq_src = fallback_src;
                            actual_start_secs = seek_secs;
                        }
                    }
                }
            }
        }
    }

    if ch_state.cmd_seq.load(Ordering::Acquire) != cmd_seq {
        return Ok(None);
    }

    Ok(Some(PreparedPlay {
        eq_src,
        sample_rate,
        duration_secs,
        actual_start_secs,
        position_base_offset,
        crossfade_duration,
        path: path.to_string(),
        play_gen,
        cmd_seq,
        preserve_paused,
    }))
}

// ─────────────────────── Public handle (Send + Sync) ─────────────────────────

/// Lightweight handle given to Tauri as managed state.
/// All it holds is a channel sender and the shared atomic state.
pub struct AudioEngine {
    cmd_tx: Sender<EngineCommand>,
    shared: Arc<SharedAudioState>,
    app_handle: tauri::AppHandle,
}

// Safety: Sender, Arc, and AppHandle are Send + Sync.
unsafe impl Send for AudioEngine {}
unsafe impl Sync for AudioEngine {}

impl AudioEngine {
    /// Spawn the engine thread and return the handle.
    pub fn start(app_handle: tauri::AppHandle) -> Self {
        let shared = Arc::new(SharedAudioState::new());
        let (tx, rx) = crossbeam_channel::unbounded();

        let shared_clone = Arc::clone(&shared);
        let tx_for_thread = tx.clone();
        let handle_for_thread = app_handle.clone();
        std::thread::Builder::new()
            .name("audio-engine".into())
            .spawn(move || engine_loop(rx, tx_for_thread, shared_clone, handle_for_thread))
            .expect("failed to spawn audio-engine thread");

        Self {
            cmd_tx: tx,
            shared,
            app_handle,
        }
    }

    // ── Thin command forwarders & background prepare ────────────────────────

    pub fn play(
        &self,
        file_path: &str,
        crossfade_duration: f64,
        start_offset: f64,
    ) -> Result<(), String> {
        self.play_channel(AudioChannel::Personal, file_path, crossfade_duration, start_offset)
    }

    pub fn play_channel(
        &self,
        channel: AudioChannel,
        file_path: &str,
        crossfade_duration: f64,
        start_offset: f64,
    ) -> Result<(), String> {
        self.play_channel_opts(
            channel,
            file_path,
            crossfade_duration,
            start_offset,
            0.0,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn play_channel_opts(
        &self,
        channel: AudioChannel,
        file_path: &str,
        crossfade_duration: f64,
        seek_offset: f64,
        position_base_offset: f64,
        play_gen: u64,
    ) -> Result<(), String> {
        let ch_state = self.shared.channel_state(channel);
        let cmd_seq = ch_state.cmd_seq.fetch_add(1, Ordering::AcqRel) + 1;
        ch_state.play_gen.store(play_gen, Ordering::Release);
        ch_state.desired_paused.store(false, Ordering::Release);
        *ch_state
            .pending_seek
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *ch_state
            .playing_path
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(file_path.to_string());

        let shared = Arc::clone(&self.shared);
        let cmd_tx = self.cmd_tx.clone();
        let app_handle = self.app_handle.clone();
        let path = file_path.to_string();

        std::thread::Builder::new()
            .name(format!("audio-prep-{:?}-{}", channel, cmd_seq))
            .spawn(move || {
                let st = shared.channel_state(channel);
                if st.cmd_seq.load(Ordering::Acquire) != cmd_seq {
                    return;
                }
                match prepare_source_for_channel(
                    &shared,
                    channel,
                    &path,
                    seek_offset,
                    position_base_offset,
                    crossfade_duration,
                    play_gen,
                    cmd_seq,
                    false,
                    false,
                ) {
                    Ok(Some(prepared)) => {
                        if st.cmd_seq.load(Ordering::Acquire) == cmd_seq {
                            let _ = cmd_tx.send(EngineCommand::InstallPrepared(
                                channel,
                                Box::new(prepared),
                            ));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        if st.cmd_seq.load(Ordering::Acquire) == cmd_seq {
                            st.clear_playing_path();
                            if e.contains("Stream download failed") {
                                crate::stream_buffer::forget(std::path::Path::new(&path));
                            }
                            crate::emit_all(&app_handle, channel.error_event(), e);
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn audio decode thread: {e}"))?;

        Ok(())
    }

    pub fn switch_source(
        &self,
        file_path: &str,
        offset_seconds: f64,
        expected_current_substring: &str,
    ) -> Result<(), String> {
        self.switch_source_channel(
            AudioChannel::Personal,
            file_path,
            offset_seconds,
            expected_current_substring,
        )
    }

    pub fn switch_source_channel(
        &self,
        channel: AudioChannel,
        file_path: &str,
        offset_seconds: f64,
        expected_current_substring: &str,
    ) -> Result<(), String> {
        let ch_state = self.shared.channel_state(channel);
        {
            let guard = ch_state
                .playing_path
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                Some(curr) if curr.contains(expected_current_substring) => {}
                Some(curr) => {
                    log::info!(
                        "Ignoring SwitchSource because current path {} does not contain expected substring {}",
                        curr,
                        expected_current_substring
                    );
                    return Ok(());
                }
                None => return Ok(()),
            }
        }

        let frames = ch_state.position_frames.load(Ordering::Acquire);
        let sr = ch_state.sample_rate.load(Ordering::Acquire);
        let current_pos = if sr > 0 {
            frames as f64 / sr as f64
        } else {
            0.0
        };
        let target_time = current_pos + offset_seconds;
        if !target_time.is_finite() || target_time < 0.0 {
            return Ok(());
        }

        let cmd_seq = ch_state.cmd_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let play_gen = ch_state.play_gen.load(Ordering::Acquire);
        *ch_state
            .playing_path
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(file_path.to_string());

        let shared = Arc::clone(&self.shared);
        let cmd_tx = self.cmd_tx.clone();
        let app_handle = self.app_handle.clone();
        let path = file_path.to_string();

        std::thread::Builder::new()
            .name(format!("audio-switch-{:?}-{}", channel, cmd_seq))
            .spawn(move || {
                let st = shared.channel_state(channel);
                if st.cmd_seq.load(Ordering::Acquire) != cmd_seq {
                    return;
                }
                match prepare_source_for_channel(
                    &shared,
                    channel,
                    &path,
                    target_time,
                    0.0,
                    0.5,
                    play_gen,
                    cmd_seq,
                    true,
                    true,
                ) {
                    Ok(Some(prepared)) => {
                        if st.cmd_seq.load(Ordering::Acquire) == cmd_seq {
                            let _ = cmd_tx.send(EngineCommand::InstallPrepared(
                                channel,
                                Box::new(prepared),
                            ));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        if st.cmd_seq.load(Ordering::Acquire) == cmd_seq {
                            st.clear_playing_path();
                            crate::emit_all(&app_handle, channel.error_event(), e);
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn audio switch thread: {e}"))?;

        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        self.pause_channel(AudioChannel::Personal)
    }

    pub fn pause_channel(&self, channel: AudioChannel) -> Result<(), String> {
        self.shared
            .channel_state(channel)
            .desired_paused
            .store(true, Ordering::Release);
        self.cmd_tx
            .send(EngineCommand::Pause(channel))
            .map_err(|e| e.to_string())
    }

    pub fn resume(&self) -> Result<(), String> {
        self.resume_channel(AudioChannel::Personal)
    }

    pub fn resume_channel(&self, channel: AudioChannel) -> Result<(), String> {
        let ch_state = self.shared.channel_state(channel);
        if !ch_state.has_loaded_track() {
            return Err(format!("No active audio source on {:?} channel", channel));
        }
        ch_state.desired_paused.store(false, Ordering::Release);
        self.cmd_tx
            .send(EngineCommand::Resume(channel))
            .map_err(|e| e.to_string())
    }

    pub fn stop(&self) -> Result<(), String> {
        self.stop_channel(AudioChannel::Personal)
    }

    pub fn stop_channel(&self, channel: AudioChannel) -> Result<(), String> {
        let ch_state = self.shared.channel_state(channel);
        ch_state.cmd_seq.fetch_add(1, Ordering::AcqRel);
        ch_state.desired_paused.store(false, Ordering::Release);
        *ch_state
            .pending_seek
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *ch_state
            .playing_path
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.cmd_tx
            .send(EngineCommand::Stop(channel))
            .map_err(|e| e.to_string())
    }

    pub fn seek(&self, seconds: f64) -> Result<(), String> {
        self.seek_channel(AudioChannel::Personal, seconds)
    }

    pub fn seek_channel(&self, channel: AudioChannel, seconds: f64) -> Result<(), String> {
        let clamped = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            return Ok(());
        };
        let ch_state = self.shared.channel_state(channel);
        let cmd_seq = ch_state.cmd_seq.load(Ordering::Acquire);
        let seek_seq = ch_state.seek_seq.fetch_add(1, Ordering::AcqRel) + 1;
        *ch_state
            .pending_seek
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((cmd_seq, seek_seq, clamped));
        self.cmd_tx
            .send(EngineCommand::Seek(channel, cmd_seq, seek_seq, clamped))
            .map_err(|e| e.to_string())
    }

    pub fn set_volume(&self, value: f32) -> Result<(), String> {
        self.set_volume_channel(AudioChannel::Personal, value)
    }

    pub fn set_volume_channel(&self, channel: AudioChannel, value: f32) -> Result<(), String> {
        // Defensive clamp: callers are supposed to pass 0.0-1.0, and a stray
        // 0-100 value would otherwise be applied as a huge linear gain.
        let value = if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.shared
            .channel_state(channel)
            .volume
            .store(value.to_bits(), Ordering::Relaxed);
        self.cmd_tx
            .send(EngineCommand::SetVolume(channel, value))
            .map_err(|e| e.to_string())
    }

    pub fn set_eq_band(&self, index: usize, gain_db: f32) {
        self.shared.set_eq_gain(index, gain_db);
        // No command needed — the audio callback reads atomics directly.
    }

    pub fn get_position(&self) -> f64 {
        0.0
    }

    pub fn get_eq_gains(&self) -> [f32; 10] {
        self.shared.get_eq_gains()
    }

    /// Release the active CoreAudio `OutputStream` briefly so Bluetooth headsets
    /// can leave HFP/SCO telephony mode (1ch 16 kHz) and renegotiate A2DP stereo
    /// (2ch 44.1 kHz) before active channels rehydrate.
    pub fn refresh_output_device(&self, settle_delay: Duration) -> Result<(), String> {
        self.cmd_tx
            .send(EngineCommand::RefreshOutputDevice(settle_delay))
            .map_err(|e| e.to_string())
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

#[derive(Clone, Debug, PartialEq)]
struct SuspendedTrack {
    path: String,
    resume_secs: f64,
    stream_base_offset: f64,
    play_gen: u64,
    cmd_seq: u64,
    duration_secs: f64,
    sample_rate: u32,
}

struct ChannelSlot {
    channel: AudioChannel,
    sink: Option<Sink>,
    sink_fader: Option<(f32, f32)>,
    fading_out_sinks: Vec<FadingSink>,
    suspended: Option<SuspendedTrack>,
    rehydrating: bool,
    sample_rate: u32,
    duration_secs: f64,
    stream_base_offset: f64,
    play_gen: u64,
    active_cmd_seq: u64,
    last_seek_seq: u64,
    was_empty: bool,
    last_emitted_paused: bool,
    current_playing_path: Option<String>,
}

impl ChannelSlot {
    fn new(channel: AudioChannel) -> Self {
        Self {
            channel,
            sink: None,
            sink_fader: None,
            fading_out_sinks: Vec::new(),
            suspended: None,
            rehydrating: false,
            sample_rate: 44100,
            duration_secs: 0.0,
            stream_base_offset: 0.0,
            play_gen: 0,
            active_cmd_seq: 0,
            last_seek_seq: 0,
            was_empty: true,
            last_emitted_paused: false,
            current_playing_path: None,
        }
    }

    fn is_actively_playing(&self) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| !s.is_paused() && !s.empty())
            || self
                .fading_out_sinks
                .iter()
                .any(|fs| !fs.sink.is_paused() && !fs.sink.empty())
    }

    fn is_paused_or_suspended(&self) -> bool {
        self.suspended.is_some() || self.sink.as_ref().is_some_and(|s| s.is_paused())
    }

    fn should_pause_on_install(
        &self,
        prepared: &PreparedPlay,
        ch_state: &ChannelSharedState,
    ) -> bool {
        if prepared.preserve_paused {
            self.is_paused_or_suspended() || ch_state.desired_paused.load(Ordering::Acquire)
        } else {
            ch_state.desired_paused.load(Ordering::Acquire)
        }
    }

    fn effective_duration_for_prepared(&self, prepared: &PreparedPlay) -> f64 {
        if prepared.duration_secs > 0.0 {
            prepared.duration_secs
        } else if let Some(ref susp) = self.suspended {
            if susp.cmd_seq == prepared.cmd_seq && susp.duration_secs > 0.0 {
                susp.duration_secs
            } else {
                0.0
            }
        } else {
            0.0
        }
    }

    /// Update paused track state without opening a CoreAudio `OutputStream`.
    fn install_prepared_while_hibernated(
        &mut self,
        prepared: PreparedPlay,
        shared: &Arc<SharedAudioState>,
    ) -> Option<(f64, f64, u64)> {
        let ch_state = shared.channel_state(self.channel);
        if prepared.cmd_seq != ch_state.cmd_seq.load(Ordering::Acquire) {
            self.rehydrating = false;
            return None;
        }

        let pending_seek_for_seq = {
            let mut guard = ch_state
                .pending_seek
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match *guard {
                Some((seq, seek_seq, secs)) if seq == prepared.cmd_seq => {
                    *guard = None;
                    Some((seek_seq, secs))
                }
                _ => None,
            }
        };

        let mut source_pos = prepared.actual_start_secs;
        if let Some((seek_seq, target_secs)) = pending_seek_for_seq {
            self.last_seek_seq = seek_seq;
            if target_secs.is_finite() {
                source_pos = (target_secs - prepared.position_base_offset).max(0.0);
            }
        }

        let initial_secs = (prepared.position_base_offset + source_pos).max(0.0);
        let effective_duration = self.effective_duration_for_prepared(&prepared);
        let initial_frames = (initial_secs * prepared.sample_rate as f64) as u64;

        ch_state.position_generation.fetch_add(1, Ordering::AcqRel);
        ch_state
            .sample_rate
            .store(prepared.sample_rate, Ordering::Release);
        ch_state
            .position_frames
            .store(initial_frames, Ordering::Release);

        if let Some(s) = self.sink.take() {
            s.stop();
        }
        for fs in self.fading_out_sinks.drain(..) {
            fs.sink.stop();
        }
        self.sink_fader = None;
        self.rehydrating = false;
        self.was_empty = false;
        self.last_emitted_paused = true;
        self.sample_rate = prepared.sample_rate;
        self.duration_secs = effective_duration;
        self.stream_base_offset = prepared.position_base_offset;
        self.play_gen = prepared.play_gen;
        self.active_cmd_seq = prepared.cmd_seq;
        self.current_playing_path = Some(prepared.path.clone());
        self.suspended = Some(SuspendedTrack {
            path: prepared.path,
            resume_secs: initial_secs,
            stream_base_offset: prepared.position_base_offset,
            play_gen: prepared.play_gen,
            cmd_seq: prepared.cmd_seq,
            duration_secs: effective_duration,
            sample_rate: prepared.sample_rate,
        });

        Some((effective_duration, initial_secs, prepared.play_gen))
    }

    fn install_prepared(
        &mut self,
        mut prepared: PreparedPlay,
        tick_ms: f32,
        new_sink: Sink,
        shared: &Arc<SharedAudioState>,
        app_handle: &tauri::AppHandle,
    ) {
        let ch_state = shared.channel_state(self.channel);
        if prepared.cmd_seq != ch_state.cmd_seq.load(Ordering::Acquire) {
            new_sink.stop();
            return;
        }

        let should_pause = self.should_pause_on_install(&prepared, ch_state);
        let effective_duration = self.effective_duration_for_prepared(&prepared);
        self.suspended = None;
        self.rehydrating = false;

        let global_vol = f32::from_bits(ch_state.volume.load(Ordering::Relaxed));

        if let Some(s) = self.sink.take() {
            if prepared.crossfade_duration > 0.0 {
                let step = 1.0 / (prepared.crossfade_duration as f32 * 1000.0 / tick_ms).max(1.0);
                let current_multiplier = self.sink_fader.map(|f| f.0).unwrap_or(1.0);
                self.fading_out_sinks.push(FadingSink {
                    sink: s,
                    current_vol: current_multiplier,
                    step,
                });
                self.sink_fader = Some((0.0, step));
            } else {
                s.stop();
                self.sink_fader = None;
            }
        } else {
            self.sink_fader = None;
        }

        if self.sink_fader.is_some() {
            new_sink.set_volume(0.0);
        } else {
            new_sink.set_volume(global_vol);
        }

        let new_gen = ch_state.position_generation.fetch_add(1, Ordering::AcqRel) + 1;
        prepared.eq_src.set_generation(new_gen);
        ch_state
            .sample_rate
            .store(prepared.sample_rate, Ordering::Release);

        // Always append while paused so any pending seek completes before audio begins flowing.
        new_sink.pause();
        new_sink.append(prepared.eq_src);

        let pending_seek_for_seq = {
            let mut guard = ch_state
                .pending_seek
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match *guard {
                Some((seq, seek_seq, secs)) if seq == prepared.cmd_seq => {
                    *guard = None;
                    Some((seek_seq, secs))
                }
                _ => None,
            }
        };

        let mut source_pos = prepared.actual_start_secs;
        if let Some((seek_seq, target_secs)) = pending_seek_for_seq {
            self.last_seek_seq = seek_seq;
            if target_secs.is_finite() {
                let target_local = (target_secs - prepared.position_base_offset).max(0.0);
                match new_sink.try_seek(Duration::from_secs_f64(target_local)) {
                    Ok(()) => {
                        source_pos = target_local;
                    }
                    Err(e) => {
                        log::warn!("Deferred install seek to {target_secs}s failed: {e}");
                    }
                }
            }
        }

        let initial_secs = (prepared.position_base_offset + source_pos).max(0.0);
        let initial_frames = (initial_secs * prepared.sample_rate as f64) as u64;
        ch_state
            .position_frames
            .store(initial_frames, Ordering::Release);

        if !should_pause {
            new_sink.play();
        }

        self.was_empty = false;
        self.last_emitted_paused = should_pause;
        self.sink = Some(new_sink);
        self.sample_rate = prepared.sample_rate;
        self.duration_secs = effective_duration;
        self.stream_base_offset = prepared.position_base_offset;
        self.play_gen = prepared.play_gen;
        self.active_cmd_seq = prepared.cmd_seq;
        self.current_playing_path = Some(prepared.path);

        crate::emit_all(app_handle, self.channel.duration_event(), self.duration_secs);
        crate::emit_all(
            app_handle,
            self.channel.position_event(),
            (initial_secs, !should_pause, self.play_gen),
        );
    }

    fn pause(&mut self) {
        if let Some(ref s) = self.sink {
            s.pause();
            self.last_emitted_paused = false;
        }
        for fs in &self.fading_out_sinks {
            fs.sink.pause();
        }
    }

    fn resume(&mut self) {
        if let Some(ref s) = self.sink {
            s.play();
        }
        for fs in &self.fading_out_sinks {
            fs.sink.play();
        }
        self.last_emitted_paused = false;
    }

    fn stop(&mut self, shared: &Arc<SharedAudioState>, app_handle: &tauri::AppHandle) {
        let had_sink =
            self.sink.is_some() || !self.fading_out_sinks.is_empty() || self.suspended.is_some();
        let old_gen = self.play_gen;
        if let Some(s) = self.sink.take() {
            s.stop();
        }
        for fs in self.fading_out_sinks.drain(..) {
            fs.sink.stop();
        }
        self.sink_fader = None;
        self.suspended = None;
        self.rehydrating = false;
        self.was_empty = true;
        self.last_emitted_paused = false;
        self.current_playing_path = None;
        self.stream_base_offset = 0.0;
        let ch_state = shared.channel_state(self.channel);
        ch_state.position_generation.fetch_add(1, Ordering::AcqRel);
        ch_state.position_frames.store(0, Ordering::Release);
        self.active_cmd_seq = ch_state.cmd_seq.load(Ordering::Acquire);
        if had_sink {
            crate::emit_all(
                app_handle,
                self.channel.position_event(),
                (0.0f64, false, old_gen),
            );
        }
    }

    fn seek(
        &mut self,
        cmd_seq: u64,
        seek_seq: u64,
        secs: f64,
        shared: &Arc<SharedAudioState>,
    ) {
        if self.active_cmd_seq != cmd_seq || seek_seq <= self.last_seek_seq {
            return;
        }
        if !secs.is_finite() {
            return;
        }
        let ch_state = shared.channel_state(self.channel);
        if let Some(ref s) = self.sink {
            self.last_seek_seq = seek_seq;
            {
                let mut guard = ch_state
                    .pending_seek
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some((_, p_sid, _)) = *guard {
                    if p_sid <= seek_seq {
                        *guard = None;
                    }
                }
            }
            let target_local = (secs - self.stream_base_offset).max(0.0);
            let effective_secs = self.stream_base_offset + target_local;
            if let Err(e) = s.try_seek(Duration::from_secs_f64(target_local)) {
                log::warn!("Seek failed: {e}");
            } else {
                let target_frames = (effective_secs * self.sample_rate as f64) as u64;
                ch_state
                    .position_frames
                    .store(target_frames, Ordering::Release);
                self.last_emitted_paused = false;
            }
        } else if let Some(ref mut susp) = self.suspended {
            let target_local = (secs - susp.stream_base_offset).max(0.0);
            let effective_secs = susp.stream_base_offset + target_local;
            susp.resume_secs = effective_secs;
            let target_frames = (effective_secs * susp.sample_rate.max(1) as f64) as u64;
            ch_state
                .position_frames
                .store(target_frames, Ordering::Release);
            if !self.rehydrating {
                self.last_seek_seq = seek_seq;
                let mut guard = ch_state
                    .pending_seek
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some((_, p_sid, _)) = *guard {
                    if p_sid <= seek_seq {
                        *guard = None;
                    }
                }
            }
        }
    }

    /// Drain sinks before dropping the shared `OutputStream`, saving paused
    /// channel state into `self.suspended` for on-demand rehydration.
    fn hibernate_for_stream_drop<F: FnOnce()>(
        &mut self,
        shared: &Arc<SharedAudioState>,
        on_unreported_ended: F,
    ) {
        for fs in self.fading_out_sinks.drain(..) {
            fs.sink.stop();
        }
        self.sink_fader = None;

        if let Some(s) = self.sink.take() {
            let ch_state = shared.channel_state(self.channel);
            let is_paused = s.is_paused();
            if s.empty() && !self.was_empty && !is_paused {
                self.was_empty = true;
                on_unreported_ended();
            }
            let keep_suspended =
                (is_paused || ch_state.desired_paused.load(Ordering::Acquire)) && !s.empty();
            s.stop();

            if keep_suspended {
                if let Some(path) = self.current_playing_path.clone() {
                    let sr = self.sample_rate.max(1);
                    let frames = ch_state.position_frames.load(Ordering::Acquire);
                    let resume_secs = (frames as f64 / sr as f64).max(self.stream_base_offset);
                    self.suspended = Some(SuspendedTrack {
                        path,
                        resume_secs,
                        stream_base_offset: self.stream_base_offset,
                        play_gen: self.play_gen,
                        cmd_seq: self.active_cmd_seq,
                        duration_secs: self.duration_secs,
                        sample_rate: sr,
                    });
                }
            } else {
                self.suspended = None;
                self.current_playing_path = None;
                if self.active_cmd_seq == ch_state.cmd_seq.load(Ordering::Acquire) {
                    ch_state.clear_playing_path();
                }
            }
            self.rehydrating = false;
        }
    }

    /// Tear down active/paused sinks before reopening `OutputStream` on a newly
    /// selected default output device. Preserves exact position for both active
    /// and paused tracks and returns `true` if the channel was actively playing
    /// and should be rehydrated immediately on the new device.
    fn suspend_for_device_switch<F: FnOnce()>(
        &mut self,
        shared: &Arc<SharedAudioState>,
        on_unreported_ended: F,
    ) -> bool {
        for fs in self.fading_out_sinks.drain(..) {
            fs.sink.stop();
        }
        self.sink_fader = None;

        if let Some(s) = self.sink.take() {
            let ch_state = shared.channel_state(self.channel);
            let was_empty_now = s.empty();
            let is_paused = s.is_paused();
            let desired_paused = ch_state.desired_paused.load(Ordering::Acquire);
            if was_empty_now && !self.was_empty && !is_paused {
                self.was_empty = true;
                on_unreported_ended();
            }
            let was_actively_playing = !is_paused && !was_empty_now && !desired_paused;
            s.stop();

            if !was_empty_now {
                if let Some(path) = self.current_playing_path.clone() {
                    let sr = self.sample_rate.max(1);
                    let frames = ch_state.position_frames.load(Ordering::Acquire);
                    let resume_secs = (frames as f64 / sr as f64).max(self.stream_base_offset);
                    self.suspended = Some(SuspendedTrack {
                        path,
                        resume_secs,
                        stream_base_offset: self.stream_base_offset,
                        play_gen: self.play_gen,
                        cmd_seq: self.active_cmd_seq,
                        duration_secs: self.duration_secs,
                        sample_rate: sr,
                    });
                }
            } else {
                self.suspended = None;
                self.current_playing_path = None;
                if self.active_cmd_seq == ch_state.cmd_seq.load(Ordering::Acquire) {
                    ch_state.clear_playing_path();
                }
            }
            self.rehydrating = false;
            return was_actively_playing;
        }

        // Preserve `self.rehydrating` and `self.suspended` when no sink is open yet.
        false
    }

    fn begin_rehydrate(
        &mut self,
        shared: &Arc<SharedAudioState>,
        cmd_tx: &Sender<EngineCommand>,
    ) -> Result<bool, String> {
        if self.rehydrating {
            return Ok(false);
        }
        let Some(susp) = self.suspended.clone() else {
            return Ok(false);
        };
        let ch_state = shared.channel_state(self.channel);
        if ch_state.cmd_seq.load(Ordering::Acquire) != susp.cmd_seq {
            self.suspended = None;
            self.rehydrating = false;
            return Ok(false);
        }

        self.rehydrating = true;
        let channel = self.channel;
        let shared_clone = Arc::clone(shared);
        let tx = cmd_tx.clone();
        let local_seek = (susp.resume_secs - susp.stream_base_offset).max(0.0);

        std::thread::Builder::new()
            .name(format!("audio-rehydrate-{:?}-{}", channel, susp.cmd_seq))
            .spawn(move || {
                match prepare_source_for_channel(
                    &shared_clone,
                    channel,
                    &susp.path,
                    local_seek,
                    susp.stream_base_offset,
                    0.0,
                    susp.play_gen,
                    susp.cmd_seq,
                    false,
                    false,
                ) {
                    Ok(Some(prepared)) => {
                        let _ = tx.send(EngineCommand::InstallPrepared(
                            channel,
                            Box::new(prepared),
                        ));
                    }
                    Ok(None) => {
                        let _ = tx.send(EngineCommand::RehydrateAborted(channel, susp.cmd_seq));
                    }
                    Err(e) => {
                        let _ = tx.send(EngineCommand::RehydrateFailed(channel, susp.cmd_seq, e));
                    }
                }
            })
            .map_err(|e| {
                self.rehydrating = false;
                format!("Failed to spawn audio rehydrate thread: {e}")
            })?;

        Ok(true)
    }

    fn set_volume(&mut self, v: f32) {
        if let Some(ref s) = self.sink {
            let mult = self.sink_fader.map(|f| f.0).unwrap_or(1.0);
            s.set_volume(v * mult);
        }
        for fs in &mut self.fading_out_sinks {
            fs.sink.set_volume(v * fs.current_vol);
        }
    }

    fn tick(&mut self, shared: &Arc<SharedAudioState>, app_handle: &tauri::AppHandle) {
        let ch_state = shared.channel_state(self.channel);
        let global_vol = f32::from_bits(ch_state.volume.load(Ordering::Relaxed));
        let engine_paused = self.sink.as_ref().map(|s| s.is_paused()).unwrap_or(false);

        if !engine_paused {
            self.fading_out_sinks.retain_mut(|fs| {
                fs.current_vol -= fs.step;
                if fs.current_vol <= 0.0 {
                    fs.sink.stop();
                    false
                } else {
                    fs.sink.set_volume(global_vol * fs.current_vol);
                    true
                }
            });

            if let Some(ref mut fader) = self.sink_fader {
                fader.0 += fader.1;
                if fader.0 >= 1.0 {
                    fader.0 = 1.0;
                    if let Some(ref s) = self.sink {
                        s.set_volume(global_vol);
                    }
                } else if let Some(ref s) = self.sink {
                    s.set_volume(global_vol * fader.0);
                }
            }
            if self.sink_fader.map(|f| f.0 >= 1.0).unwrap_or(false) {
                self.sink_fader = None;
            }
        }

        if let Some(ref s) = self.sink {
            let frames = ch_state.position_frames.load(Ordering::Relaxed);
            let pos = if self.sample_rate > 0 {
                frames as f64 / self.sample_rate as f64
            } else {
                0.0
            };
            let playing = !s.is_paused() && !s.empty();
            if playing {
                self.last_emitted_paused = false;
                crate::emit_all(
                    app_handle,
                    self.channel.position_event(),
                    (pos, true, self.play_gen),
                );
            } else if !self.last_emitted_paused {
                self.last_emitted_paused = true;
                crate::emit_all(
                    app_handle,
                    self.channel.position_event(),
                    (pos, false, self.play_gen),
                );
            }

            if s.empty() && !self.was_empty {
                self.was_empty = true;
                if self.active_cmd_seq == ch_state.cmd_seq.load(Ordering::Acquire) {
                    ch_state.clear_playing_path();
                }
                crate::emit_all(app_handle, self.channel.ended_event(), ());
            }
            if !s.empty() {
                self.was_empty = false;
            }
        }
    }
}

fn should_release_idle_stream(
    has_stream: bool,
    any_active: bool,
    any_rehydrating: bool,
    idle_since: &mut Option<Instant>,
    now: Instant,
    release_after: Duration,
) -> bool {
    if !has_stream || any_active || any_rehydrating {
        *idle_since = None;
        return false;
    }
    match *idle_since {
        Some(started) => now.saturating_duration_since(started) >= release_after,
        None => {
            *idle_since = Some(now);
            false
        }
    }
}

fn create_sink_with_recovery(
    active_stream: &mut Option<(OutputStream, rodio::OutputStreamHandle)>,
    active_device: &mut Option<String>,
    last_device_poll: &mut Instant,
    channel: AudioChannel,
    app_handle: &tauri::AppHandle,
) -> Option<Sink> {
    if let Some((_, ref handle)) = active_stream {
        if let Ok(sink) = Sink::try_new(handle) {
            return Some(sink);
        }
        log::warn!(
            "Active CoreAudio OutputStream handle failed on {:?}; recreating OutputStream on demand",
            channel
        );
        *active_stream = None;
        *active_device = None;
    }

    match OutputStream::try_default() {
        Ok((stream, handle)) => match Sink::try_new(&handle) {
            Ok(sink) => {
                *active_device = current_default_output_device_id();
                *last_device_poll = Instant::now();
                *active_stream = Some((stream, handle));
                Some(sink)
            }
            Err(e) => {
                *active_device = None;
                log::error!("Play Sink error after stream init on {:?}: {e}", channel);
                crate::emit_all(
                    app_handle,
                    channel.error_event(),
                    format!("Play Sink error: {e}"),
                );
                None
            }
        },
        Err(e) => {
            *active_device = None;
            log::error!("Audio output init failed on {:?}: {e}", channel);
            crate::emit_all(
                app_handle,
                channel.error_event(),
                format!("Audio output init failed: {e}"),
            );
            None
        }
    }
}

fn engine_loop(
    rx: Receiver<EngineCommand>,
    cmd_tx: Sender<EngineCommand>,
    shared: Arc<SharedAudioState>,
    app_handle: tauri::AppHandle,
) {
    let mut active_stream: Option<(OutputStream, rodio::OutputStreamHandle)> = None;
    let mut active_device: Option<String> = None;
    let mut deferred_rehydrate: Option<DeferredRehydrate> = None;
    let mut last_device_poll = Instant::now();
    let mut personal_slot = ChannelSlot::new(AudioChannel::Personal);
    let mut room_slot = ChannelSlot::new(AudioChannel::Room);
    let tick_ms: f32 = TICK_MS as f32;
    let tick_duration = Duration::from_millis(TICK_MS);
    let mut next_tick = Instant::now() + tick_duration;
    let mut idle_since: Option<Instant> = None;

    fn slot<'a>(
        ch: AudioChannel,
        personal: &'a mut ChannelSlot,
        room: &'a mut ChannelSlot,
    ) -> &'a mut ChannelSlot {
        match ch {
            AudioChannel::Personal => personal,
            AudioChannel::Room => room,
        }
    }

    loop {
        // When no CoreAudio stream is open and nothing is rehydrating, block on
        // rx.recv() with zero periodic timer wakeups and 0% CPU usage.
        let sleeping_cold = active_stream.is_none()
            && !personal_slot.rehydrating
            && !room_slot.rehydrating
            && deferred_rehydrate.is_none();

        let first_cmd = if sleeping_cold {
            match rx.recv() {
                Ok(cmd) => {
                    next_tick = Instant::now() + tick_duration;
                    Some(cmd)
                }
                Err(_) => return,
            }
        } else {
            let now = Instant::now();
            let mut wait = next_tick.saturating_duration_since(now);
            if let Some(ref d) = deferred_rehydrate {
                wait = wait.min(d.due_at.saturating_duration_since(now));
            }
            match rx.recv_timeout(wait) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };

        // Drain pending commands and coalesce consecutive InstallPrepared commands per channel.
        let mut commands: Vec<EngineCommand> = Vec::new();
        let mut pending_install_personal: Option<EngineCommand> = None;
        let mut pending_install_room: Option<EngineCommand> = None;
        let mut pending_first = first_cmd;
        loop {
            let next_msg = if let Some(cmd) = pending_first.take() {
                Ok(cmd)
            } else {
                rx.try_recv()
            };
            match next_msg {
                Ok(EngineCommand::InstallPrepared(AudioChannel::Personal, prepared)) => {
                    pending_install_personal =
                        Some(EngineCommand::InstallPrepared(AudioChannel::Personal, prepared));
                }
                Ok(EngineCommand::InstallPrepared(AudioChannel::Room, prepared)) => {
                    pending_install_room =
                        Some(EngineCommand::InstallPrepared(AudioChannel::Room, prepared));
                }
                Ok(other) => {
                    if let Some(inst) = pending_install_personal.take() {
                        commands.push(inst);
                    }
                    if let Some(inst) = pending_install_room.take() {
                        commands.push(inst);
                    }
                    commands.push(other);
                }
                Err(TryRecvError::Empty) => {
                    if let Some(inst) = pending_install_personal.take() {
                        commands.push(inst);
                    }
                    if let Some(inst) = pending_install_room.take() {
                        commands.push(inst);
                    }
                    break;
                }
                Err(TryRecvError::Disconnected) => return,
            }
        }

        for cmd in commands {
            match cmd {
                EngineCommand::InstallPrepared(ch, prepared) => {
                    if deferred_rehydrate
                        .as_mut()
                        .is_some_and(|d| d.clear_channel(ch))
                    {
                        deferred_rehydrate = None;
                    }
                    let ch_state = shared.channel_state(ch);
                    let current_seq = ch_state.cmd_seq.load(Ordering::Acquire);
                    let should_pause = {
                        let target_slot = slot(ch, &mut personal_slot, &mut room_slot);
                        if prepared.cmd_seq != current_seq {
                            if target_slot.suspended.as_ref().is_some_and(|s| {
                                s.cmd_seq == prepared.cmd_seq || s.cmd_seq != current_seq
                            }) {
                                target_slot.suspended = None;
                                target_slot.rehydrating = false;
                            }
                            continue;
                        }
                        target_slot.should_pause_on_install(&prepared, ch_state)
                    };

                    if active_stream.is_none() && should_pause {
                        let target_slot = slot(ch, &mut personal_slot, &mut room_slot);
                        if let Some((dur, pos, play_gen)) =
                            target_slot.install_prepared_while_hibernated(*prepared, &shared)
                        {
                            crate::emit_all(&app_handle, ch.duration_event(), dur);
                            crate::emit_all(
                                &app_handle,
                                ch.position_event(),
                                (pos, false, play_gen),
                            );
                        }
                        continue;
                    }

                    if active_stream.is_some() {
                        let current_device = current_default_output_device_id();
                        if has_output_device_changed(&active_device, &current_device) {
                            log::info!(
                                "Default audio output changed before install ({:?} -> {:?}); migrating OutputStream",
                                active_device,
                                current_device
                            );
                            let other_ch = match ch {
                                AudioChannel::Personal => AudioChannel::Room,
                                AudioChannel::Room => AudioChannel::Personal,
                            };
                            let rehydrate_other = {
                                let other_slot = slot(other_ch, &mut personal_slot, &mut room_slot);
                                other_slot.suspend_for_device_switch(&shared, || {
                                    crate::emit_all(&app_handle, other_ch.ended_event(), ());
                                })
                            };
                            {
                                let installing_slot = slot(ch, &mut personal_slot, &mut room_slot);
                                for fs in installing_slot.fading_out_sinks.drain(..) {
                                    fs.sink.stop();
                                }
                                installing_slot.sink_fader = None;
                                if let Some(stale) = installing_slot.sink.take() {
                                    stale.stop();
                                }
                            }
                            active_stream = None;
                            active_device = None;
                            idle_since = None;
                            last_device_poll = Instant::now();
                            if rehydrate_other {
                                let other_slot = slot(other_ch, &mut personal_slot, &mut room_slot);
                                if let Err(e) = other_slot.begin_rehydrate(&shared, &cmd_tx) {
                                    crate::emit_all(&app_handle, other_ch.error_event(), e);
                                }
                            }
                        }
                    }

                    let target_slot = slot(ch, &mut personal_slot, &mut room_slot);
                    if let Some(new_sink) = create_sink_with_recovery(
                        &mut active_stream,
                        &mut active_device,
                        &mut last_device_poll,
                        ch,
                        &app_handle,
                    ) {
                        target_slot.install_prepared(
                            *prepared,
                            tick_ms,
                            new_sink,
                            &shared,
                            &app_handle,
                        );
                    } else {
                        target_slot.rehydrating = false;
                    }
                }
                EngineCommand::Pause(ch) => {
                    if deferred_rehydrate
                        .as_mut()
                        .is_some_and(|d| d.clear_channel(ch))
                    {
                        deferred_rehydrate = None;
                    }
                    slot(ch, &mut personal_slot, &mut room_slot).pause();
                }
                EngineCommand::Resume(ch) => {
                    if deferred_rehydrate
                        .as_mut()
                        .is_some_and(|d| d.clear_channel(ch))
                    {
                        deferred_rehydrate = None;
                    }
                    let has_live_sink = slot(ch, &mut personal_slot, &mut room_slot).sink.is_some();
                    if has_live_sink && active_stream.is_some() {
                        let current_device = current_default_output_device_id();
                        if has_output_device_changed(&active_device, &current_device) {
                            log::info!(
                                "Default audio output changed on Resume({:?}) ({:?} -> {:?}); migrating OutputStream",
                                ch,
                                active_device,
                                current_device
                            );
                            let other_ch = match ch {
                                AudioChannel::Personal => AudioChannel::Room,
                                AudioChannel::Room => AudioChannel::Personal,
                            };
                            let _ = slot(ch, &mut personal_slot, &mut room_slot)
                                .suspend_for_device_switch(&shared, || {
                                    crate::emit_all(&app_handle, ch.ended_event(), ());
                                });
                            let rehydrate_other = slot(other_ch, &mut personal_slot, &mut room_slot)
                                .suspend_for_device_switch(&shared, || {
                                    crate::emit_all(&app_handle, other_ch.ended_event(), ());
                                });
                            active_stream = None;
                            active_device = None;
                            idle_since = None;
                            last_device_poll = Instant::now();
                            if let Err(e) = slot(ch, &mut personal_slot, &mut room_slot)
                                .begin_rehydrate(&shared, &cmd_tx)
                            {
                                crate::emit_all(&app_handle, ch.error_event(), e);
                            }
                            if rehydrate_other {
                                if let Err(e) = slot(other_ch, &mut personal_slot, &mut room_slot)
                                    .begin_rehydrate(&shared, &cmd_tx)
                                {
                                    crate::emit_all(&app_handle, other_ch.error_event(), e);
                                }
                            }
                            continue;
                        }
                    }
                    let target_slot = slot(ch, &mut personal_slot, &mut room_slot);
                    if target_slot.sink.is_some() {
                        target_slot.resume();
                    } else if target_slot.suspended.is_some() {
                        if let Err(e) = target_slot.begin_rehydrate(&shared, &cmd_tx) {
                            crate::emit_all(&app_handle, ch.error_event(), e);
                        }
                    }
                }
                EngineCommand::Stop(ch) => {
                    if deferred_rehydrate
                        .as_mut()
                        .is_some_and(|d| d.clear_channel(ch))
                    {
                        deferred_rehydrate = None;
                    }
                    slot(ch, &mut personal_slot, &mut room_slot).stop(&shared, &app_handle);
                }
                EngineCommand::Seek(ch, cmd_seq, seek_seq, secs) => {
                    slot(ch, &mut personal_slot, &mut room_slot).seek(
                        cmd_seq,
                        seek_seq,
                        secs,
                        &shared,
                    );
                }
                EngineCommand::SetVolume(ch, v) => {
                    slot(ch, &mut personal_slot, &mut room_slot).set_volume(v);
                }
                EngineCommand::RehydrateAborted(ch, seq) => {
                    let target_slot = slot(ch, &mut personal_slot, &mut room_slot);
                    let current_seq = shared.channel_state(ch).cmd_seq.load(Ordering::Acquire);
                    if target_slot
                        .suspended
                        .as_ref()
                        .is_some_and(|s| s.cmd_seq == seq)
                    {
                        target_slot.rehydrating = false;
                        if current_seq != seq {
                            target_slot.suspended = None;
                        }
                    }
                }
                EngineCommand::RehydrateFailed(ch, seq, err) => {
                    let target_slot = slot(ch, &mut personal_slot, &mut room_slot);
                    let current_seq = shared.channel_state(ch).cmd_seq.load(Ordering::Acquire);
                    if target_slot
                        .suspended
                        .as_ref()
                        .is_some_and(|s| s.cmd_seq == seq)
                    {
                        target_slot.rehydrating = false;
                        target_slot.suspended = None;
                        target_slot.current_playing_path = None;
                    }
                    if current_seq == seq {
                        shared.channel_state(ch).clear_playing_path();
                        crate::emit_all(&app_handle, ch.error_event(), err);
                    }
                }
                EngineCommand::RefreshOutputDevice(settle_delay) => {
                    if active_stream.is_some() {
                        log::info!(
                            "Refreshing CoreAudio OutputStream (settle {:?}) to restore default device profile",
                            settle_delay
                        );
                        let rehydrate_personal =
                            personal_slot.suspend_for_device_switch(&shared, || {
                                crate::emit_all(
                                    &app_handle,
                                    AudioChannel::Personal.ended_event(),
                                    (),
                                );
                            });
                        let rehydrate_room = room_slot.suspend_for_device_switch(&shared, || {
                            crate::emit_all(&app_handle, AudioChannel::Room.ended_event(), ());
                        });
                        active_stream = None;
                        active_device = None;
                        idle_since = None;
                        last_device_poll = Instant::now();
                        if rehydrate_personal || rehydrate_room {
                            if settle_delay.is_zero() {
                                if rehydrate_personal {
                                    if let Err(e) =
                                        personal_slot.begin_rehydrate(&shared, &cmd_tx)
                                    {
                                        crate::emit_all(
                                            &app_handle,
                                            AudioChannel::Personal.error_event(),
                                            e,
                                        );
                                    }
                                }
                                if rehydrate_room {
                                    if let Err(e) = room_slot.begin_rehydrate(&shared, &cmd_tx) {
                                        crate::emit_all(
                                            &app_handle,
                                            AudioChannel::Room.error_event(),
                                            e,
                                        );
                                    }
                                }
                            } else {
                                let due_at = Instant::now() + settle_delay;
                                if let Some(ref mut d) = deferred_rehydrate {
                                    d.merge(due_at, rehydrate_personal, rehydrate_room);
                                } else {
                                    deferred_rehydrate = Some(DeferredRehydrate {
                                        due_at,
                                        personal: rehydrate_personal,
                                        room: rehydrate_room,
                                    });
                                }
                            }
                        }
                    } else if let Some(ref mut d) = deferred_rehydrate {
                        d.due_at = d.due_at.max(Instant::now() + settle_delay);
                    }
                }
                EngineCommand::Shutdown => return,
            }
        }

        if deferred_rehydrate
            .as_ref()
            .is_some_and(|d| Instant::now() >= d.due_at)
        {
            if let Some(d) = deferred_rehydrate.take() {
                if d.personal
                    && !shared
                        .channel_state(AudioChannel::Personal)
                        .desired_paused
                        .load(Ordering::Acquire)
                {
                    if let Err(e) = personal_slot.begin_rehydrate(&shared, &cmd_tx) {
                        crate::emit_all(&app_handle, AudioChannel::Personal.error_event(), e);
                    }
                }
                if d.room
                    && !shared
                        .channel_state(AudioChannel::Room)
                        .desired_paused
                        .load(Ordering::Acquire)
                {
                    if let Err(e) = room_slot.begin_rehydrate(&shared, &cmd_tx) {
                        crate::emit_all(&app_handle, AudioChannel::Room.error_event(), e);
                    }
                }
            }
        }

        let now = Instant::now();
        if now >= next_tick {
            if active_stream.is_some() {
                if now.saturating_duration_since(last_device_poll) >= DEVICE_POLL_INTERVAL {
                    last_device_poll = now;
                    let current_device = current_default_output_device_id();
                    if has_output_device_changed(&active_device, &current_device) {
                        log::info!(
                            "Default audio output changed ({:?} -> {:?}); migrating active channels",
                            active_device,
                            current_device
                        );
                        let rehydrate_personal =
                            personal_slot.suspend_for_device_switch(&shared, || {
                                crate::emit_all(
                                    &app_handle,
                                    AudioChannel::Personal.ended_event(),
                                    (),
                                );
                            });
                        let rehydrate_room = room_slot.suspend_for_device_switch(&shared, || {
                            crate::emit_all(&app_handle, AudioChannel::Room.ended_event(), ());
                        });
                        active_stream = None;
                        active_device = None;
                        idle_since = None;
                        if rehydrate_personal {
                            if let Err(e) = personal_slot.begin_rehydrate(&shared, &cmd_tx) {
                                crate::emit_all(
                                    &app_handle,
                                    AudioChannel::Personal.error_event(),
                                    e,
                                );
                            }
                        }
                        if rehydrate_room {
                            if let Err(e) = room_slot.begin_rehydrate(&shared, &cmd_tx) {
                                crate::emit_all(
                                    &app_handle,
                                    AudioChannel::Room.error_event(),
                                    e,
                                );
                            }
                        }
                    }
                }
                if active_stream.is_some() {
                    personal_slot.tick(&shared, &app_handle);
                    room_slot.tick(&shared, &app_handle);
                }
            }
            next_tick += tick_duration;
            if next_tick <= now {
                next_tick = now + tick_duration;
            }
        }

        let any_active = personal_slot.is_actively_playing() || room_slot.is_actively_playing();
        let any_rehydrating = personal_slot.rehydrating || room_slot.rehydrating;
        if should_release_idle_stream(
            active_stream.is_some(),
            any_active,
            any_rehydrating,
            &mut idle_since,
            Instant::now(),
            IDLE_STREAM_RELEASE_DURATION,
        ) {
            for target_slot in [&mut personal_slot, &mut room_slot] {
                let ch = target_slot.channel;
                target_slot.hibernate_for_stream_drop(&shared, || {
                    crate::emit_all(&app_handle, ch.ended_event(), ());
                });
            }
            active_stream = None;
            active_device = None;
            idle_since = None;
        }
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

    #[test]
    fn test_adversarial_audio_engine_direct_eq_sync() {
        let shared = SharedAudioState::new();

        // 1. Initial gains must all be 0.0 dB
        let init_gains = shared.get_eq_gains();
        assert_eq!(
            init_gains, [0.0; 10],
            "All 10 EQ bands must default to 0.0 dB"
        );

        // 2. Set each band individually and verify real-time state synchronization
        let test_gains: [f32; 10] = [-12.0, -8.5, -4.0, -1.0, 0.0, 2.5, 5.0, 7.5, 10.0, 12.0];
        for (idx, &gain) in test_gains.iter().enumerate() {
            shared.set_eq_gain(idx, gain);
            let current = shared.get_eq_gains();
            assert!(
                (current[idx] - gain).abs() < 1e-5,
                "Band {} must immediately reflect gain {}: got {}",
                idx,
                gain,
                current[idx]
            );
        }

        // 3. Verify complete gains array matches test_gains
        let full_gains = shared.get_eq_gains();
        for i in 0..10 {
            assert!(
                (full_gains[i] - test_gains[i]).abs() < 1e-5,
                "Band {} mismatch in full array: expected {}, got {}",
                i,
                test_gains[i],
                full_gains[i]
            );
        }

        // 4. Out-of-bounds band index must be safely ignored
        shared.set_eq_gain(10, 99.0);
        shared.set_eq_gain(100, -99.0);
        let unchanged_gains = shared.get_eq_gains();
        assert_eq!(
            unchanged_gains, full_gains,
            "Out-of-bounds band updates must not corrupt existing gains"
        );

        // 5. Test batch restoration loop (used during audio_eq undo)
        let restored_gains: [f32; 10] = [1.0, 2.0, 3.0, 4.0, 5.0, -5.0, -4.0, -3.0, -2.0, -1.0];
        for (idx, &g) in restored_gains.iter().enumerate() {
            shared.set_eq_gain(idx, g);
        }
        let after_restore = shared.get_eq_gains();
        for i in 0..10 {
            assert!(
                (after_restore[i] - restored_gains[i]).abs() < 1e-5,
                "Undo restored band {} must match: expected {}, got {}",
                i,
                restored_gains[i],
                after_restore[i]
            );
        }
    }

    #[test]
    fn eq_source_has_more_samples_preserves_stereo_channel_alignment() {
        // Left = +0.5, Right = -0.5 with flat 0 dB EQ
        let samples = vec![0.5f32, -0.5, 0.5, -0.5];
        let raw = rodio::buffer::SamplesBuffer::new(2, 44100, samples);
        let shared = Arc::new(SharedAudioState::new());
        let mut eq_src = EqSource::new(raw, Arc::clone(&shared), AudioChannel::Personal);

        // Probing must NOT consume channel 0!
        assert!(eq_src.has_more_samples());
        let first_l = eq_src.next().unwrap();
        let first_r = eq_src.next().unwrap();
        assert!(first_l > 0.2, "Left channel must stay positive, got {first_l}");
        assert!(first_r < -0.2, "Right channel must stay negative, got {first_r}");
        assert_eq!(
            shared
                .channel_state(AudioChannel::Personal)
                .position_frames
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            shared
                .channel_state(AudioChannel::Room)
                .position_frames
                .load(Ordering::Relaxed),
            0,
            "Personal frame counter must never advance Room frame counter"
        );
    }

    #[test]
    fn audio_channel_routing_and_event_names_are_isolated() {
        assert_eq!(AudioChannel::from_opt(None), AudioChannel::Personal);
        assert_eq!(AudioChannel::from_opt(Some("personal")), AudioChannel::Personal);
        assert_eq!(AudioChannel::from_opt(Some("room")), AudioChannel::Room);
        assert_eq!(AudioChannel::from_opt(Some(" ROOM ")), AudioChannel::Room);
        assert_eq!(AudioChannel::Personal.position_event(), "audio-position");
        assert_eq!(AudioChannel::Room.position_event(), "room-audio-position");
        assert_eq!(AudioChannel::Personal.ended_event(), "audio-ended");
        assert_eq!(AudioChannel::Room.ended_event(), "room-audio-ended");
    }

    fn write_test_wav_pcm16_stereo(path: &std::path::Path, sample_rate: u32, duration_secs: usize) {
        use std::io::Write;
        let channels: u16 = 2;
        let bits_per_sample: u16 = 16;
        let total_frames = sample_rate as usize * duration_secs;
        let data_bytes = (total_frames * channels as usize * (bits_per_sample as usize / 8)) as u32;
        let riff_size = 36u32 + data_bytes;
        let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
        let block_align = channels * (bits_per_sample / 8);

        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&channels.to_le_bytes()).unwrap();
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&byte_rate.to_le_bytes()).unwrap();
        f.write_all(&block_align.to_le_bytes()).unwrap();
        f.write_all(&bits_per_sample.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        let silence = vec![0u8; data_bytes as usize];
        f.write_all(&silence).unwrap();
    }

    #[test]
    fn test_idle_stream_release_timer_transitions() {
        let t0 = Instant::now();
        let release_after = Duration::from_secs(5);
        let mut idle_since: Option<Instant> = None;

        // 1. Cold start (no stream open): never schedules idle release
        assert!(!should_release_idle_stream(
            false,
            false,
            false,
            &mut idle_since,
            t0,
            release_after
        ));
        assert!(idle_since.is_none());

        // 2. Actively playing: resets idle timer
        idle_since = Some(t0);
        assert!(!should_release_idle_stream(
            true,
            true,
            false,
            &mut idle_since,
            t0 + Duration::from_secs(10),
            release_after
        ));
        assert!(idle_since.is_none());

        // 3. Rehydrating while paused/stream open: resets idle timer so stream stays alive
        idle_since = Some(t0);
        assert!(!should_release_idle_stream(
            true,
            false,
            true,
            &mut idle_since,
            t0 + Duration::from_secs(10),
            release_after
        ));
        assert!(idle_since.is_none());

        // 4. First idle tick (< 5s): starts countdown without dropping stream
        assert!(!should_release_idle_stream(
            true,
            false,
            false,
            &mut idle_since,
            t0 + Duration::from_secs(1),
            release_after
        ));
        assert_eq!(idle_since, Some(t0 + Duration::from_secs(1)));

        // 5. Still < 5s idle: keeps stream warm
        assert!(!should_release_idle_stream(
            true,
            false,
            false,
            &mut idle_since,
            t0 + Duration::from_secs(5),
            release_after
        ));

        // 6. >= 5s continuous idle: returns true to drop CoreAudio stream
        assert!(should_release_idle_stream(
            true,
            false,
            false,
            &mut idle_since,
            t0 + Duration::from_secs(6),
            release_after
        ));

        // 7. Dual-channel guard: Personal idle, Room active => keeps stream open
        let mut personal = ChannelSlot::new(AudioChannel::Personal);
        let room = ChannelSlot::new(AudioChannel::Room);
        personal.suspended = Some(SuspendedTrack {
            path: "/tmp/p.wav".into(),
            resume_secs: 1.0,
            stream_base_offset: 0.0,
            play_gen: 1,
            cmd_seq: 1,
            duration_secs: 10.0,
            sample_rate: 44100,
        });
        assert!(!personal.is_actively_playing());
        assert!(!room.is_actively_playing());
        assert!(personal.is_paused_or_suspended());
    }

    #[test]
    fn test_channel_slot_hibernation_seek_and_rehydration_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("omni_audio_hibernate_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("tone_3s.wav");
        write_test_wav_pcm16_stereo(&wav_path, 44_100, 3);
        let path_str = wav_path.to_string_lossy().to_string();

        let shared = Arc::new(SharedAudioState::new());
        let ch = AudioChannel::Personal;
        let ch_state = shared.channel_state(ch);
        let cmd_seq = ch_state.cmd_seq.fetch_add(1, Ordering::AcqRel) + 1;
        ch_state.desired_paused.store(true, Ordering::Release);

        let prepared = prepare_source_for_channel(
            &shared,
            ch,
            &path_str,
            0.5,
            10.0,
            0.0,
            7,
            cmd_seq,
            true,
            false,
        )
        .expect("prepare wav ok")
        .expect("prepared play some");

        let mut slot = ChannelSlot::new(ch);
        assert!(slot.should_pause_on_install(&prepared, ch_state));
        let (dur, pos, play_gen) = slot
            .install_prepared_while_hibernated(prepared, &shared)
            .expect("hibernated install succeeds");
        assert!((dur - 3.0).abs() < 0.05);
        assert!((pos - 10.5).abs() < 1e-6);
        assert_eq!(play_gen, 7);
        assert_eq!(
            ch_state.position_frames.load(Ordering::Acquire),
            (10.5 * 44_100.0) as u64
        );

        // 2. Seek while hibernated updates resume_secs & position_frames with stream_base_offset = 10.0
        let seek_seq_1 = ch_state.seek_seq.fetch_add(1, Ordering::AcqRel) + 1;
        *ch_state.pending_seek.lock().unwrap() = Some((cmd_seq, seek_seq_1, 12.25));
        slot.seek(cmd_seq, seek_seq_1, 12.25, &shared);
        let susp = slot.suspended.as_ref().unwrap();
        assert!((susp.resume_secs - 12.25).abs() < 1e-6);
        assert_eq!(
            ch_state.position_frames.load(Ordering::Acquire),
            (12.25 * 44_100.0) as u64
        );
        assert!(
            ch_state.pending_seek.lock().unwrap().is_none(),
            "settled seek while idle-hibernated clears pending_seek"
        );

        // 3. begin_rehydrate deduplicates concurrent resume calls and decodes at 12.25s (local 2.25s)
        let (tx, rx) = crossbeam_channel::unbounded();
        assert!(slot.begin_rehydrate(&shared, &tx).unwrap());
        assert!(slot.rehydrating);
        assert!(
            !slot.begin_rehydrate(&shared, &tx).unwrap(),
            "duplicate resume while rehydrating must be ignored"
        );

        // 4. Seek while rehydrating must preserve pending_seek for install_prepared
        let seek_seq_2 = ch_state.seek_seq.fetch_add(1, Ordering::AcqRel) + 1;
        *ch_state.pending_seek.lock().unwrap() = Some((cmd_seq, seek_seq_2, 11.75));
        slot.seek(cmd_seq, seek_seq_2, 11.75, &shared);
        assert_eq!(
            *ch_state.pending_seek.lock().unwrap(),
            Some((cmd_seq, seek_seq_2, 11.75)),
            "seek during in-flight rehydrate must retain pending_seek"
        );

        let rehydrated_cmd = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("rehydrate thread must emit InstallPrepared");
        match rehydrated_cmd {
            EngineCommand::InstallPrepared(out_ch, out_prepared) => {
                assert_eq!(out_ch, ch);
                assert!((out_prepared.actual_start_secs - 2.25).abs() < 1e-6);
                assert!((out_prepared.position_base_offset - 10.0).abs() < 1e-6);
                assert_eq!(out_prepared.cmd_seq, cmd_seq);
                // Simulate rehydrate finishing while still paused: deferred pending_seek (11.75) applies!
                let (_, final_pos, _) = slot
                    .install_prepared_while_hibernated(*out_prepared, &shared)
                    .unwrap();
                assert!((final_pos - 11.75).abs() < 1e-6);
                assert!(!slot.rehydrating);
            }
            _ => panic!("expected EngineCommand::InstallPrepared"),
        }

        // 5. hibernate_for_stream_drop when sink == None must preserve already-hibernated state
        let mut room_slot = ChannelSlot::new(AudioChannel::Room);
        room_slot.suspended = Some(SuspendedTrack {
            path: path_str.clone(),
            resume_secs: 1.5,
            stream_base_offset: 0.0,
            play_gen: 9,
            cmd_seq: 4,
            duration_secs: 3.0,
            sample_rate: 44_100,
        });
        let mut ended_called = false;
        room_slot.hibernate_for_stream_drop(&shared, || ended_called = true);
        assert!(!ended_called);
        assert_eq!(room_slot.suspended.as_ref().unwrap().play_gen, 9);

        // 6. Clearing suspended + rehydrating state directly on channel reset
        slot.rehydrating = true;
        slot.suspended = None;
        slot.rehydrating = false;
        assert!(slot.suspended.is_none());
        assert!(!slot.rehydrating);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_has_output_device_changed_detects_device_and_sample_rate_switches() {
        let speakers_stereo = Some("MacBook Pro Speakers@48000x2".to_string());
        let speakers_mono = Some("MacBook Pro Speakers@48000x1".to_string());
        let edifier_a2dp = Some("EDIFIER W820NB@44100x2".to_string());
        let edifier_hfp = Some("EDIFIER W820NB@16000x1".to_string());

        assert!(!has_output_device_changed(&speakers_stereo, &speakers_stereo));
        assert!(has_output_device_changed(&speakers_stereo, &edifier_a2dp));
        assert!(has_output_device_changed(&edifier_hfp, &edifier_a2dp));
        assert!(has_output_device_changed(&speakers_mono, &speakers_stereo));
        // Transient `None` from CoreAudio query must not tear down active playback.
        assert!(!has_output_device_changed(&speakers_stereo, &None));
        assert!(!has_output_device_changed(&None, &edifier_a2dp));
        assert!(!has_output_device_changed(&None, &None));
    }

    #[test]
    fn test_deferred_rehydrate_merge_and_channel_clear() {
        let t1 = Instant::now() + Duration::from_millis(400);
        let t2 = t1 + Duration::from_millis(300);
        let mut d = DeferredRehydrate {
            due_at: t1,
            personal: true,
            room: false,
        };
        d.merge(t2, false, true);
        assert_eq!(d.due_at, t2);
        assert!(d.personal);
        assert!(d.room);

        assert!(!d.clear_channel(AudioChannel::Personal));
        assert!(!d.personal);
        assert!(d.room);

        assert!(d.clear_channel(AudioChannel::Room));
        assert!(!d.room);
    }

    #[test]
    fn test_suspend_for_device_switch_preserves_existing_suspended_and_rehydrating() {
        let shared = Arc::new(SharedAudioState::new());
        let mut slot = ChannelSlot::new(AudioChannel::Room);
        slot.rehydrating = true;
        slot.suspended = Some(SuspendedTrack {
            path: "/tmp/room_track.mp3".to_string(),
            resume_secs: 44.25,
            stream_base_offset: 0.0,
            play_gen: 12,
            cmd_seq: 5,
            duration_secs: 229.0,
            sample_rate: 44_100,
        });

        let mut ended_called = false;
        let should_rehydrate = slot.suspend_for_device_switch(&shared, || ended_called = true);
        assert!(!should_rehydrate);
        assert!(!ended_called);
        // With no sink open yet, an in-flight rehydrate must stay intact.
        assert!(slot.rehydrating);
        let susp = slot
            .suspended
            .as_ref()
            .expect("existing suspended track must remain preserved");
        assert_eq!(susp.path, "/tmp/room_track.mp3");
        assert!((susp.resume_secs - 44.25).abs() < 1e-6);
        assert_eq!(susp.play_gen, 12);
        assert_eq!(susp.cmd_seq, 5);
    }

    #[test]
    fn test_channel_shared_state_playing_path_tracking_and_empty_drop_cleanup() {
        let shared = Arc::new(SharedAudioState::new());
        let ch_state = shared.channel_state(AudioChannel::Room);
        assert!(
            !ch_state.has_loaded_track(),
            "Room channel must start with no loaded track"
        );

        let cmd_seq = ch_state.cmd_seq.fetch_add(1, Ordering::AcqRel) + 1;
        *ch_state.playing_path.lock().unwrap() = Some("/tmp/room_track.mp3".to_string());
        assert!(ch_state.has_loaded_track());

        ch_state.clear_playing_path();
        assert!(!ch_state.has_loaded_track());

        // Simulate empty-sink hibernation clearing playing_path when active_cmd_seq matches.
        let mut slot = ChannelSlot::new(AudioChannel::Room);
        slot.active_cmd_seq = cmd_seq;
        slot.current_playing_path = Some("/tmp/room_track.mp3".to_string());
        *ch_state.playing_path.lock().unwrap() = Some("/tmp/room_track.mp3".to_string());
        let (sink, _queue_rx) = Sink::new_idle();
        slot.sink = Some(sink);
        slot.hibernate_for_stream_drop(&shared, || {});
        assert!(!ch_state.has_loaded_track());
        assert!(slot.current_playing_path.is_none());
    }
}
