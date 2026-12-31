//! Play a remote track while it is still arriving.
//!
//! The old path was download-then-play: yt-dlp fetched the whole song, ffmpeg
//! re-encoded it, and only then did the first sample reach the speakers —
//! measured at 19 seconds for a five-minute track on a fast connection, and
//! proportionally worse on a weak one.
//!
//! What makes progressive playback different from simply handing the decoder a
//! half-written file is that a normal `File` reports EOF the moment it catches
//! up with the writer, and the decoder treats that as the end of the song.
//! [`StreamReader`] blocks instead: a read past the written mark waits until
//! more bytes land or the writer says it is finished. That single property is
//! what lets Symphonia decode a file that is still growing.
//!
//! To avoid the crash that originally killed progressive playback,
//! [`StreamBuffer::can_decode`] probes the partial file with the same decoder
//! before the engine is asked to play it. We only hand the path over once the
//! probe succeeds.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a read waits for new bytes before giving up and reporting EOF.
///
/// Long enough to ride out a stall on a weak link, short enough that a dead
/// download does not wedge the audio thread forever.
const READ_STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Shared state between the downloading task and the decoding thread.
pub struct StreamBuffer {
    path: PathBuf,
    /// Canonical cache path promoted once transcoding finishes cleanly from offset 0.
    final_path: Option<PathBuf>,
    promoted: AtomicBool,
    /// Bytes durably written to `path` so far.
    written: AtomicU64,
    /// Content length when the server told us; `0` when unknown.
    total: AtomicU64,
    done: AtomicBool,
    failed: AtomicBool,
    /// Woken every time `written`, `done` or `failed` changes.
    signal: (Mutex<()>, Condvar),
}

impl StreamBuffer {
    #[cfg(test)]
    pub fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            final_path: None,
            promoted: AtomicBool::new(false),
            written: AtomicU64::new(0),
            total: AtomicU64::new(0),
            done: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            signal: (Mutex::new(()), Condvar::new()),
        })
    }

    pub fn new_staged(staging_path: PathBuf, final_path: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            path: staging_path,
            final_path,
            promoted: AtomicBool::new(false),
            written: AtomicU64::new(0),
            total: AtomicU64::new(0),
            done: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            signal: (Mutex::new(()), Condvar::new()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn final_path(&self) -> Option<&Path> {
        self.final_path.as_deref()
    }

    pub fn open_read(&self) -> std::io::Result<std::fs::File> {
        if self.promoted.load(Ordering::Acquire) {
            if let Some(ref fp) = self.final_path {
                if let Ok(f) = std::fs::File::open(fp) {
                    return Ok(f);
                }
            }
        }
        std::fs::File::open(&self.path)
    }

    pub fn mark_promoted(&self) {
        self.promoted.store(true, Ordering::Release);
        if let Some(ref fp) = self.final_path {
            record_promoted_path(&self.path, fp);
        }
    }

    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Acquire)
    }

    pub fn total(&self) -> Option<u64> {
        match self.total.load(Ordering::Acquire) {
            0 => None,
            n => Some(n),
        }
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    /// Probe the partially written file with the same decoder the engine uses.
    ///
    /// This is what stops the "Failed to decode format" panic: we only start
    /// playback once rodio/Symphonia can successfully initialise on the bytes
    /// that have arrived so far. The probe is wrapped in `catch_unwind` because
    /// the panic happens inside Symphonia's MP3 parser, not in our code.
    pub fn can_decode(&self) -> bool {
        let file = match self.open_read() {
            Ok(f) => f,
            Err(_) => return false,
        };
        let reader = std::io::BufReader::new(file);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rodio::Decoder::new(reader).is_ok()
        }))
        .unwrap_or(false)
    }

    fn wake(&self) {
        let (lock, cv) = &self.signal;
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        cv.notify_all();
    }

    pub fn advance(&self, bytes: u64) {
        self.written.fetch_add(bytes, Ordering::AcqRel);
        self.wake();
    }

    pub fn finish(&self) {
        self.done.store(true, Ordering::Release);
        self.wake();
    }

    pub fn fail(&self) {
        self.failed.store(true, Ordering::Release);
        self.done.store(true, Ordering::Release);
        self.wake();
    }

    /// Block until at least `target` bytes exist, the writer finishes, or the
    /// wait times out. Returns how many bytes are available.
    pub fn wait_for(&self, target: u64, timeout: Duration) -> u64 {
        let deadline = Instant::now() + timeout;
        let (lock, cv) = &self.signal;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let have = self.written();
            if have >= target || self.is_done() {
                return have;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return self.written();
            }
            let (g, _timeout) = cv
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
    }
}

