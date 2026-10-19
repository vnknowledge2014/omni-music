//! YouTube audio streaming support.
//!
//! Downloads best-audio streams into temporary files so the existing rodio
//! engine can play them like normal local tracks. This avoids re-engineering
//! the audio engine for non-seekable HTTP streams.

use std::path::PathBuf;

use rodio::{Decoder, Source};
use tokio::sync::Mutex;

use lofty::file::AudioFile;

use crate::db::{self, SourceType, Track};
use crate::downloader::find_command;

/// Metadata describing a streamable YouTube video.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct StreamTrack {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub thumbnail_url: String,
}

/// Global state holding the active yt-dlp download process. Stored in Tauri
/// managed state so commands can abort an in-flight download when the user
/// switches tracks or closes the app.
pub struct StreamerState {
    pub active_child: Mutex<Option<tokio::process::Child>>,
    pub cancel_tx: tokio::sync::broadcast::Sender<()>,
}

impl StreamerState {
    pub fn new() -> Self {
        let (cancel_tx, _) = tokio::sync::broadcast::channel(1);
        Self {
            active_child: Mutex::new(None),
            cancel_tx,
        }
    }

    /// Kill any running yt-dlp download and clear the slot.
    pub async fn abort_active_download(&self) {
        let mut guard = self.active_child.lock().await;
        if let Some(mut child) = guard.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
        }
        let _ = self.cancel_tx.send(());
    }

    async fn set_active(&self, child: tokio::process::Child) {
        let mut guard = self.active_child.lock().await;
        *guard = Some(child);
    }

    async fn clear_active(&self) {
        let mut guard = self.active_child.lock().await;
        guard.take();
    }
}

impl Default for StreamerState {
    fn default() -> Self {
        Self::new()
    }
}

