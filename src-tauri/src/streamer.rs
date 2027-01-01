//! YouTube audio streaming support.
//!
//! Downloads best-audio streams into temporary files so the existing rodio
//! engine can play them like normal local tracks. This avoids re-engineering
//! the audio engine for non-seekable HTTP streams.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Opt-in flag controlling whether `yt-dlp` may fall back to `--cookies-from-browser`
/// (which triggers macOS Keychain prompts for `Chrome Safe Storage`). Disabled by default.
static YOUTUBE_BROWSER_COOKIES_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_youtube_browser_cookies_enabled(enabled: bool) {
    YOUTUBE_BROWSER_COOKIES_ENABLED.store(enabled, Ordering::Release);
}

pub fn youtube_browser_cookies_enabled() -> bool {
    if let Ok(raw) = std::env::var("OMNI_YTDLP_BROWSER_COOKIES") {
        let norm = raw.trim().to_ascii_lowercase();
        if norm == "1" || norm == "true" {
            return true;
        }
        if norm == "0" || norm == "false" {
            return false;
        }
    }
    YOUTUBE_BROWSER_COOKIES_ENABLED.load(Ordering::Acquire)
}

use rodio::{Decoder, Source};
use tokio::sync::Mutex;

use lofty::file::AudioFile;

use crate::db::{self, SourceType, Track};
use crate::downloader::{configure_ytdlp_tokio_command, find_command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamExtractStrategy {
    name: &'static str,
    player_client: Option<&'static str>,
    browser_cookies: Option<&'static str>,
}

const STREAM_EXTRACT_STRATEGIES: &[StreamExtractStrategy] = &[
    StreamExtractStrategy {
        name: "default",
        player_client: None,
        browser_cookies: None,
    },
    StreamExtractStrategy {
        name: "tv",
        player_client: Some("tv"),
        browser_cookies: None,
    },
    StreamExtractStrategy {
        name: "web_embedded",
        player_client: Some("web_embedded"),
        browser_cookies: None,
    },
    StreamExtractStrategy {
        name: "mweb",
        player_client: Some("mweb"),
        browser_cookies: None,
    },
    StreamExtractStrategy {
        name: "android",
        player_client: Some("android"),
        browser_cookies: None,
    },
    StreamExtractStrategy {
        name: "chrome",
        player_client: None,
        browser_cookies: Some("chrome"),
    },
    StreamExtractStrategy {
        name: "brave",
        player_client: None,
        browser_cookies: Some("brave"),
    },
    StreamExtractStrategy {
        name: "edge",
        player_client: None,
        browser_cookies: Some("edge"),
    },
    StreamExtractStrategy {
        name: "firefox",
        player_client: None,
        browser_cookies: Some("firefox"),
    },
    StreamExtractStrategy {
        name: "safari",
        player_client: None,
        browser_cookies: Some("safari"),
    },
];

fn active_stream_extract_strategies(
    allow_browser_cookies: bool,
) -> Vec<&'static StreamExtractStrategy> {
    STREAM_EXTRACT_STRATEGIES
        .iter()
        .filter(|s| allow_browser_cookies || s.browser_cookies.is_none())
        .collect()
}

const STREAM_FORMAT_NORMAL: &str =
    "bestaudio[ext=m4a][protocol^=http]/bestaudio[protocol^=http]/bestaudio[ext=m4a]/bestaudio/18/best[protocol^=http]/best";
const STREAM_FORMAT_SLOW: &str =
    "bestaudio[ext=m4a][protocol^=http][abr<=96]/bestaudio[ext=m4a][protocol^=http]/bestaudio[protocol^=http]/bestaudio[ext=m4a]/bestaudio/18/best[protocol^=http]/best";

fn is_browser_cookies_accessible(browser: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(home) = std::env::var("HOME") else {
            return false;
        };
        let home_path = std::path::Path::new(&home);
        match browser {
            "safari" => {
                let candidates = [
                    home_path.join(
                        "Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies",
                    ),
                    home_path.join("Library/Cookies/Cookies.binarycookies"),
                ];
                candidates
                    .iter()
                    .any(|p| std::fs::File::open(p).is_ok())
            }
            "chrome" => home_path.join("Library/Application Support/Google/Chrome").exists(),
            "brave" => home_path
                .join("Library/Application Support/BraveSoftware/Brave-Browser")
                .exists(),
            "edge" => home_path
                .join("Library/Application Support/Microsoft Edge")
                .exists(),
            "firefox" => home_path.join("Library/Application Support/Firefox/Profiles").exists(),
            _ => true,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = browser;
        true
    }
}