/// Anything the audio engine can decode from.
///
/// `Send + Sync` are supertraits so `dyn MediaSource` satisfies rodio's
/// `Decoder::new` bound without repeating them at every use site.
pub trait MediaSource: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> MediaSource for T {}

/// Live streams the engine may be asked to play, keyed by the temp file they
/// are filling.
///
/// The engine still receives a path, exactly as it does for a local track — it
/// just opens a blocking reader instead of a plain file when that path names a
/// download still in flight. Keeping the lookup here means the engine's
/// crossfade and seek logic did not have to learn about streaming at all.
fn registry() -> &'static Mutex<std::collections::HashMap<PathBuf, Arc<StreamBuffer>>> {
    static REGISTRY: std::sync::OnceLock<
        Mutex<std::collections::HashMap<PathBuf, Arc<StreamBuffer>>>,
    > = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn promoted_registry() -> &'static Mutex<std::collections::HashMap<PathBuf, PathBuf>> {
    static PROMOTED: std::sync::OnceLock<
        Mutex<std::collections::HashMap<PathBuf, PathBuf>>,
    > = std::sync::OnceLock::new();
    PROMOTED.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

const MAX_PROMOTED_REGISTRY_ENTRIES: usize = 64;

fn record_promoted_path(staging: &Path, final_path: &Path) {
    if let Ok(mut map) = promoted_registry().lock() {
        if map.len() >= MAX_PROMOTED_REGISTRY_ENTRIES && !map.contains_key(staging) {
            if let Some(evict_key) = map.keys().next().cloned() {
                map.remove(&evict_key);
            }
        }
        map.insert(staging.to_path_buf(), final_path.to_path_buf());
    }
}

fn promoted_final_path_for_staging(path: &Path) -> Option<PathBuf> {
    if let Ok(map) = promoted_registry().lock() {
        if let Some(final_path) = map.get(path) {
            return Some(final_path.clone());
        }
    }
    let name = path.file_name()?.to_str()?;
    let rest = name
        .strip_prefix("omni_stream_stage_personal_")
        .or_else(|| name.strip_prefix("omni_stream_stage_room_"))?
        .strip_suffix(".mp3.part")?;
    if rest.is_empty() {
        return None;
    }
    Some(path.with_file_name(format!("omni_stream_{rest}.mp3")))
}

pub fn register(buffer: Arc<StreamBuffer>) {
    if let Ok(mut promoted) = promoted_registry().lock() {
        promoted.remove(buffer.path());
    }
    if let Ok(mut map) = registry().lock() {
        // One live download per path; a re-play of the same track replaces it.
        map.insert(buffer.path().to_path_buf(), buffer);
    }
}

/// The live buffer for `path`, if the download is still running.
///
/// A finished download is forgotten: the file on disk is complete, so a plain
/// `File` is the better source from then on (it can seek freely).
pub fn lookup(path: &Path) -> Option<Arc<StreamBuffer>> {
    let mut map = registry().lock().ok()?;
    let buffer = map.get(path)?.clone();
    if buffer.is_done() && !buffer.has_failed() {
        map.remove(path);
        return None;
    }
    Some(buffer)
}