/// A YouTube video id is 11 URL-safe base64 chars. Anything else (notably
/// `../`) must never reach a filesystem path or a URL we build.
pub fn is_valid_video_id(video_id: &str) -> bool {
    !video_id.is_empty()
        && video_id.len() <= 32
        && video_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Return the canonical temp path for a given YouTube video ID.
///
/// Returns `None` for ids that are not plain `[A-Za-z0-9_-]`: interpolating an
/// unvalidated id would let `yt:../../../../etc/hosts` write to — and later
/// delete — arbitrary paths.
pub fn temp_stream_path(video_id: &str) -> Option<PathBuf> {
    if !is_valid_video_id(video_id) {
        log::warn!("Rejected unsafe stream video id: {:?}", video_id);
        return None;
    }
    Some(std::env::temp_dir().join(format!("omni_stream_{}.mp3", video_id)))
}

/// Remove all `omni_stream_*` temp files from the OS temp directory.
pub fn cleanup_temp_streams() {
    let tmp = std::env::temp_dir();
    if let Ok(entries) = std::fs::read_dir(&tmp) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("omni_stream_") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Resolved media URLs, so the next play of the same track skips extraction.
///
/// Measured on a fast line: of 11.6 s to first sound, ~5.4 s was yt-dlp
/// starting Python and deciphering YouTube's player — not the network. These
/// URLs stay valid for hours, so paying that once per track instead of once
/// per play removes most of the remaining latency.
fn url_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, (String, std::time::SystemTime)>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (String, std::time::SystemTime)>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Rolling estimate of download throughput, in bytes per second.
static THROUGHPUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Fold a fresh measurement into the estimate (EWMA, weight 0.5).
pub fn note_throughput(bytes_per_sec: f64) {
    if bytes_per_sec <= 0.0 {
        return;
    }
    let prev = THROUGHPUT.load(std::sync::atomic::Ordering::Relaxed) as f64;
    let next = if prev <= 0.0 {
        bytes_per_sec
    } else {
        prev * 0.5 + bytes_per_sec * 0.5
    };
    THROUGHPUT.store(next as u64, std::sync::atomic::Ordering::Relaxed);
}

pub fn measured_throughput() -> f64 {
    THROUGHPUT.load(std::sync::atomic::Ordering::Relaxed) as f64
}

/// A URL is only worth reusing while YouTube still honours it.
fn url_expiry(url: &str) -> std::time::SystemTime {
    let parsed = url
        .split(['?', '&'])
        .find_map(|kv| kv.strip_prefix("expire="))
        .and_then(|v| v.parse::<u64>().ok());
    match parsed {
        // Stop a minute early rather than hand out a URL that dies mid-song.
        Some(unix) => {
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(unix.saturating_sub(60))
        }
        None => std::time::SystemTime::now() + std::time::Duration::from_secs(1800),
    }
}

/// Where the resolved URLs survive a restart.
///
/// They stay valid for hours, so throwing them away when the app closes means
/// paying the ~2.8 s extraction again for a song played this morning.
static CACHE_FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Point the cache at the app data directory and read whatever is still valid.
pub fn init_url_cache(dir: &std::path::Path) {
    let path = dir.join("stream_urls.json");
    let _ = CACHE_FILE.set(path.clone());
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let Ok(mut cache) = url_cache().lock() else {
        return;
    };
    for (video_id, entry) in parsed.as_object().into_iter().flatten() {
        let (Some(url), Some(expires)) = (
            entry.get("url").and_then(|v| v.as_str()),
            entry.get("expires_at").and_then(|v| v.as_u64()),
        ) else {
            continue;
        };
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(expires);
        if at > now {
            cache.insert(video_id.clone(), (url.to_string(), at));
        }
    }
}

/// Write the still-valid entries back out. Cheap: a handful of short strings.
fn save_url_cache() {
    let Some(path) = CACHE_FILE.get() else { return };
    let Ok(cache) = url_cache().lock() else {
        return;
    };
    let now = std::time::SystemTime::now();
    let mut out = serde_json::Map::new();
    for (video_id, (url, expires)) in cache.iter() {
        if *expires <= now {
            continue;
        }
        let secs = expires
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        out.insert(
            video_id.clone(),
            serde_json::json!({ "url": url, "expires_at": secs }),
        );
    }
    if let Ok(text) = serde_json::to_string(&serde_json::Value::Object(out)) {
        let _ = std::fs::write(path, text);
    }
}

/// A still-valid URL for `video_id`, if one was resolved recently.
pub fn cached_stream_url(video_id: &str) -> Option<String> {
    let mut cache = url_cache().lock().ok()?;
    let (url, expires) = cache.get(video_id)?.clone();
    if expires <= std::time::SystemTime::now() {
        cache.remove(video_id);
        return None;
    }
    Some(url)
}

/// Evict a cached URL for `video_id` when an upstream request fails or is rejected
/// (e.g. YouTube bound the URL to a previous client IPv4/IPv6 address that has since rotated).
pub fn invalidate_stream_url(video_id: &str) {
    let removed = url_cache()
        .lock()
        .ok()
        .and_then(|mut cache| cache.remove(video_id))
        .is_some();
    if removed {
        save_url_cache();
    }
}

/// Ask yt-dlp where the audio actually lives, and remember the answer.
///
/// On a slow link it asks for a smaller rendition — the same idea as adaptive
/// bitrate streaming, decided once per track from the measured throughput.
pub async fn resolve_stream_url(video_id: &str) -> Result<String, String> {
    if !is_valid_video_id(video_id) {
        return Err(format!("Invalid YouTube video id: {:?}", video_id));
    }
    if let Some(url) = cached_stream_url(video_id) {
        return Ok(url);
    }
    let ytdlp_bin = find_command("yt-dlp")
        .ok_or_else(|| "yt-dlp is not installed. Please run: uv tool install yt-dlp (or pipx install yt-dlp)".to_string())?;

    // ~40 KB/s is a little over 300 kbps; below that a full-quality file
    // cannot arrive much faster than it plays.
    // Prefer direct HTTP byte-range streams (`protocol^=http`) over HLS (`m3u8`)
    // manifests because browser `<audio>` elements cannot play `.m3u8` natively.
    let throughput = measured_throughput();
    let format_selector = if throughput > 0.0 && throughput < 40_000.0 {
        "bestaudio[ext=m4a][protocol^=http][abr<=96]/bestaudio[ext=m4a][protocol^=http]/bestaudio[protocol^=http]/bestaudio[ext=m4a]/bestaudio"
    } else {
        "bestaudio[ext=m4a][protocol^=http]/bestaudio[protocol^=http]/bestaudio[ext=m4a]/bestaudio"
    };

    let output = tokio::process::Command::new(&ytdlp_bin)
        .arg("-f")
        .arg(format_selector)
        .arg("--get-url")
        .arg("--no-playlist")
        .arg("--no-warnings")
        .arg(format!("https://www.youtube.com/watch?v={}", video_id))
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("Failed to run yt-dlp: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "yt-dlp could not resolve the stream: {}",
            stderr.lines().last().unwrap_or("unknown error").trim()
        ));
    }
    let url = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|l| l.starts_with("http"))
        .map(|l| l.to_string())
        .ok_or_else(|| "yt-dlp returned no URL".to_string())?;

    if let Ok(mut cache) = url_cache().lock() {
        cache.insert(video_id.to_string(), (url.clone(), url_expiry(&url)));
    }
    save_url_cache();
    Ok(url)
}