pub(crate) fn is_retryable_ytdlp_error(stderr: &str, reason: &str) -> bool {
    let combined = format!("{stderr}\n{reason}").to_ascii_lowercase();

    let has_auth_or_rate_hint = combined.contains("sign in")
        || combined.contains("cookie")
        || combined.contains("429")
        || combined.contains("bot");

    if !has_auth_or_rate_hint
        && (combined.contains("this video has been removed")
            || combined.contains("video has been removed")
            || combined.contains("copyright claim")
            || combined.contains("account associated with this video has been terminated")
            || combined.contains("video is unavailable"))
    {
        return false;
    }

    const RETRYABLE_PATTERNS: &[&str] = &[
        "http error 429",
        "too many requests",
        "http error 403",
        "forbidden",
        "requested format is not available",
        "format is not available",
        "not available on this app",
        "unable to extract",
        "nsig",
        "player response",
        "sabr",
        "timed out",
        "sign in",
        "confirm your age",
        "not a bot",
        "bot",
        "page needs to be reloaded",
        "po token",
        "operation not permitted",
        "permission denied",
        "errno 1",
        "errno 13",
        "could not find",
        "cookie",
        "keychain",
        "failed to decrypt",
        "database is locked",
        "browser",
    ];

    RETRYABLE_PATTERNS
        .iter()
        .any(|needle| combined.contains(needle))
}

fn extract_ytdlp_error_reason(stderr: &str) -> String {
    stderr
        .lines()
        .find(|l| l.contains("ERROR:"))
        .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("Unknown error")
        .trim()
        .to_string()
}

/// Metadata describing a streamable YouTube video.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct StreamTrack {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub thumbnail_url: String,
}

/// Global state holding the active yt-dlp download process per audio channel
/// (Personal vs Room). Stored in Tauri managed state so commands can abort an
/// in-flight download on one channel without killing the other channel's stream.
pub struct StreamerState {
    pub active_child: Mutex<Option<tokio::process::Child>>,
    pub active_ffmpeg: Arc<std::sync::Mutex<Option<std::process::Child>>>,
    pub cancel_tx: tokio::sync::broadcast::Sender<()>,
    pub room_active_child: Mutex<Option<tokio::process::Child>>,
    pub room_active_ffmpeg: Arc<std::sync::Mutex<Option<std::process::Child>>>,
    pub room_cancel_tx: tokio::sync::broadcast::Sender<()>,
}

impl StreamerState {
    pub fn new() -> Self {
        let (cancel_tx, _) = tokio::sync::broadcast::channel(1);
        let (room_cancel_tx, _) = tokio::sync::broadcast::channel(1);
        Self {
            active_child: Mutex::new(None),
            active_ffmpeg: Arc::new(std::sync::Mutex::new(None)),
            cancel_tx,
            room_active_child: Mutex::new(None),
            room_active_ffmpeg: Arc::new(std::sync::Mutex::new(None)),
            room_cancel_tx,
        }
    }

    pub fn ffmpeg_slot(&self, is_room: bool) -> Arc<std::sync::Mutex<Option<std::process::Child>>> {
        if is_room {
            self.room_active_ffmpeg.clone()
        } else {
            self.active_ffmpeg.clone()
        }
    }

    pub fn subscribe_cancel(&self, is_room: bool) -> tokio::sync::broadcast::Receiver<()> {
        if is_room {
            self.room_cancel_tx.subscribe()
        } else {
            self.cancel_tx.subscribe()
        }
    }

    /// Kill and reap any active ffmpeg transcoding process for the requested channel.
    pub fn abort_ffmpeg_for(&self, is_room: bool) {
        let slot = if is_room {
            &self.room_active_ffmpeg
        } else {
            &self.active_ffmpeg
        };
        let child = slot.lock().ok().and_then(|mut guard| guard.take());
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Kill and reap active ffmpeg transcoding processes across Personal and Room channels.
    pub fn abort_all_ffmpeg(&self) {
        self.abort_ffmpeg_for(false);
        self.abort_ffmpeg_for(true);
    }

    /// Kill any running yt-dlp download and ffmpeg transcode for a specific channel.
    pub async fn abort_channel_download(&self, is_room: bool) {
        let child_mutex = if is_room {
            &self.room_active_child
        } else {
            &self.active_child
        };
        let mut guard = child_mutex.lock().await;
        if let Some(mut child) = guard.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
        }
        drop(guard);

        self.abort_ffmpeg_for(is_room);

        let tx = if is_room {
            &self.room_cancel_tx
        } else {
            &self.cancel_tx
        };
        let _ = tx.send(());
    }

    async fn set_active_for(&self, is_room: bool, child: tokio::process::Child) {
        let child_mutex = if is_room {
            &self.room_active_child
        } else {
            &self.active_child
        };
        let mut guard = child_mutex.lock().await;
        *guard = Some(child);
    }

    async fn clear_active_for(&self, is_room: bool) {
        let child_mutex = if is_room {
            &self.room_active_child
        } else {
            &self.active_child
        };
        let mut guard = child_mutex.lock().await;
        guard.take();
    }
}