pub fn forget(path: &Path) {
    if let Ok(mut map) = registry().lock() {
        map.remove(path);
    }
}

pub fn forget_all() {
    if let Ok(mut map) = registry().lock() {
        map.clear();
    }
    if let Ok(mut promoted) = promoted_registry().lock() {
        promoted.clear();
    }
}

/// Check whether a completed temp stream file on disk is non-trivial and can
/// be initialized cleanly by `rodio::Decoder`. Used to avoid re-running
/// `yt-dlp` + `ffmpeg` when switching or re-playing an already cached stream.
pub fn is_decodable_file(path: &Path) -> bool {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len < 16 * 1024 {
        return false;
    }
    let reader = std::io::BufReader::new(file);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rodio::Decoder::new(reader).is_ok()
    }))
    .unwrap_or(false)
}

/// A `Read + Seek` view over a file that is still being written.
pub struct StreamReader {
    buffer: Arc<StreamBuffer>,
    file: std::fs::File,
    pos: u64,
}

impl StreamReader {
    pub fn open(buffer: Arc<StreamBuffer>) -> std::io::Result<Self> {
        let file = buffer.open_read()?;
        Ok(Self {
            buffer,
            file,
            pos: 0,
        })
    }
}

/// Open a path for engine decoding, bridging in-flight `StreamBuffer`s and
/// completed promoted cache files without racing on final rename.
pub fn open_media_source(path: &Path) -> Result<Box<dyn MediaSource>, String> {
    let maybe_buf = {
        let mut map = registry().lock().map_err(|e| e.to_string())?;
        if let Some(buf) = map.get(path).cloned() {
            if buf.has_failed() && buf.written() == 0 {
                map.remove(path);
                return Err("Stream download failed".to_string());
            }
            if buf.is_done() && !buf.has_failed() {
                map.remove(path);
                Some((buf, true))
            } else {
                Some((buf, false))
            }
        } else {
            None
        }
    };

    if let Some((buf, done)) = maybe_buf {
        if done {
            return buf
                .open_read()
                .map(|f| Box::new(f) as Box<dyn MediaSource>)
                .map_err(|e| format!("Cannot open promoted stream: {e}"));
        }
        return StreamReader::open(buf)
            .map(|r| Box::new(r) as Box<dyn MediaSource>)
            .map_err(|e| format!("Cannot read stream: {e}"));
    }

    match std::fs::File::open(path) {
        Ok(f) => Ok(Box::new(f) as Box<dyn MediaSource>),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(promoted) = promoted_final_path_for_staging(path) {
                if let Ok(f) = std::fs::File::open(&promoted) {
                    return Ok(Box::new(f) as Box<dyn MediaSource>);
                }
            }
            Err(format!("Cannot open file: {e}"))
        }
        Err(e) => Err(format!("Cannot open file: {e}")),
    }
}

impl Read for StreamReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        // Wait for at least one byte beyond the cursor. Returning 0 while the
        // writer is still active would falsely signal EOF and skip the song.
        let available = self.buffer.wait_for(self.pos + 1, READ_STALL_TIMEOUT);
        if available <= self.pos {
            if self.buffer.is_done() {
                return Ok(0);
            }
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Stream stalled waiting for new bytes",
            ));
        }
        let want = out.len().min((available - self.pos) as usize);
        self.file.seek(SeekFrom::Start(self.pos))?;
        let read = self.file.read(&mut out[..want])?;
        self.pos += read as u64;
        Ok(read)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let target = match from {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(delta) => (self.pos as i64 + delta).max(0) as u64,
            SeekFrom::End(delta) => {
                // While a live transcode of unknown final length is active, refuse
                // SeekFrom::End so decoders don't mistake the small prefetch window
                // for the total track length or cut playback off after a few seconds.
                let total = if let Some(t) = self.buffer.total() {
                    t
                } else if self.buffer.is_done() {
                    self.buffer.written()
                } else {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "End-seek unavailable for active unknown-length stream",
                    ));
                };
                (total as i64 + delta).max(0) as u64
            }
        };
        // Seeking beyond what has arrived is legal — the next read blocks.
        self.pos = target;
        Ok(self.pos)
    }
}