/// Resolve a URL in the background so the next track starts instantly.
pub fn prefetch_stream_url(video_id: &str) {
    if !is_valid_video_id(video_id) || cached_stream_url(video_id).is_some() {
        return;
    }
    let id = video_id.to_string();
    tauri::async_runtime::spawn(async move {
        let _ = resolve_stream_url(&id).await;
    });
}

/// Containers `rodio` can hand straight to Symphonia here.
///
/// Cargo enables `symphonia-aac`, `symphonia-isomp4` and `symphonia-mp3`, so a
/// YouTube m4a plays as-is. Opus/WebM is the gap — Symphonia 0.5 has no Opus
/// decoder — and only that case still needs ffmpeg.
const PLAYABLE_EXTS: &[&str] = &["m4a", "mp4", "mp3", "aac", "wav", "flac"];

/// Whichever `omni_stream_<id>.*` is on disk, whatever extension it got.
pub fn find_temp_stream(video_id: &str) -> Option<PathBuf> {
    if !is_valid_video_id(video_id) {
        return None;
    }
    let prefix = format!("omni_stream_{}.", video_id);
    let entries = std::fs::read_dir(std::env::temp_dir()).ok()?;
    let mut best: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with(&prefix) || name.ends_with(".part") {
            continue;
        }
        let path = entry.path();
        // Prefer something playable if several generations are lying around.
        let playable = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| PLAYABLE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
            .unwrap_or(false);
        if playable {
            return Some(path);
        }
        best.get_or_insert(path);
    }
    best
}

/// Pull the percentage out of a yt-dlp progress line.
///
/// Lines look like `[download]  12.3% of 4.32MiB at 1.20MiB/s ETA 00:03`.
fn parse_progress_percent(line: &str) -> Option<f64> {
    let token = line.split_whitespace().find(|t| t.ends_with('%'))?;
    token.trim_end_matches('%').parse::<f64>().ok()
}