impl Drop for StreamerState {
    fn drop(&mut self) {
        self.abort_ffmpeg_for(false);
        self.abort_ffmpeg_for(true);
    }
}

impl Default for StreamerState {
    fn default() -> Self {
        Self::new()
    }
}

/// A playable YouTube video ID (plain `[A-Za-z0-9_-]`, never a playlist `PL...`/`OLAK5uy_...`,
/// dynamic mix `RD...`, or channel `UC...`). Path-safe synthetic IDs (`<= 32` chars) remain
/// allowed for local tests while all YouTube container IDs are strictly rejected.
pub fn is_valid_video_id(video_id: &str) -> bool {
    !video_id.is_empty()
        && video_id.len() <= 32
        && video_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !crate::downloader::is_youtube_non_video_id(video_id)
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

/// Per-channel `.part` staging path so Personal & Room progressive transcodes
/// never clobber one another or pollute the completed `omni_stream_<id>.mp3` cache.
pub fn temp_stream_staging_path(video_id: &str, is_room: bool) -> Option<PathBuf> {
    if !is_valid_video_id(video_id) {
        log::warn!("Rejected unsafe stream video id: {:?}", video_id);
        return None;
    }
    let ch = if is_room { "room" } else { "personal" };
    Some(std::env::temp_dir().join(format!("omni_stream_stage_{}_{}.mp3.part", ch, video_id)))
}

/// Remove incomplete per-channel temp files without disturbing the other channel
/// or an already-valid completed cache file.
pub fn cleanup_channel_temp_stream(video_id: &str, is_room: bool) {
    if !is_valid_video_id(video_id) {
        return;
    }
    if let Some(staging) = temp_stream_staging_path(video_id, is_room) {
        crate::stream_buffer::forget(&staging);
        let _ = std::fs::remove_file(staging);
    }
    let ch = if is_room { "room" } else { "personal" };
    let dl_prefix = format!("omni_stream_dl_{}_{}.", ch, video_id);
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&dl_prefix) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Remove all `omni_stream_*` and `omni_cookies_*` temp files from the OS temp directory.
pub fn cleanup_temp_streams() {
    crate::stream_buffer::forget_all();
    let tmp = std::env::temp_dir();
    if let Ok(entries) = std::fs::read_dir(&tmp) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("omni_stream_") || name_str.starts_with("omni_cookies_") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

struct TempCookieGuard(PathBuf);

impl Drop for TempCookieGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn create_private_cookie_file(path: &std::path::Path) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let _file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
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

type StreamInflightMap = std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>;

fn stream_inflight_map() -> &'static std::sync::Mutex<StreamInflightMap> {
    static INFLIGHT: std::sync::OnceLock<std::sync::Mutex<StreamInflightMap>> =
        std::sync::OnceLock::new();
    INFLIGHT.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

struct StreamSingleflightGuard {
    video_id: String,
    key_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Drop for StreamSingleflightGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = stream_inflight_map().lock() {
            if let Some(existing) = map.get(&self.video_id) {
                // Only remove the entry if it still points to our lock and no other waiter
                // is queued on this Arc (1 strong ref in map + 1 in `self.key_lock` == 2).
                if Arc::ptr_eq(existing, &self.key_lock) && Arc::strong_count(existing) <= 2 {
                    map.remove(&self.video_id);
                }
            }
        }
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

    // Singleflight coalescing per `video_id`: concurrent requests for the same
    // track wait on one yt-dlp extraction instead of spawning N duplicate processes.
    let key_lock = {
        let mut map = stream_inflight_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.entry(video_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _cleanup = StreamSingleflightGuard {
        video_id: video_id.to_string(),
        key_lock: Arc::clone(&key_lock),
    };
    let _flight_guard = key_lock.lock().await;

    // Re-check cache in case an earlier singleflight leader just populated it.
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
        STREAM_FORMAT_SLOW
    } else {
        STREAM_FORMAT_NORMAL
    };
    let watch_url = format!("https://www.youtube.com/watch?v={}", video_id);
    let mut last_error = String::new();
    let strategies = active_stream_extract_strategies(youtube_browser_cookies_enabled());

    for (attempt, strategy) in strategies.into_iter().enumerate() {
        if let Some(browser) = strategy.browser_cookies {
            if !is_browser_cookies_accessible(browser) {
                log::debug!(
                    "Skipping yt-dlp resolve strategy '{}' (cookies inaccessible)",
                    strategy.name
                );
                continue;
            }
        }

        let mut resolve_cmd = tokio::process::Command::new(&ytdlp_bin);
        configure_ytdlp_tokio_command(&mut resolve_cmd, &ytdlp_bin);
        resolve_cmd
            .arg("-f")
            .arg(format_selector)
            .arg("--get-url")
            .arg("--no-playlist")
            .arg("--no-warnings")
            .arg("--socket-timeout")
            .arg("15");

        if let Some(client) = strategy.player_client {
            resolve_cmd
                .arg("--extractor-args")
                .arg(format!("youtube:player_client={client}"));
        }
        if let Some(browser) = strategy.browser_cookies {
            resolve_cmd.arg("--cookies-from-browser").arg(browser);
        }

        resolve_cmd
            .arg(&watch_url)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null());

        let output = match tokio::time::timeout(
            std::time::Duration::from_secs(35),
            resolve_cmd.output(),
        )
        .await
        {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => {
                return Err(format!("Failed to run yt-dlp: {}", e));
            }
            Err(_) => {
                log::warn!(
                    "yt-dlp resolve attempt #{attempt} ({}) timed out for {}",
                    strategy.name,
                    video_id
                );
                last_error = format!("timed out on strategy {}", strategy.name);
                continue;
            }
        };

        if output.status.success() {
            if let Some(url) = String::from_utf8_lossy(&output.stdout)
                .lines()
                .find(|l| l.starts_with("http"))
                .map(|l| l.to_string())
            {
                if let Ok(mut cache) = url_cache().lock() {
                    cache.insert(video_id.to_string(), (url.clone(), url_expiry(&url)));
                    if cache.len() > 256 {
                        let now = std::time::SystemTime::now();
                        cache.retain(|_, (_, exp)| *exp > now);
                        while cache.len() > 256 {
                            if let Some(oldest_key) = cache
                                .iter()
                                .min_by_key(|(_, (_, exp))| *exp)
                                .map(|(k, _)| k.clone())
                            {
                                cache.remove(&oldest_key);
                            } else {
                                break;
                            }
                        }
                    }
                }
                save_url_cache();
                return Ok(url);
            }
            last_error = format!("yt-dlp returned no URL on strategy {}", strategy.name);
            continue;
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = extract_ytdlp_error_reason(&stderr);
        log::warn!(
            "yt-dlp resolve attempt #{attempt} ({}) failed for {}: {}",
            strategy.name,
            video_id,
            reason
        );
        last_error = reason.clone();
        if !is_retryable_ytdlp_error(&stderr, &reason) {
            break;
        }
    }

    if last_error.is_empty() {
        last_error = "all extraction strategies were skipped or unavailable".to_string();
    }
    Err(format!("yt-dlp could not resolve the stream: {}", last_error))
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

/// Download the best audio stream for `video_id` into a temp file.
///
/// Returns the accurate duration (seconds) parsed from the downloaded file.
/// Uses `bestaudio[ext=m4a]/bestaudio` to maximize rodio compatibility.
pub async fn download_temp_stream(
    streamer: tauri::State<'_, StreamerState>,
    app: tauri::AppHandle,
    video_id: &str,
) -> Result<f64, String> {
    download_temp_stream_for_channel(&streamer, app, video_id, false).await
}

pub async fn download_temp_stream_for_channel(
    streamer: &StreamerState,
    app: tauri::AppHandle,
    video_id: &str,
    is_room: bool,
) -> Result<f64, String> {
    if !is_valid_video_id(video_id) {
        return Err(format!("Invalid YouTube video id: {:?}", video_id));
    }

    let ytdlp_bin = find_command("yt-dlp")
        .ok_or_else(|| "yt-dlp is not installed. Please run: uv tool install yt-dlp (or pipx install yt-dlp)".to_string())?;

    let tmp = std::env::temp_dir();
    let ch_tag = if is_room { "room" } else { "personal" };
    let dl_prefix = format!("omni_stream_dl_{}_{}.", ch_tag, video_id);
    let output_template = tmp.join(format!("{}%(ext)s", dl_prefix));
    let output_template_str = output_template.to_string_lossy().to_string();
    let url = format!("https://www.youtube.com/watch?v={}", video_id);

    streamer.abort_channel_download(is_room).await;
    cleanup_channel_temp_stream(video_id, is_room);

    // Resolve ffmpeg path for GUI apps that lack shell PATH.
    let ffmpeg_dir = find_command("ffmpeg").map(|p| {
        std::path::PathBuf::from(&p)
            .parent()
            .unwrap_or(std::path::Path::new("/usr/local/bin"))
            .to_string_lossy()
            .to_string()
    });

    // Try cookie-less clients first (fast and free of TCC/Keychain prompts),
    // and only include browser cookie profiles when explicitly opted in.
    let mut last_error = String::new();
    let mut succeeded = false;
    let strategies = active_stream_extract_strategies(youtube_browser_cookies_enabled());

    for (attempt, strategy) in strategies.into_iter().enumerate() {
        if let Some(browser) = strategy.browser_cookies {
            if !is_browser_cookies_accessible(browser) {
                log::debug!(
                    "Skipping yt-dlp download strategy '{}' (cookies inaccessible)",
                    strategy.name
                );
                continue;
            }
        }

        // Clean up any partial file from previous attempt
        if attempt > 0 {
            cleanup_channel_temp_stream(video_id, is_room);
        }

        let mut rx = streamer.subscribe_cancel(is_room);
        let mut cmd = tokio::process::Command::new(&ytdlp_bin);
        configure_ytdlp_tokio_command(&mut cmd, &ytdlp_bin);

        cmd.arg("-f").arg(STREAM_FORMAT_NORMAL);
        if let Some(client) = strategy.player_client {
            cmd.arg("--extractor-args")
                .arg(format!("youtube:player_client={client}"));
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

        // Add browser cookies if this strategy specifies a browser.
        // Hold `_cookie_guard` across the entire `yt-dlp` execution so the
        // `0600` temp cookie file is guaranteed to be deleted on exit/drop.
        let mut _cookie_guard: Option<TempCookieGuard> = None;
        if let Some(browser) = strategy.browser_cookies {
            log::info!("yt-dlp retry #{attempt} with cookies from {browser}");

            let cookies_file = std::env::temp_dir().join(format!(
                "omni_cookies_{}_{}_{}.txt",
                std::process::id(),
                video_id,
                attempt
            ));
            let _ = create_private_cookie_file(&cookies_file);
            _cookie_guard = Some(TempCookieGuard(cookies_file.clone()));

            let mut export_cmd = tokio::process::Command::new(&ytdlp_bin);
            configure_ytdlp_tokio_command(&mut export_cmd, &ytdlp_bin);
            export_cmd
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
                .stderr(std::process::Stdio::piped());

            let export_res = tokio::select! {
                res = export_cmd.output() => res,
                _ = rx.recv() => {
                    cleanup_channel_temp_stream(video_id, is_room);
                    return Err("yt-dlp download aborted".to_string());
                }
            };

            match export_res {
                Ok(out)
                    if out.status.success()
                        && std::fs::metadata(&cookies_file)
                            .map(|m| m.len() > 0)
                            .unwrap_or(false) =>
                {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &cookies_file,
                            std::fs::Permissions::from_mode(0o600),
                        );
                    }
                    log::info!("Cookies exported to {}", cookies_file.display());
                    cmd.arg("--cookies")
                        .arg(cookies_file.to_string_lossy().as_ref());
                }
                Ok(out) => {
                    let export_stderr = String::from_utf8_lossy(&out.stderr);
                    let reason = extract_ytdlp_error_reason(&export_stderr);
                    log::warn!(
                        "Cookie export failed for strategy '{}' ({}): {}",
                        strategy.name,
                        browser,
                        reason
                    );
                    last_error = format!("yt-dlp cookie export ({browser}) failed: {reason}");
                    continue;
                }
                Err(e) => {
                    log::warn!(
                        "Cookie export spawn failed for strategy '{}' ({}): {}",
                        strategy.name,
                        browser,
                        e
                    );
                    last_error = format!("yt-dlp cookie export ({browser}) spawn failed: {e}");
                    continue;
                }
            }
        }

        let mut child = match cmd.spawn() {
            Ok(c) => {
                log::info!("yt-dlp attempt #{attempt} ({}) spawned", strategy.name);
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

        streamer.set_active_for(is_room, child).await;

        // Take the child back out and release the mutex immediately. Awaiting
        // `wait_with_output()` while still holding `active_child` made
        // `abort_active_download()` block on the very lock it needs, so
        // switching tracks mid-stream hung until the download finished and the
        // cancel branch below could never fire.
        let child = {
            let child_mutex = if is_room {
                &streamer.room_active_child
            } else {
                &streamer.active_child
            };
            let mut guard = child_mutex.lock().await;
            match guard.take() {
                Some(c) => c,
                // Already aborted by another task while we were spawning.
                None => {
                    cleanup_channel_temp_stream(video_id, is_room);
                    return Err("yt-dlp download aborted".to_string());
                }
            }
        };

        let output = tokio::select! {
            res = child.wait_with_output() => {
                match res {
                    Ok(out) => out,
                    Err(e) => {
                        streamer.clear_active_for(is_room).await;
                        cleanup_channel_temp_stream(video_id, is_room);
                        return Err(format!("yt-dlp download failed: {}", e));
                    }
                }
            }
            _ = rx.recv() => {
                streamer.clear_active_for(is_room).await;
                cleanup_channel_temp_stream(video_id, is_room);
                return Err("yt-dlp download aborted".to_string());
            }
        };

        streamer.clear_active_for(is_room).await;

        log::info!(
            "yt-dlp attempt #{attempt} exit code: {:?}",
            output.status.code()
        );

        if output.status.success() {
            log::info!("yt-dlp attempt #{attempt} ({}) succeeded!", strategy.name);
            last_error.clear();
            succeeded = true;
            break; // Success!
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = extract_ytdlp_error_reason(&stderr);
        let is_retryable = is_retryable_ytdlp_error(&stderr, &reason);

        if !is_retryable || attempt >= STREAM_EXTRACT_STRATEGIES.len() - 1 {
            last_error = format!("yt-dlp failed to download stream audio: {}", reason);
            break;
        }

        last_error = format!("yt-dlp failed to download stream audio: {}", reason);
    }

    if !succeeded {
        cleanup_channel_temp_stream(video_id, is_room);
        if last_error.is_empty() {
            last_error = "yt-dlp failed to download stream audio: no strategy succeeded".to_string();
        }
        return Err(last_error);
    }

    // Whatever container came down from this channel's download dir is promoted
    // atomically into `omni_stream_<id>.<ext>` ONLY once complete so partial
    // files are never picked up as complete cache hits.
    let downloaded = match std::fs::read_dir(&tmp).ok().and_then(|entries| {
        entries
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.starts_with(&dl_prefix) && !name.ends_with(".part")
            })
    }) {
        Some(p) => p,
        None => {
            cleanup_channel_temp_stream(video_id, is_room);
            return Err("Downloaded stream file not found".to_string());
        }
    };
    let dl_ext = downloaded
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let playable = dl_ext
        .as_deref()
        .map(|e| PLAYABLE_EXTS.contains(&e))
        .unwrap_or(false);

    let final_path = if playable {
        let ext = dl_ext.unwrap_or_else(|| "mp3".to_string());
        let dest = tmp.join(format!("omni_stream_{}.{}", video_id, ext));
        if std::fs::rename(&downloaded, &dest).is_ok() {
            dest
        } else {
            downloaded
        }
    } else {
        let target =
            temp_stream_path(video_id).ok_or_else(|| "Invalid YouTube video id".to_string())?;
        let staging = temp_stream_staging_path(video_id, is_room)
            .ok_or_else(|| "Invalid YouTube video id".to_string())?;
        crate::emit_all(
            &app,
            "stream-progress",
            serde_json::json!({ "video_id": video_id, "percent": 100.0, "phase": "converting" }),
        );
        let ffmpeg_bin = find_command("ffmpeg");
        let converted = if let Some(ref ffmpeg) = ffmpeg_bin {
            let mut cancel_rx = streamer.subscribe_cancel(is_room);
            let mut ff_cmd = tokio::process::Command::new(ffmpeg);
            ff_cmd
                .arg("-y")
                .arg("-i")
                .arg(&downloaded)
                .arg("-vn")
                .arg("-acodec")
                .arg("libmp3lame")
                .arg("-b:a")
                .arg("192k")
                .arg("-f")
                .arg("mp3")
                .arg(&staging)
                .kill_on_drop(true)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            tokio::select! {
                conv_status = ff_cmd.status() => matches!(conv_status, Ok(s) if s.success()),
                _ = cancel_rx.recv() => {
                    cleanup_channel_temp_stream(video_id, is_room);
                    return Err("ffmpeg conversion aborted".to_string());
                }
            }
        } else {
            false
        };
        if converted && std::fs::rename(&staging, &target).is_ok() {
            let _ = std::fs::remove_file(&downloaded);
            target
        } else {
            let _ = std::fs::remove_file(&staging);
            // Only keep non-playable if nothing else, or move/clean staging
            cleanup_channel_temp_stream(video_id, is_room);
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
        year: None,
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

pub(crate) fn insert_stream_track_with_conn(
    conn: &rusqlite::Connection,
    track: &StreamTrack,
) -> Result<String, String> {
    if !is_valid_video_id(&track.video_id) {
        return Err(format!(
            "ID '{}' không phải video YouTube đơn hợp lệ (không thể lưu Playlist/Mix/Channel vào thư viện).",
            track.video_id
        ));
    }
    let db_track = stream_track_to_db_track(track);
    db::insert_track(conn, &db_track).map_err(|e| e.to_string())?;
    db::mark_track_in_library(conn, &db_track.id).map_err(|e| e.to_string())?;
    Ok(db_track.id)
}

#[tauri::command]
pub async fn insert_stream_track(
    state: tauri::State<'_, crate::db::DbState>,
    track: StreamTrack,
) -> Result<String, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    insert_stream_track_with_conn(&conn, &track)
}

#[tauri::command]
pub async fn stream_youtube_search(
    query: String,
    limit: Option<u32>,
) -> Result<Vec<StreamTrack>, String> {
    let results = crate::downloader::search_youtube(query, limit)?;
    Ok(results.iter().map(search_result_to_stream).collect())
}

pub fn persist_mix_tracks(conn: &rusqlite::Connection, tracks: &[Track]) {
    for track in tracks {
        if track.source_type == SourceType::Stream {
            let valid_vid = track
                .video_id
                .as_deref()
                .is_some_and(is_valid_video_id);
            if !valid_vid || track.duration == 0 {
                continue;
            }
        }
        let _ = db::insert_track(conn, track);
    }
}

pub(crate) async fn youtube_mix_with_db(
    db_state: Option<&crate::db::DbState>,
    seed_or_mix_id: String,
    limit: Option<u32>,
) -> Result<Vec<Track>, String> {
    let results = tokio::task::spawn_blocking(move || {
        crate::downloader::fetch_youtube_mix(&seed_or_mix_id, limit)
    })
    .await
    .map_err(|e| format!("Mix task failed: {}", e))??;
    let tracks: Vec<Track> = results
        .iter()
        .map(|r| stream_track_to_db_track(&search_result_to_stream(r)))
        .collect();
    if let Some(db_state) = db_state {
        if let Ok(conn) = db_state.conn.lock() {
            persist_mix_tracks(&conn, &tracks);
        }
    }
    Ok(tracks)
}

pub(crate) async fn youtube_playlist_with_db(
    db_state: Option<&crate::db::DbState>,
    playlist_url_or_id: String,
    limit: Option<u32>,
) -> Result<Vec<Track>, String> {
    let results = tokio::task::spawn_blocking(move || {
        crate::downloader::fetch_youtube_playlist(&playlist_url_or_id, limit)
    })
    .await
    .map_err(|e| format!("Playlist task failed: {}", e))??;
    let tracks: Vec<Track> = results
        .iter()
        .map(|r| stream_track_to_db_track(&search_result_to_stream(r)))
        .collect();
    if let Some(db_state) = db_state {
        if let Ok(conn) = db_state.conn.lock() {
            persist_mix_tracks(&conn, &tracks);
        }
    }
    Ok(tracks)
}

#[tauri::command]
pub async fn youtube_mix(
    app: tauri::AppHandle,
    video_id: String,
    limit: Option<u32>,
) -> Result<Vec<Track>, String> {
    use tauri::Manager;
    let db_opt = app.try_state::<crate::db::DbState>();
    youtube_mix_with_db(db_opt.as_deref(), video_id, limit).await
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
        assert!(!is_valid_video_id("RDYcpMVsvK8pk"));
        assert!(!is_valid_video_id("RDEM_YSw5MjO6pvvOK8g0Bl-rQ"));
        assert!(!is_valid_video_id("PL3NVXx339FHWovej5FfYCTyRrKxpatyIR"));
        assert!(!is_valid_video_id("UCnViSbCfRPqGP1xhZqWA2OA"));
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

    #[test]
    fn test_persist_mix_tracks_enables_history_and_favorites_fk() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        crate::db::init_db(&conn).unwrap();

        let st = StreamTrack {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Why Do I Love You".to_string(),
            artist: "Westlife".to_string(),
            duration: 220,
            thumbnail_url: "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg".to_string(),
        };
        let track = stream_track_to_db_track(&st);
        persist_mix_tracks(&conn, std::slice::from_ref(&track));

        // Both increment_play_count (playback_history FK) and toggle_favorite must succeed
        crate::db::increment_play_count(&conn, &track.id).unwrap();
        crate::db::toggle_favorite(&conn, &track.id).unwrap();
        let favs = crate::db::get_favorite_tracks(&conn).unwrap();
        assert_eq!(favs.len(), 1);
        assert_eq!(favs[0].id, track.id);
    }

    fn spawn_dummy_sleeper(secs: u32) -> std::process::Child {
        #[cfg(unix)]
        {
            std::process::Command::new("sleep")
                .arg(secs.to_string())
                .spawn()
                .expect("should spawn sleep")
        }
        #[cfg(windows)]
        {
            std::process::Command::new("ping")
                .args(["-n", &(secs + 1).to_string(), "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("should spawn ping sleeper")
        }
    }

    #[tokio::test]
    async fn test_streamer_aborts_ffmpeg_on_skip() {
        let streamer = StreamerState::new();
        let child = spawn_dummy_sleeper(60);
        #[cfg(unix)]
        let pid = child.id();
        {
            let mut guard = streamer.active_ffmpeg.lock().unwrap();
            *guard = Some(child);
        }

        // Aborting Room channel must NOT kill Personal's ffmpeg process
        streamer.abort_channel_download(true).await;
        assert!(streamer.active_ffmpeg.lock().unwrap().is_some());

        streamer.abort_channel_download(false).await;

        let guard = streamer.active_ffmpeg.lock().unwrap();
        assert!(guard.is_none());

        #[cfg(unix)]
        {
            let status = std::process::Command::new("kill")
                .arg("-0")
                .arg(pid.to_string())
                .status();
            assert!(
                status.is_err() || !status.unwrap().success(),
                "child process should be terminated"
            );
        }
    }

    #[test]
    fn test_temp_stream_staging_path_isolated_per_channel() {
        let personal = temp_stream_staging_path("dQw4w9WgXcQ", false).unwrap();
        let room = temp_stream_staging_path("dQw4w9WgXcQ", true).unwrap();
        assert_ne!(personal, room);
        assert!(personal
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with(".mp3.part")));
        assert!(room
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with(".mp3.part")));
        assert!(temp_stream_staging_path("../../evil", true).is_none());
    }

    #[test]
    fn test_streamer_abort_all_ffmpeg_kills_both_personal_and_room() {
        let streamer = StreamerState::new();
        let personal_child = spawn_dummy_sleeper(30);
        let room_child = spawn_dummy_sleeper(30);

        #[cfg(unix)]
        let personal_pid = personal_child.id();
        #[cfg(unix)]
        let room_pid = room_child.id();

        *streamer.active_ffmpeg.lock().unwrap() = Some(personal_child);
        *streamer.room_active_ffmpeg.lock().unwrap() = Some(room_child);

        streamer.abort_all_ffmpeg();

        assert!(streamer.active_ffmpeg.lock().unwrap().is_none());
        assert!(streamer.room_active_ffmpeg.lock().unwrap().is_none());

        #[cfg(unix)]
        for pid in [personal_pid, room_pid] {
            let status = std::process::Command::new("kill")
                .arg("-0")
                .arg(pid.to_string())
                .status();
            assert!(
                !status.map(|s| s.success()).unwrap_or(false),
                "reaped child pid {} should no longer exist",
                pid
            );
        }
    }

    #[test]
    fn test_stream_extract_strategies_try_cookieless_before_browsers_and_safari_last() {
        let names: Vec<&str> = STREAM_EXTRACT_STRATEGIES.iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            vec![
                "default",
                "tv",
                "web_embedded",
                "mweb",
                "android",
                "chrome",
                "brave",
                "edge",
                "firefox",
                "safari",
            ]
        );
        for strat in &STREAM_EXTRACT_STRATEGIES[..5] {
            assert!(strat.browser_cookies.is_none());
        }
        assert_eq!(
            STREAM_EXTRACT_STRATEGIES.last().and_then(|s| s.browser_cookies),
            Some("safari")
        );

        let cookieless = active_stream_extract_strategies(false);
        assert_eq!(cookieless.len(), 5);
        assert!(cookieless.iter().all(|s| s.browser_cookies.is_none()));

        let with_cookies = active_stream_extract_strategies(true);
        assert_eq!(with_cookies.len(), STREAM_EXTRACT_STRATEGIES.len());
        assert_eq!(
            with_cookies.last().and_then(|s| s.browser_cookies),
            Some("safari")
        );
    }

    #[test]
    fn test_is_retryable_ytdlp_error_retries_tcc_cookie_429_sabr_and_stops_on_removed_video() {
        assert!(is_retryable_ytdlp_error(
            "",
            "ERROR: [Errno 1] Operation not permitted: '/Users/x/Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies'"
        ));
        assert!(is_retryable_ytdlp_error(
            "WARNING: SABR-only streaming experiment",
            "ERROR: Requested format is not available."
        ));
        assert!(is_retryable_ytdlp_error(
            "HTTP Error 429: Too Many Requests",
            "ERROR: [youtube] OT5msu-dap8: Sign in to confirm you're not a bot."
        ));
        assert!(is_retryable_ytdlp_error(
            "",
            "ERROR: Failed to decrypt chrome cookie via Keychain"
        ));
        assert!(is_retryable_ytdlp_error(
            "",
            "ERROR: [youtube] xyz: This video is not available on this app."
        ));
        assert!(is_retryable_ytdlp_error(
            "WARNING: unable to extract nsig function",
            "ERROR: Failed to parse player response"
        ));
        assert!(!is_retryable_ytdlp_error(
            "ERROR: [youtube] abc: Video is unavailable. This video has been removed by the uploader.",
            "ERROR: [youtube] abc: Video is unavailable."
        ));
        assert!(!is_retryable_ytdlp_error(
            "ERROR: [youtube] abc: This video is no longer available due to a copyright claim.",
            "ERROR: [youtube] abc: copyright claim"
        ));
        // Removed/unavailable wording paired with auth/rate-limit hint must still retry.
        assert!(is_retryable_ytdlp_error(
            "ERROR: [youtube] abc: Video is unavailable. Sign in to confirm you're not a bot.",
            "ERROR: [youtube] abc: Video is unavailable."
        ));
    }
}