pub fn transcode_into_with_offset(
    url: String,
    buffer: Arc<StreamBuffer>,
    ffmpeg: String,
    ffmpeg_holder: Arc<std::sync::Mutex<Option<std::process::Child>>>,
    start_offset: f64,
) {
    use std::io::Write;

    let mut cmd = std::process::Command::new(ffmpeg);
    cmd.arg("-y")
        .arg("-loglevel")
        .arg("error")
        .arg("-reconnect")
        .arg("1")
        .arg("-reconnect_streamed")
        .arg("1")
        .arg("-reconnect_delay_max")
        .arg("5");
    if start_offset > 3.0 && start_offset.is_finite() {
        cmd.arg("-ss").arg(format!("{:.3}", start_offset));
    }
    let mut child = match cmd
        .arg("-i")
        .arg(&url)
        .arg("-vn")
        .arg("-acodec")
        .arg("libmp3lame")
        .arg("-b:a")
        .arg("192k")
        .arg("-f")
        .arg("mp3")
        .arg("pipe:1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => {
            let _ = std::fs::remove_file(buffer.path());
            buffer.fail();
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(buffer.path());
        buffer.fail();
        return;
    };

    // Kill/reap any previous child in slot (dropping lock before wait!) and register current child.
    let prev = {
        let mut guard = ffmpeg_holder.lock().unwrap_or_else(|e| e.into_inner());
        let old = guard.take();
        *guard = Some(child);
        old
    };
    if let Some(mut old) = prev {
        let _ = old.kill();
        let _ = old.wait();
    }

    let mut out_file = match std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(buffer.path())
    {
        Ok(f) => f,
        Err(_) => {
            if let Ok(mut guard) = ffmpeg_holder.lock() {
                if let Some(mut c) = guard.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            buffer.fail();
            return;
        }
    };

    let mut chunk = [0u8; 8192];
    let mut write_ok = true;
    loop {
        match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if out_file.write_all(&chunk[..n]).is_err() || out_file.flush().is_err() {
                    write_ok = false;
                    break;
                }
                buffer.advance(n as u64);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                write_ok = false;
                break;
            }
        }
    }
    let _ = out_file.flush();
    drop(out_file);

    let child_opt = ffmpeg_holder
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let status_ok = match child_opt {
        Some(mut c) => match c.wait() {
            Ok(status) => status.success(),
            Err(_) => false,
        },
        // Child was taken and killed by abort_ffmpeg_for() on skip/stop.
        None => false,
    };

    if write_ok && status_ok && buffer.written() > 0 {
        if start_offset <= 3.0 {
            if let Some(dest) = buffer.final_path() {
                if std::fs::rename(buffer.path(), dest).is_ok() {
                    buffer.mark_promoted();
                } else if std::fs::copy(buffer.path(), dest).is_ok() {
                    buffer.mark_promoted();
                    let _ = std::fs::remove_file(buffer.path());
                }
            }
        }
        buffer.finish();
    } else {
        let _ = std::fs::remove_file(buffer.path());
        buffer.fail();
    }
}