/// Delete the temp file for a specific video ID.
pub fn cleanup_temp_stream(video_id: &str) {
    if !is_valid_video_id(video_id) {
        return;
    }
    // The extension depends on what YouTube served, so sweep by prefix.
    let prefix = format!("omni_stream_{}.", video_id);
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Download the best audio stream for `video_id` into a temp file.
///
/// Returns the accurate duration (seconds) parsed from the downloaded file.
/// Uses `bestaudio[ext=m4a]/bestaudio` to maximize rodio compatibility.
pub async fn download_temp_stream(
    streamer: tauri::State<'_, StreamerState>,
    app: tauri::AppHandle,
    video_id: &str,
) -> Result<f64, String> {
    if !is_valid_video_id(video_id) {
        return Err(format!("Invalid YouTube video id: {:?}", video_id));
    }

    let ytdlp_bin = find_command("yt-dlp")
        .ok_or_else(|| "yt-dlp is not installed. Please run: uv tool install yt-dlp (or pipx install yt-dlp)".to_string())?;

    let tmp = std::env::temp_dir();
    let output_template = tmp.join(format!("omni_stream_{}.%(ext)s", video_id));
    let output_template_str = output_template.to_string_lossy().to_string();
    let url = format!("https://www.youtube.com/watch?v={}", video_id);

    streamer.abort_active_download().await;
    cleanup_temp_stream(video_id);

    // Resolve ffmpeg path for GUI apps that lack shell PATH.
    let ffmpeg_dir = find_command("ffmpeg").map(|p| {
        std::path::PathBuf::from(&p)
            .parent()
            .unwrap_or(std::path::Path::new("/usr/local/bin"))
            .to_string_lossy()
            .to_string()
    });

    // Try downloading with multiple fallback strategies:
    // Attempt 0: default (no cookies, default client)
    // Attempt 1: android client (bypasses 429 Too Many Requests)
    // Attempt 2: safari cookies
    // Attempt 3: chrome cookies
    // Attempt 4: firefox cookies
    let strategies = [
        ("default", ""),
        ("android", ""),
        ("safari", "safari"),
        ("chrome", "chrome"),
        ("firefox", "firefox"),
    ];
    let mut last_error = String::new();

    for (attempt, (strat_name, browser)) in strategies.iter().enumerate() {
        // Clean up any partial file from previous attempt
        if attempt > 0 {
            cleanup_temp_stream(video_id);
        }

        let mut cmd = tokio::process::Command::new(&ytdlp_bin);

        // For android client, bestaudio might not exist (only format 18 mp4),
        // so we allow 'best' which contains aac audio, which ffmpeg extracts.
        if *strat_name == "android" {
            cmd.arg("-f").arg("bestaudio[ext=m4a]/bestaudio/18/best");
            cmd.arg("--extractor-args")
                .arg("youtube:player_client=android");
        } else {
            cmd.arg("-f").arg("bestaudio[ext=m4a]/bestaudio");
        }

        // mp3, not the m4a YouTube serves: rodio panics inside Symphonia's
        // initialisation on that container even with the index at the front,
        // measured on a fresh download. The progressive path avoids paying for
        // this up front by converting while the track plays; this route is the
        // fallback, so correctness matters more than the seconds it costs.
        cmd.arg("-x")
            .arg("--audio-format")
            .arg("mp3")
            .arg("--no-playlist")
            .arg("--no-warnings")
            // Weak-network behaviour. Nothing plays until this finishes, so a
            // dropped fragment used to mean starting the whole track over;
            // these keep a flaky link limping to the end instead. Fetching
            // fragments in parallel is what actually moves the needle on a
            // high-latency connection.
            .arg("--retries")
            .arg("10")
            .arg("--fragment-retries")
            .arg("10")
            .arg("--socket-timeout")
            .arg("20")
            .arg("--concurrent-fragments")
            .arg("4")
            // One progress update per line, so it can be parsed as it arrives.
            .arg("--newline")
            .arg("-o")
            .arg(&output_template_str)
            .arg(&url)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        if let Some(ref dir) = ffmpeg_dir {
            cmd.arg("--ffmpeg-location").arg(dir);
        }

        // Add browser cookies if this strategy specifies a browser
        if !browser.is_empty() {
            log::info!("yt-dlp retry #{attempt} with cookies from {browser}");

            let cookies_file =
                std::env::temp_dir().join(format!("omni_cookies_{}.txt", std::process::id()));
            let export_cmd = tokio::process::Command::new(&ytdlp_bin)
                .arg("--cookies-from-browser")
                .arg(browser)
                .arg("--cookies")
                .arg(cookies_file.to_string_lossy().as_ref())
                .arg("--no-download")
                .arg("--no-playlist")
                .arg("--no-warnings")
                .arg(&url)
                .kill_on_drop(true)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .await;

            match export_cmd {
                Ok(out) if out.status.success() && cookies_file.exists() => {
                    log::info!("Cookies exported to {}", cookies_file.display());
                    cmd.arg("--cookies")
                        .arg(cookies_file.to_string_lossy().as_ref());
                }
                _ => {
                    cmd.arg("--cookies-from-browser").arg(browser);
                }
            }
        }

        let mut child = match cmd.spawn() {
            Ok(c) => {
                log::info!("yt-dlp attempt #{attempt} ({strat_name}) spawned");
                c
            }
            Err(e) => {
                log::error!("yt-dlp attempt #{attempt} spawn failed: {e}");
                last_error = format!("Failed to spawn yt-dlp: {}", e);
                break;
            }
        };

        // Report progress while the download runs. The only event before this
        // was `stream-buffered`, fired when everything was already done — so
        // the player sat on an indeterminate spinner for the whole wait, which
        // measured 19 s for a five-minute track on a fast connection.
        if let Some(stdout) = child.stdout.take() {
            let app_progress = app.clone();
            let vid_progress = video_id.to_string();
            tauri::async_runtime::spawn(async move {
                use tokio::io::{AsyncBufReadExt, BufReader};
                let mut lines = BufReader::new(stdout).lines();
                let mut last_sent = -1.0_f64;
                while let Ok(Some(line)) = lines.next_line().await {
                    let (phase, percent) = if line.starts_with("[download]") {
                        ("download", parse_progress_percent(&line))
                    } else if line.contains("[ExtractAudio]") {
                        // ffmpeg re-encodes to mp3 once the bytes are in; it is
                        // silent and can take seconds on a long track.
                        ("converting", Some(100.0))
                    } else {
                        continue;
                    };
                    let Some(percent) = percent else { continue };
                    // One event per whole percent: the raw stream is ~10/s.
                    if phase == "download" && (percent - last_sent).abs() < 1.0 {
                        continue;
                    }
                    last_sent = percent;
                    crate::emit_all(
                        &app_progress,
                        "stream-progress",
                        serde_json::json!({
                            "video_id": vid_progress,
                            "percent": percent,
                            "phase": phase
                        }),
                    );
                }
            });
        }

        // Subscribe BEFORE registering the child so a cancel that races with
        // startup is still observed.
        let mut rx = streamer.cancel_tx.subscribe();
        streamer.set_active(child).await;

        // Take the child back out and release the mutex immediately. Awaiting
        // `wait_with_output()` while still holding `active_child` made
        // `abort_active_download()` block on the very lock it needs, so
        // switching tracks mid-stream hung until the download finished and the
        // cancel branch below could never fire.
        let child = {
            let mut guard = streamer.active_child.lock().await;
            match guard.take() {
                Some(c) => c,
                // Already aborted by another task while we were spawning.
                None => return Err("yt-dlp download aborted".to_string()),
            }
        };

        let output = tokio::select! {
            res = child.wait_with_output() => {
                res.map_err(|e| format!("yt-dlp download failed: {}", e))?
            }
            _ = rx.recv() => {
                return Err("yt-dlp download aborted".to_string());
            }
        };

        streamer.clear_active().await;

        log::info!(
            "yt-dlp attempt #{attempt} exit code: {:?}",
            output.status.code()
        );

        if output.status.success() {
            log::info!("yt-dlp attempt #{attempt} succeeded!");
            last_error.clear();
            break; // Success!
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr
            .lines()
            .find(|l| l.contains("ERROR:"))
            .unwrap_or("Unknown error")
            .trim()
            .to_string();

        let is_429 = stderr.contains("HTTP Error 429") || reason.contains("not available");

        // Only retry if it's an auth error or rate limit error
        let is_retryable = is_429
            || reason.contains("Sign in")
            || reason.contains("sign in")
            || reason.contains("confirm your age")
            || reason.contains("bot");

        if !is_retryable || attempt >= strategies.len() - 1 {
            last_error = format!("yt-dlp failed to download stream audio: {}", reason);
            break;
        }

        last_error = reason;
    }

    if !last_error.is_empty() {
        return Err(last_error);
    }

    // Whatever container came down is fine as long as Symphonia decodes it;
    // only Opus/WebM still needs ffmpeg, and that is the rare fallback branch
    // rather than the default path every track used to take.
    let downloaded =
        find_temp_stream(video_id).ok_or_else(|| "Downloaded stream file not found".to_string())?;
    let playable = downloaded
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| PLAYABLE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false);

    let final_path = if playable {
        downloaded
    } else {
        let target =
            temp_stream_path(video_id).ok_or_else(|| "Invalid YouTube video id".to_string())?;
        crate::emit_all(
            &app,
            "stream-progress",
            serde_json::json!({ "video_id": video_id, "percent": 100.0, "phase": "converting" }),
        );
        let ffmpeg_bin = find_command("ffmpeg");
        let converted = if let Some(ref ffmpeg) = ffmpeg_bin {
            let conv_status = tokio::process::Command::new(ffmpeg)
                .arg("-y")
                .arg("-i")
                .arg(&downloaded)
                .arg("-vn")
                .arg("-acodec")
                .arg("libmp3lame")
                .arg("-b:a")
                .arg("192k")
                .arg(&target)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .await;
            matches!(conv_status, Ok(s) if s.success())
        } else {
            false
        };
        if converted {
            let _ = std::fs::remove_file(&downloaded);
            target
        } else {
            // Better to hand the engine the original bytes and let it fail
            // loudly than to claim a file that was never written.
            downloaded
        }
    };

    if !final_path.exists() {
        return Err("Downloaded stream file not found".to_string());
    }
    log::info!("stream ready: {}", final_path.display());

    // Measure the real duration from the decoded audio so lyrics sync is
    // accurate (YouTube metadata duration can differ from actual audio).
    //
    // DEFENSIVE: `rodio::Decoder::new` (via `symphonia`) can panic internally
    // for certain containers (e.g. webm/opus from yt-dlp fallback) with
    // "Internal error: entered unreachable code: Seek errors should not occur
    // during initialization". The previous code only caught `JoinError`, not
    // the underlying panic, so the error message was misleading. We now:
    //   1. Wrap the decode step in `std::panic::catch_unwind` to turn any
    //      panic into a recoverable `Err(String)`.
    //   2. Fall back to `lofty` (metadata-only) when rodio cannot decode the
    //      stream, since lofty never decodes audio bytes and so cannot panic
    //      on probe/init.
    let duration = tokio::task::spawn_blocking(move || -> Result<f64, String> {
        // Step 1: try rodio (works for mp3/wav/flac/ogg/m4a).
        if let Ok(file) = std::fs::File::open(&final_path) {
            let reader = std::io::BufReader::new(file);
            let decode_result = std::panic::catch_unwind(|| {
                Decoder::new(reader).ok().and_then(|d| d.total_duration())
            });
            if let Ok(Some(d)) = decode_result {
                return Ok(d.as_secs_f64());
            }
        }
        // Step 2: lofty metadata-only fallback (handles webm/opus and any
        // other container that rodio can't decode).
        if let Ok(tagged) = lofty::probe::Probe::open(&final_path).and_then(|p| p.read()) {
            let props = tagged.properties();
            return Ok(props.duration().as_secs_f64());
        }
        // Step 3: give up gracefully — engine will fall back to 0.0.
        Ok(0.0)
    })
    .await
    .map_err(|e| format!("Duration task join failed: {}", e))?
    .unwrap_or(0.0);

    // Notify the UI that buffering is done.
    crate::emit_all(
        &app,
        "stream-buffered",
        serde_json::json!({ "video_id": video_id }),
    );

    Ok(duration)
}

/// Build a `Track` from a `StreamTrack` ready to be inserted into the library.
pub fn stream_track_to_db_track(st: &StreamTrack) -> Track {
    let id = db::stable_id(&format!("stream:{}", st.video_id));
    Track {
        id,
        title: st.title.clone(),
        artist: st.artist.clone(),
        album: format!("{} (YouTube)", st.title),
        duration: st.duration,
        cover_url: st.thumbnail_url.clone(),
        file_path: format!("yt:{}", st.video_id),
        is_favorite: false,
        play_count: 0,
        genre: None,
        source_type: SourceType::Stream,
        video_id: Some(st.video_id.clone()),
    }
}

/// Convert a `YouTubeSearchResult` from `downloader.rs` into a `StreamTrack`.
/// Falls back to webpage metadata if parsing fails.
pub fn search_result_to_stream(r: &crate::downloader::YouTubeSearchResult) -> StreamTrack {
    let duration_secs = parse_duration_string(&r.duration_string).unwrap_or(0);
    StreamTrack {
        video_id: r.id.clone(),
        title: r.title.clone(),
        artist: r.channel.clone(),
        duration: duration_secs,
        thumbnail_url: r.thumbnail_url.clone(),
    }
}

fn parse_duration_string(s: &str) -> Option<u32> {
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        2 => {
            let m: u32 = parts[0].parse().ok()?;
            let sec: u32 = parts[1].parse().ok()?;
            Some(m * 60 + sec)
        }
        3 => {
            let h: u32 = parts[0].parse().ok()?;
            let m: u32 = parts[1].parse().ok()?;
            let sec: u32 = parts[2].parse().ok()?;
            Some(h * 3600 + m * 60 + sec)
        }
        _ => None,
    }
}

#[tauri::command]
pub async fn insert_stream_track(
    state: tauri::State<'_, crate::db::DbState>,
    track: StreamTrack,
) -> Result<String, String> {
    let db_track = stream_track_to_db_track(&track);
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::insert_track(&conn, &db_track).map_err(|e| e.to_string())?;
    Ok(db_track.id)
}

#[tauri::command]
pub async fn stream_youtube_search(
    query: String,
    limit: Option<u32>,
) -> Result<Vec<StreamTrack>, String> {
    let results = crate::downloader::search_youtube(query, limit)?;
    Ok(results.iter().map(search_result_to_stream).collect())
}

/// YouTube's own suggestion list for a track, as streamable entries.
///
/// This is what backs autoplay for YouTube tracks. `get_similar_track` cannot:
/// it matches on the local library's `genre` column, which a freshly streamed
/// YouTube track does not have, so it fell through to a random local song.
///
/// Runs on a blocking thread: yt-dlp takes ~3 s, and the HTTP API's runtime has
/// only four workers shared with long-lived SSE streams.
///
/// Returns full `Track`s rather than `StreamTrack`s — the same shape
/// `global_search` hands back for YouTube hits — so the queue can play an entry
/// straight away via its stable `id` and `yt:<video_id>` path.
#[tauri::command]
pub async fn youtube_mix(video_id: String, limit: Option<u32>) -> Result<Vec<Track>, String> {
    let results =
        tokio::task::spawn_blocking(move || crate::downloader::fetch_youtube_mix(&video_id, limit))
            .await
            .map_err(|e| format!("Mix task failed: {}", e))??;
    Ok(results
        .iter()
        .map(|r| stream_track_to_db_track(&search_result_to_stream(r)))
        .collect())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // each parameter is a distinct IPC argument
pub async fn convert_stream_to_download(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::db::DbState>,
    watcher: tauri::State<'_, crate::WatcherState>,
    db_config: tauri::State<'_, crate::DbConfig>,
    track_id: String,
    agent_model: String,
    api_key: String,
    api_base_url: Option<String>,
) -> Result<String, String> {
    let url = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        let track = db::get_track_by_id(&conn, &track_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Track not found".to_string())?;

        if track.source_type != SourceType::Stream {
            return Err("Track is not a stream".to_string());
        }

        let video_id = track
            .video_id
            .clone()
            .ok_or_else(|| "Stream track has no video_id".to_string())?;
        format!("https://www.youtube.com/watch?v={}", video_id)
    };

    crate::downloader::download_youtube(
        app,
        watcher,
        db_config,
        url,
        agent_model,
        api_key,
        api_base_url,
        false,
        None,
        None,
        None, // audio_quality: use the default
        None, // auto_fix_metadata: default (enabled)
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_valid_video_id_accepts_normal_ids() {
        assert!(is_valid_video_id("dQw4w9WgXcQ"));
        assert!(is_valid_video_id("abc-123_XYZ"));
    }

    #[test]
    fn test_is_valid_video_id_rejects_traversal() {
        // `yt:../../..` previously became a real filesystem path that was
        // written to and later deleted.
        assert!(!is_valid_video_id("../../etc/passwd"));
        assert!(!is_valid_video_id("a/b"));
        assert!(!is_valid_video_id("a\\b"));
        assert!(!is_valid_video_id(".."));
        assert!(!is_valid_video_id(""));
        assert!(!is_valid_video_id("id with space"));
        assert!(!is_valid_video_id(&"a".repeat(64)));
    }

    #[test]
    fn test_temp_stream_path_none_for_unsafe_id() {
        assert!(temp_stream_path("../../evil").is_none());
        assert!(temp_stream_path("dQw4w9WgXcQ").is_some());
    }

    #[test]
    fn test_temp_stream_path_stays_in_temp_dir() {
        let p = temp_stream_path("dQw4w9WgXcQ").unwrap();
        assert!(p.starts_with(std::env::temp_dir()));
        assert!(p.to_string_lossy().ends_with("omni_stream_dQw4w9WgXcQ.mp3"));
    }

    #[test]
    fn test_parse_duration_string() {
        assert_eq!(parse_duration_string("3:45"), Some(225));
        assert_eq!(parse_duration_string("1:02:03"), Some(3723));
        assert_eq!(parse_duration_string("bogus"), None);
    }
}