/// How many bytes to collect before starting playback.
///
/// Scaled by the measured throughput so a weak link builds a deeper cushion
/// instead of starting early and stuttering.
pub fn prefetch_target(bytes_per_sec: f64) -> u64 {
    const MIN: u64 = 32 * 1024; // ~1.3 s of 192 kbps audio for fast startup
    const MAX: u64 = 1024 * 1024;
    if bytes_per_sec <= 0.0 {
        return MIN;
    }
    let cushion = (bytes_per_sec * 2.0) as u64;
    cushion.clamp(MIN, MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn can_decode_rejects_an_empty_file_without_panicking() {
        let dir = std::env::temp_dir().join(format!("omni_decode_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("empty.mp3");
        std::fs::write(&path, b"").unwrap();
        let buffer = StreamBuffer::new(path.clone());
        assert!(
            !buffer.can_decode(),
            "an empty file must not report itself as decodable"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reader_waits_for_the_writer_instead_of_reporting_eof() {
        let dir = std::env::temp_dir().join(format!("omni_sb_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("growing.bin");
        std::fs::write(&path, b"").unwrap();
        let buffer = StreamBuffer::new(path.clone());

        let writer = Arc::clone(&buffer);
        let handle = std::thread::spawn(move || {
            let mut f = std::fs::File::create(writer.path()).unwrap();
            for _ in 0..4 {
                std::thread::sleep(Duration::from_millis(20));
                f.write_all(b"abcd").unwrap();
                f.flush().unwrap();
                writer.advance(4);
            }
            writer.finish();
        });

        let mut reader = StreamReader::open(Arc::clone(&buffer)).unwrap();
        let mut all = Vec::new();
        reader.read_to_end(&mut all).unwrap();
        handle.join().unwrap();

        assert_eq!(
            all, b"abcdabcdabcdabcd",
            "reader must not stop at the first gap"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefetch_grows_on_a_slow_link_but_stays_bounded() {
        assert_eq!(prefetch_target(0.0), 32 * 1024);
        assert_eq!(prefetch_target(10.0), 32 * 1024);
        assert_eq!(prefetch_target(200_000.0), 400_000);
        assert_eq!(prefetch_target(50_000_000.0), 1024 * 1024);
    }

    #[test]
    fn can_decode_handles_malformed_and_truncated_bytes_without_panicking() {
        let dir = std::env::temp_dir().join(format!("omni_malformed_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Truncated ID3v2 tag
        let id3_path = dir.join("truncated_id3.mp3");
        std::fs::write(&id3_path, b"ID3\x03\x00\x00\x00\x00\x00\x7fpartial_header").unwrap();
        let buf = StreamBuffer::new(id3_path);
        assert!(!buf.can_decode(), "truncated ID3 header must not be decodable");

        // 2. Truncated MP3 sync frame
        let sync_path = dir.join("truncated_sync.mp3");
        std::fs::write(&sync_path, b"\xFF\xFB\x90\x64\x00\x01\x02\x03").unwrap();
        let buf = StreamBuffer::new(sync_path);
        assert!(!buf.can_decode(), "truncated MP3 sync frame must not be decodable");

        // 3. Truncated MP4 container (ftyp + partial moov)
        let mp4_path = dir.join("truncated_mp4.m4a");
        std::fs::write(&mp4_path, b"\x00\x00\x00\x20ftypM4A \x00\x00\x02\x00isomiso2\x00\x00\x08\x00moov").unwrap();
        let buf = StreamBuffer::new(mp4_path);
        assert!(!buf.can_decode(), "truncated MP4 container must not be decodable");

        // 4. Truncated RIFF / WAV
        let riff_path = dir.join("truncated_riff.wav");
        std::fs::write(&riff_path, b"RIFF\x24\x00\x00\x00WAVEfmt ").unwrap();
        let buf = StreamBuffer::new(riff_path);
        assert!(!buf.can_decode(), "truncated RIFF header must not be decodable");

        // 5. Random garbage bytes
        let garbage_path = dir.join("garbage.mp3");
        let garbage = vec![0xAB; 1024];
        std::fs::write(&garbage_path, &garbage).unwrap();
        let buf = StreamBuffer::new(garbage_path);
        assert!(!buf.can_decode(), "arbitrary garbage bytes must not be decodable");

        // 6. Non-existent file
        let nonexistent_path = dir.join("does_not_exist.mp3");
        let buf = StreamBuffer::new(nonexistent_path);
        assert!(!buf.can_decode(), "nonexistent file must safely return false");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reader_handles_writer_failure_cleanly_without_hanging() {
        let dir = std::env::temp_dir().join(format!("omni_fail_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("failing.bin");
        std::fs::write(&path, b"").unwrap();
        let buffer = StreamBuffer::new(path.clone());

        let writer = Arc::clone(&buffer);
        let handle = std::thread::spawn(move || {
            let mut f = std::fs::File::create(writer.path()).unwrap();
            f.write_all(b"partial audio data").unwrap();
            f.flush().unwrap();
            writer.advance(18);
            std::thread::sleep(Duration::from_millis(20));
            // Simulate failure (e.g., ffmpeg killed, network error)
            writer.fail();
        });

        let mut reader = StreamReader::open(Arc::clone(&buffer)).unwrap();
        let mut all = Vec::new();
        let start = Instant::now();
        reader.read_to_end(&mut all).unwrap();
        let elapsed = start.elapsed();
        handle.join().unwrap();

        assert_eq!(all, b"partial audio data");
        assert!(buffer.has_failed(), "buffer must report failure");
        assert!(buffer.is_done(), "failed buffer must be marked done");
        assert!(
            elapsed < Duration::from_secs(2),
            "reader must return EOF immediately on writer failure rather than stalling (took {:?})",
            elapsed
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reader_handles_immediate_writer_failure_with_no_data() {
        let dir = std::env::temp_dir().join(format!("omni_imm_fail_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("immediate_fail.bin");
        std::fs::write(&path, b"").unwrap();
        let buffer = StreamBuffer::new(path.clone());

        buffer.fail();

        let mut reader = StreamReader::open(Arc::clone(&buffer)).unwrap();
        let mut buf = [0u8; 64];
        let start = Instant::now();
        let bytes_read = reader.read(&mut buf).unwrap();
        let elapsed = start.elapsed();

        assert_eq!(bytes_read, 0, "immediate failure must report EOF");
        assert!(buffer.has_failed());
        assert!(
            elapsed < Duration::from_secs(1),
            "immediate failure must not stall (took {:?})",
            elapsed
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reader_seek_and_total_calculations() {
        let dir = std::env::temp_dir().join(format!("omni_seek_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("seek.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        let buffer = StreamBuffer::new(path.clone());
        buffer.advance(10);

        let mut reader = StreamReader::open(Arc::clone(&buffer)).unwrap();

        // Seek from start
        assert_eq!(reader.seek(SeekFrom::Start(5)).unwrap(), 5);
        let mut buf = [0u8; 3];
        reader.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"567");

        // Seek from current
        assert_eq!(reader.seek(SeekFrom::Current(-2)).unwrap(), 6);
        reader.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"678");

        // Seek from end while active unknown-length stream rejects SeekFrom::End
        let end_err = reader.seek(SeekFrom::End(-2)).unwrap_err();
        assert_eq!(end_err.kind(), std::io::ErrorKind::InvalidInput);

        // Seek from end once writer finishes (uses buffer.written())
        buffer.finish();
        assert_eq!(reader.seek(SeekFrom::End(-2)).unwrap(), 8);
        let mut end_buf = [0u8; 2];
        reader.read_exact(&mut end_buf).unwrap();
        assert_eq!(&end_buf, b"89");

        // Seek from end with total set
        buffer.total.store(100, Ordering::Release);
        assert_eq!(reader.seek(SeekFrom::End(-10)).unwrap(), 90);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn registry_lifecycle_and_failed_buffer_retention() {
        static UNIQUE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = UNIQUE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "omni_reg_test_{}_{}.mp3",
            std::process::id(),
            seq
        ));
        let buffer = StreamBuffer::new(path.clone());

        register(Arc::clone(&buffer));
        assert!(lookup(&path).is_some(), "registered buffer must be found");

        // If buffer finishes successfully, lookup forgets it and returns None
        buffer.finish();
        assert!(
            lookup(&path).is_none(),
            "completed non-failed buffer must be pruned on lookup"
        );

        // If buffer was registered and marked failed, lookup preserves it
        let failed_buffer = StreamBuffer::new(path.clone());
        register(Arc::clone(&failed_buffer));
        failed_buffer.fail();
        let found = lookup(&path);
        assert!(found.is_some(), "failed buffer must remain accessible via lookup");
        assert!(found.unwrap().has_failed());

        forget(&path);
        assert!(lookup(&path).is_none(), "forgotten buffer must not be found");
    }

    #[test]
    fn test_staged_buffer_promotes_final_path_once_marked() {
        let dir = std::env::temp_dir().join(format!("omni_stage_promote_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let staging = dir.join("stage.mp3.part");
        let final_path = dir.join("final.mp3");
        std::fs::write(&staging, b"PARTIAL_BYTES").unwrap();
        std::fs::write(&final_path, b"PROMOTED_BYTES").unwrap();

        let buf = StreamBuffer::new_staged(staging.clone(), Some(final_path.clone()));
        let mut s1 = String::new();
        buf.open_read().unwrap().read_to_string(&mut s1).unwrap();
        assert_eq!(s1, "PARTIAL_BYTES");

        buf.mark_promoted();
        let _ = std::fs::remove_file(&staging);
        let mut s2 = String::new();
        buf.open_read().unwrap().read_to_string(&mut s2).unwrap();
        assert_eq!(s2, "PROMOTED_BYTES");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_stream_reader_rejects_end_seek_while_unknown_length_active() {
        let dir = std::env::temp_dir().join(format!("omni_end_seek_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let staging = dir.join("live.mp3.part");
        std::fs::write(&staging, b"abcdef").unwrap();
        let buf = StreamBuffer::new(staging);
        buf.advance(6);

        let mut reader = StreamReader::open(Arc::clone(&buf)).unwrap();
        let err = reader.seek(SeekFrom::End(-2)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

        buf.finish();
        assert_eq!(reader.seek(SeekFrom::End(-2)).unwrap(), 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_open_media_source_resolves_promoted_staging_across_multiple_reopens() {
        let dir =
            std::env::temp_dir().join(format!("omni_reopen_promoted_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let staging = dir.join("custom_stage.mp3.part");
        let final_path = dir.join("final.mp3");
        std::fs::write(&staging, b"PARTIAL").unwrap();
        std::fs::write(&final_path, b"PROMOTED_AUDIO_BYTES").unwrap();

        let buf = StreamBuffer::new_staged(staging.clone(), Some(final_path.clone()));
        register(Arc::clone(&buf));
        buf.mark_promoted();
        let _ = std::fs::remove_file(&staging);
        buf.finish();

        // Simulate lookup pruning the completed buffer while paused/hibernated.
        assert!(lookup(&staging).is_none());

        for _ in 0..3 {
            let mut src = open_media_source(&staging).expect("must resolve promoted target");
            let mut content = String::new();
            src.read_to_string(&mut content).unwrap();
            assert_eq!(content, "PROMOTED_AUDIO_BYTES");
        }

        // Also verify filename convention fallback when process restarts or map was pruned.
        let personal_stage = dir.join("omni_stream_stage_personal_dQw4w9WgXcQ.mp3.part");
        let canonical_final = dir.join("omni_stream_dQw4w9WgXcQ.mp3");
        std::fs::write(&canonical_final, b"CANONICAL_CACHE").unwrap();
        let mut src = open_media_source(&personal_stage).expect("must resolve canonical filename");
        let mut content = String::new();
        src.read_to_string(&mut content).unwrap();
        assert_eq!(content, "CANONICAL_CACHE");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
