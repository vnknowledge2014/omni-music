use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::Command;
use tauri::Manager;

/// Ordered list of candidate Python interpreters, as ABSOLUTE paths.
///
/// Absolute matters: a macOS GUI app launched from Finder inherits only a
/// minimal PATH (/usr/bin:/bin:/usr/sbin:/sbin), so returning a bare name like
/// "python3.13" resolved fine in a terminal and then failed to spawn in the
/// shipped app. asdf/pyenv/uv installs also live outside that PATH, so their
/// directories are enumerated explicitly.
fn is_version_manager_shim(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized.contains("/.asdf/shims/")
        || normalized.contains("/.pyenv/shims/")
        || normalized.contains("/pyenv-win/shims/")
}

fn python_candidates() -> Vec<String> {
    // Windows sets USERPROFILE rather than HOME.
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    let mut out: Vec<String> = Vec::new();

    fn push(out: &mut Vec<String>, p: String) {
        if std::path::Path::new(&p).exists() && !out.contains(&p) {
            out.push(p);
        }
    }

    // An interpreter provisioned specifically for this app wins outright.
    if !home.is_empty() {
        push(
            &mut out,
            format!("{}/.omni-music/ai-venv/bin/python3", home),
        );

        // asdf / pyenv installs, newest version directory first.
        for root in [
            format!("{}/.asdf/installs/python", home),
            format!("{}/.pyenv/versions", home),
        ] {
            if let Ok(entries) = std::fs::read_dir(&root) {
                let mut versions: Vec<String> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect();
                versions.sort_by(|a, b| b.cmp(a));
                for v in versions {
                    push(&mut out, format!("{}/{}/bin/python3", root, v));
                }
            }
        }
    }

    // Standard system locations.
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        for v in ["312", "311", "313", "310"] {
            push(
                &mut out,
                format!("{}\\Programs\\Python\\Python{}\\python.exe", local, v),
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    for prefix in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        for bin in [
            "python3.12",
            "python3.11",
            "python3.13",
            "python3.10",
            "python3",
            "python",
        ] {
            push(&mut out, format!("{}/{}", prefix, bin));
        }
    }

    // Finally whatever is on PATH — resolved to an absolute path, not a name.
    // `which` is Unix-only; Windows uses `where`.
    let finder = if cfg!(target_os = "windows") {
        "where"
    } else {
        "which"
    };
    for bin in ["python3", "python"] {
        if let Ok(o) = Command::new(finder).arg(bin).output() {
            if o.status.success() {
                // `where` can print several matches; take the first line.
                let raw = String::from_utf8_lossy(&o.stdout);
                let resolved = raw.lines().next().unwrap_or("").trim().to_string();
                if !resolved.is_empty() && !is_version_manager_shim(&resolved) {
                    push(&mut out, resolved);
                }
            }
        }
    }

    out
}

/// First usable Python interpreter, or None when none exists.
fn find_python() -> Option<String> {
    python_candidates().into_iter().next()
}

/// True when `python` can import `stable_whisper`.
fn has_stable_ts(python: &str) -> bool {
    Command::new(python)
        .arg("-c")
        .arg("import importlib.util,sys; sys.exit(0 if importlib.util.find_spec('stable_whisper') else 1)")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// The interpreter that can actually run the aligner: the first candidate with
/// stable-ts installed. The dependency may live in any one of several
/// interpreters (asdf, Homebrew, a venv), so pick by capability, not by name.
pub fn find_python_for_ai_sync() -> Option<String> {
    python_candidates().into_iter().find(|p| has_stable_ts(p))
}

/// Whether AI Auto-Sync can actually run right now.
///
/// The aligner needs Python plus stable-ts/torch. Without a synchronous check
/// the agent's tool returned "started..." immediately, the model treated that
/// as success, and the real failure only surfaced later in a separate message
/// the model never saw — so it kept telling users the sync had worked.
///
/// A successful probe is cached; a failure is re-probed so installing the
/// packages takes effect without restarting the app.
pub fn check_ai_sync_available() -> Result<(), String> {
    const ERR_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30);
    static OK: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    static LAST_ERR: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, String)>>> =
        std::sync::OnceLock::new();

    if OK.get().is_some() {
        return Ok(());
    }

    let err_cache = LAST_ERR.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = err_cache.lock() {
        if let Some((checked_at, ref msg)) = *guard {
            if checked_at.elapsed() < ERR_CACHE_TTL {
                return Err(msg.clone());
            }
        }
    }

    if find_python_for_ai_sync().is_some() {
        if let Ok(mut guard) = err_cache.lock() {
            *guard = None;
        }
        let _ = OK.set(());
        return Ok(());
    }

    let err_msg = match find_python() {
        Some(py) => format!(
            "Thiếu thư viện AI (stable-ts/torch). Cài bằng: {} -m pip install stable-ts torch. \
             Lưu ý macOS Intel (x86_64): torch chỉ có bản cho Python 3.8-3.12 (torch 2.2.2 là \
             bản cuối cùng), Python 3.13/3.14 không có wheel torch nào",
            py
        ),
        None => "Không tìm thấy Python 3. Cài đặt tại https://python.org rồi chạy: \
                 pip3 install stable-ts torch"
            .to_string(),
    };

    if let Ok(mut guard) = err_cache.lock() {
        *guard = Some((std::time::Instant::now(), err_msg.clone()));
    }
    Err(err_msg)
}

pub const CURRENT_LYRICS_MATCHER_VERSION: i64 = 2;
const MAX_CONCURRENT_AI_SYNC: usize = 1;

static AI_SYNC_SEMAPHORE: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(MAX_CONCURRENT_AI_SYNC);

#[derive(Debug, Clone, Default)]
pub struct FetchLyricsOptions {
    pub force_refresh: bool,
    pub lrclib_id: Option<i64>,
    pub search_query: Option<String>,
    pub include_web_fallback: bool,
}

impl FetchLyricsOptions {
    pub fn auto_default() -> Self {
        Self {
            force_refresh: false,
            lrclib_id: None,
            search_query: None,
            include_web_fallback: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLyricsQuery {
    pub raw_title: String,
    pub raw_artist: String,
    pub primary_title: String,
    pub title_variants: Vec<String>,
    pub artist_candidates: Vec<String>,
    pub effective_artist: String,
    pub raw_title_has_variant: Vec<String>,
    pub is_non_single: bool,
}

// ── Lyrics candidate structures ────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LrcCandidate {
    pub id: i64,
    pub track_name: String,
    pub artist_name: String,
    pub album_name: String,
    pub duration: f64,
    pub has_synced: bool,
    pub has_plain: bool,
}

impl LrcCandidate {
    fn from_value(v: &Value) -> Option<Self> {
        Some(LrcCandidate {
            id: v.get("id")?.as_i64()?,
            track_name: v.get("trackName")?.as_str().unwrap_or("").to_string(),
            artist_name: v.get("artistName")?.as_str().unwrap_or("").to_string(),
            album_name: v
                .get("albumName")
                .and_then(|a| a.as_str())
                .unwrap_or("")
                .to_string(),
            duration: v.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0),
            has_synced: v
                .get("syncedLyrics")
                .and_then(|s| s.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            has_plain: v
                .get("plainLyrics")
                .and_then(|s| s.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false),
        })
    }
}

// ── Smart YouTube / Local metadata parser & verification gate ──────────

const VARIANT_KEYWORDS: &[&str] = &[
    "remix",
    "live",
    "acoustic",
    "karaoke",
    "instrumental",
    "sped up",
    "slowed",
    "nightcore",
];

const HARD_REJECT_VARIANTS: &[&str] = &[
    "karaoke",
    "instrumental",
    "sped up",
    "slowed",
    "nightcore",
    "tribute",
    "ringtone",
];

const NON_SINGLE_KEYWORDS: &[&str] = &[
    "full album",
    "complete album",
    "megamix",
    "1 hour",
    "2 hours",
    "10 hours",
    "nonstop",
    "playlist",
    "compilation",
    "dj set",
    "mixtape",
];

const AGGREGATOR_CHANNELS: &[&str] = &[
    "7clouds",
    "syrebralvibes",
    "uniqode",
    "cloudkid",
    "proximity",
    "trapnation",
    "republicrecords",
    "sonyanimation",
    "sonypicturesanimation",
    "netflix",
    "lyrics",
    "lyricvideo",
    "vibemusic",
    "chilltracks",
    "karaoke",
    "musiclyrics",
    "poplyrics",
];

const ALLOWED_WEB_LYRICS_HOSTS: &[&str] = &[
    "genius.com",
    "www.azlyrics.com",
    "azlyrics.com",
    "www.lyrics.com",
    "www.nhaccuatui.com",
    "nhaccuatui.com",
    "loibaihat.biz",
    "loibaihat.mobi",
];

/// Fold Vietnamese and common Latin diacritics into ASCII lowercase.
fn fold_diacritics_lower(input: &str) -> String {
    let lower = input.to_lowercase();
    if lower.is_ascii() {
        return lower;
    }
    let mut out = String::with_capacity(lower.len());
    for ch in lower.chars() {
        if ('\u{0300}'..='\u{036f}').contains(&ch) {
            continue;
        }
        let mapped = match ch {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
            | 'ẩ' | 'ẫ' | 'ậ' | 'ä' | 'å' | 'ā' => 'a',
            'đ' => 'd',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'ë' | 'ē' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'î' | 'ï' | 'ī' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
            | 'ở' | 'ỡ' | 'ợ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'ü' | 'ū' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' | 'ÿ' => 'y',
            'ñ' => 'n',
            'ç' => 'c',
            'ß' => 's',
            other => other,
        };
        out.push(mapped);
    }
    out
}

fn compact_alnum(input: &str) -> String {
    fold_diacritics_lower(input)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn strip_channel_suffixes(raw_artist: &str) -> String {
    let trimmed = raw_artist.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut s = trimmed.to_string();
    // Strip space-separated trailing channel labels first.
    let word_suffixes = [
        "official channel",
        "official music",
        "official",
        "vevo",
        "topic",
        "music",
        "channel",
        "singer",
        "records",
        "entertainment",
        "tv",
    ];
    loop {
        let lower = s.trim().to_lowercase();
        let mut changed = false;
        for suf in word_suffixes {
            let pattern = format!(" {suf}");
            if lower.ends_with(&pattern) && s.trim().len() > pattern.len() + 1 {
                let keep = s.trim().chars().count() - pattern.chars().count();
                s = s.trim().chars().take(keep).collect::<String>().trim().to_string();
                changed = true;
                break;
            }
            if lower.ends_with(&format!("-{suf}")) && s.trim().len() > suf.len() + 2 {
                let keep = s.trim().chars().count() - (suf.len() + 1);
                s = s.trim().chars().take(keep).collect::<String>().trim().to_string();
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    // Strip handle-concatenated suffixes (`GarethGatesOfficial`, `ronankeatingofficial`).
    let compact_suffixes = [
        "officialchannel",
        "officialmusic",
        "official",
        "vevo",
        "topic",
        "records",
        "entertainment",
        "channel",
        "singer",
        "music",
    ];
    let lower_no_space = s.to_lowercase();
    if !s.contains(' ') {
        for suf in compact_suffixes {
            if lower_no_space.ends_with(suf) && s.chars().count() > suf.len() + 3 {
                let keep = s.chars().count() - suf.len();
                s = s.chars().take(keep).collect();
                break;
            }
        }
    }
    s.trim().to_string()
}

fn is_aggregator_channel(artist: &str) -> bool {
    let compact = compact_alnum(artist);
    if compact.is_empty() {
        return false;
    }
    AGGREGATOR_CHANNELS.contains(&compact.as_str())
}

fn is_unknown_artist(artist: &str) -> bool {
    let lower = artist.trim().to_lowercase();
    lower.is_empty()
        || lower == "unknown artist"
        || lower == "unknown"
        || lower == "various artists"
        || lower == "va"
}

fn artists_compact_match(a: &str, b: &str) -> bool {
    let ca = compact_alnum(&strip_channel_suffixes(a));
    let cb = compact_alnum(&strip_channel_suffixes(b));
    if ca.is_empty() || cb.is_empty() {
        return false;
    }
    if ca == cb {
        return true;
    }
    let min_len = ca.len().min(cb.len());
    min_len >= 4 && (ca.contains(&cb) || cb.contains(&ca))
}

fn is_pure_noise_tag(raw: &str) -> bool {
    let folded = fold_diacritics_lower(raw.trim());
    let cleaned: String = folded
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return true;
    }
    // Year-only tag like "2022" or "1999"
    if cleaned.len() == 4 && cleaned.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    const EXACT_NOISE: &[&str] = &[
        "mv",
        "hd",
        "4k",
        "hq",
        "audio",
        "video",
        "lyrics",
        "lyric",
        "lyric video",
        "lyrics video",
        "official",
        "official mv",
        "official video",
        "official hd video",
        "official 4k video",
        "official music video",
        "official audio",
        "official lyric video",
        "official lyrics",
        "music video",
        "visualizer",
        "full album",
        "complete album",
        "radio edit",
        "edit",
        "extended",
        "extended mix",
        "mix",
        "remix",
        "live",
        "acoustic",
        "instrumental",
        "karaoke",
        "cover",
        "slowed",
        "sped up",
        "nightcore",
        "remastered",
        "remaster",
        "explicit",
        "clean",
        "version",
        "original",
        "original mix",
        "soundtrack",
        "ost",
        "netflix",
        "sony animation",
        "sony pictures animation",
    ];
    if EXACT_NOISE.contains(&cleaned.as_str()) {
        return true;
    }
    const NOISE_PREFIXES: &[&str] = &[
        "official ",
        "lyric video",
        "lyrics ",
        "full album",
        "soundtrack from",
        "from the netflix",
        "ft ",
        "feat ",
        "featuring ",
        "prod ",
        "prod by ",
        "remastered ",
    ];
    if NOISE_PREFIXES.iter().any(|p| cleaned.starts_with(p)) {
        return true;
    }
    const NOISE_CONTAINS: &[&str] = &[
        "official video",
        "official mv",
        "official audio",
        "music video",
        "lyric video",
        "soundtrack from",
        "full album",
        "netflix film",
        "hd video",
        "4k video",
        "remastered",
        "visualizer",
        "karaoke",
        "instrumental",
    ];
    NOISE_CONTAINS.iter().any(|p| cleaned.contains(p))
}

fn strip_smart_quotes(s: &str) -> String {
    s.replace(['“', '”', '"', '「', '」'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Process parenthetical `(...)`, `[...]`, and `【...】` groups:
/// drops noise groups (`Official Video`, `Lyrics`, `HD`, `Full Album 2022`, `【MV】`, etc.)
/// while optionally keeping genuine subtitles (`(Stupid Mistake)`).
fn strip_parentheticals(input: &str, keep_subtitles: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '(' || ch == '[' || ch == '【' {
            let close = match ch {
                '(' => ')',
                '[' => ']',
                _ => '】',
            };
            let mut j = i + 1;
            let mut depth = 1usize;
            while j < chars.len() && depth > 0 {
                if chars[j] == ch {
                    depth += 1;
                } else if chars[j] == close {
                    depth -= 1;
                }
                j += 1;
            }
            if depth == 0 {
                let inner: String = chars[i + 1..j - 1].iter().collect();
                let inner_trim = inner.trim();
                let inner_lower = fold_diacritics_lower(inner_trim);
                let drop = !keep_subtitles
                    || inner_trim.is_empty()
                    || is_pure_noise_tag(inner_trim)
                    || [
                        "cover",
                        "lyrics",
                        "official",
                        "video",
                        "audio",
                        "album",
                        "soundtrack",
                        "netflix",
                        "ft.",
                        "feat.",
                        "remix",
                        "acoustic",
                        "club mix",
                        "radio edit",
                    ]
                    .iter()
                    .any(|kw| inner_lower.contains(kw))
                    || inner_lower.starts_with("live ")
                    || inner_lower == "live";
                if !drop {
                    if !out.ends_with(' ') && !out.is_empty() {
                        out.push(' ');
                    }
                    out.push(ch);
                    out.push_str(inner_trim);
                    out.push(close);
                }
                i = j;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_feat_and_trailing_noise(input: &str) -> String {
    let separators = [" / ", "「", "【", " ft.", " ft ", " feat.", " feat ", " featuring "];
    let s = truncate_at_first_marker(input, &separators);
    let trailing_markers = [
        " remix",
        " audio",
        " lyrics",
        " lyric",
        " video",
        " official",
        " mv",
        " mp3",
        " 320kbps",
        " lossless",
    ];
    let s = truncate_at_first_marker(&s, &trailing_markers);
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '|' | '–' | '—'))
        .to_string()
}

fn find_dash_separator(s: &str) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for sep in [" - ", " – ", " — "] {
        if let Some(pos) = s.find(sep) {
            if pos > 0 && best.is_none_or(|(bp, _)| pos < bp) {
                best = Some((pos, sep.len()));
            }
        }
    }
    best
}

fn push_unique_nonempty(vec: &mut Vec<String>, item: String) {
    let trimmed = item.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let key = compact_alnum(&trimmed);
    if key.is_empty() {
        return;
    }
    if !vec.iter().any(|existing| compact_alnum(existing) == key) {
        vec.push(trimmed);
    }
}

fn push_unique_title_variant(vec: &mut Vec<String>, item: String) {
    let trimmed = item.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let key = fold_diacritics_lower(&trimmed)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !vec.iter().any(|existing| {
        fold_diacritics_lower(existing)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            == key
    }) {
        vec.push(trimmed);
    }
}

/// Extract quoted song title if surrounded by `“...”` or `"..."` (e.g. `“Takedown” KPop Demon Hunters`).
fn extract_quoted_title(raw: &str) -> Option<String> {
    for (open, close) in [('“', '”'), ('"', '"')] {
        if let Some(start) = raw.find(open) {
            let after = &raw[start + open.len_utf8()..];
            if let Some(end) = after.find(close) {
                let inner = after[..end].trim();
                if inner.len() >= 2 && inner.split_whitespace().count() <= 8 {
                    return Some(inner.to_string());
                }
            }
        }
    }
    None
}

/// Parse YouTube or local track metadata into clean title variants, candidate artists,
/// variant flags, and non-single detection (`Full Album`, `1 hour`, `> 12 min`).
pub fn parse_track_metadata(title: &str, artist: &str, duration: Option<f64>) -> ParsedLyricsQuery {
    let raw_title_trim = title.trim().to_string();
    let raw_artist_trim = artist.trim().to_string();
    let folded_full = fold_diacritics_lower(&raw_title_trim);

    let raw_title_has_variant: Vec<String> = VARIANT_KEYWORDS
        .iter()
        .filter(|kw| folded_full.contains(**kw))
        .map(|kw| (*kw).to_string())
        .collect();

    let is_non_single = NON_SINGLE_KEYWORDS.iter().any(|kw| folded_full.contains(kw))
        || duration.is_some_and(|d| d > 720.0);

    let raw_artist_usable = !is_unknown_artist(&raw_artist_trim) && !is_aggregator_channel(&raw_artist_trim);
    let stripped_channel_artist = if raw_artist_usable {
        strip_channel_suffixes(&raw_artist_trim)
    } else {
        String::new()
    };

    let mut artist_candidates: Vec<String> = Vec::new();
    let mut song_segment = raw_title_trim.clone();
    let mut quoted_title_hint: Option<String> = None;

    // Step 1: Pipe-delimited titles (`||`, `|`, `｜`)
    if raw_title_trim.contains('|') || raw_title_trim.contains('｜') {
        let normalized_pipes = raw_title_trim.replace("||", "|").replace('｜', "|");
        let segments: Vec<String> = normalized_pipes
            .split('|')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let mut remaining: Vec<String> = Vec::new();
        let mut cover_artists: Vec<String> = Vec::new();
        for seg in segments {
            let seg_lower = fold_diacritics_lower(&seg);
            if is_pure_noise_tag(&seg) {
                continue;
            }
            if seg_lower.ends_with(" cover") {
                let maybe_artist = seg
                    .chars()
                    .take(seg.chars().count().saturating_sub(" cover".len()))
                    .collect::<String>()
                    .trim()
                    .to_string();
                if !maybe_artist.is_empty() {
                    push_unique_nonempty(&mut cover_artists, maybe_artist);
                }
                continue;
            }
            if raw_artist_usable && artists_compact_match(&seg, &raw_artist_trim) {
                push_unique_nonempty(&mut artist_candidates, seg);
                continue;
            }
            remaining.push(seg);
        }

        if remaining.len() >= 2 {
            // e.g. `["KHÔNG MÔN ĐĂNG HỘ ĐỐI REMIX", "Nguyên Vĩ"]` or `["“Takedown” KPop Demon Hunters", "HUNTR/X"]`
            song_segment = remaining[0].clone();
            quoted_title_hint = extract_quoted_title(&song_segment);
            for extra in remaining.into_iter().skip(1) {
                if extra.split_whitespace().count() <= 4 && !is_pure_noise_tag(&extra) {
                    push_unique_nonempty(&mut artist_candidates, extra);
                }
            }
        } else if let Some(only) = remaining.into_iter().next() {
            song_segment = only;
            quoted_title_hint = extract_quoted_title(&song_segment);
        }
        for ca in cover_artists {
            push_unique_nonempty(&mut artist_candidates, ca);
        }
    } else if let Some((dash_pos, sep_len)) = find_dash_separator(&raw_title_trim) {
        // Step 2: Dash-delimited titles (`Artist - Song` vs `Song - Radio Edit`)
        let left = raw_title_trim[..dash_pos].trim();
        let right = raw_title_trim[dash_pos + sep_len..].trim();
        let right_core_check = strip_feat_and_trailing_noise(&strip_parentheticals(right, false));
        let right_is_noise = right_core_check.is_empty()
            || (is_pure_noise_tag(&right_core_check) && right_core_check.split_whitespace().count() <= 4);
        let left_matches_artist =
            raw_artist_usable && artists_compact_match(left, &raw_artist_trim);
        let right_matches_artist =
            raw_artist_usable && artists_compact_match(right, &raw_artist_trim);
        let left_word_count = left.split_whitespace().count();
        let unknown_or_agg =
            is_unknown_artist(&raw_artist_trim) || is_aggregator_channel(&raw_artist_trim);

        let take_left_as_artist = !right_is_noise
            && !right.is_empty()
            && (left_matches_artist
                || unknown_or_agg
                || (left_word_count <= 5 && !right_matches_artist));
        if take_left_as_artist {
            push_unique_nonempty(&mut artist_candidates, left.to_string());
            song_segment = right.to_string();
        } else if right_matches_artist && !left.is_empty() {
            push_unique_nonempty(&mut artist_candidates, right.to_string());
            song_segment = left.to_string();
        } else {
            song_segment = left.to_string();
        }
    } else {
        quoted_title_hint = extract_quoted_title(&song_segment);
    }

    // Add usable channel/tag artist as fallback candidate if not an aggregator.
    if raw_artist_usable && !stripped_channel_artist.is_empty() {
        push_unique_nonempty(&mut artist_candidates, stripped_channel_artist);
    }

    // Step 3: Clean song segment & build title variants (keep subtitle variant + core variant).
    let unquoted = strip_smart_quotes(&song_segment);
    let with_subtitles = strip_feat_and_trailing_noise(&strip_parentheticals(&unquoted, true));
    let core_only = strip_feat_and_trailing_noise(&strip_parentheticals(&unquoted, false));

    let mut title_variants = Vec::new();
    push_unique_title_variant(&mut title_variants, with_subtitles);
    push_unique_title_variant(&mut title_variants, core_only);
    if let Some(hint) = quoted_title_hint {
        push_unique_title_variant(&mut title_variants, hint);
    }
    if title_variants.is_empty() {
        push_unique_title_variant(&mut title_variants, raw_title_trim.clone());
    }

    let primary_title = title_variants
        .first()
        .cloned()
        .unwrap_or_else(|| raw_title_trim.clone());
    let effective_artist = artist_candidates.first().cloned().unwrap_or_default();

    ParsedLyricsQuery {
        raw_title: raw_title_trim,
        raw_artist: raw_artist_trim,
        primary_title,
        title_variants,
        artist_candidates,
        effective_artist,
        raw_title_has_variant,
        is_non_single,
    }
}

/// Improved title cleaning returning the primary cleaned title from [`parse_track_metadata`].
pub fn clean_title_smart(title: &str, artist: &str) -> String {
    parse_track_metadata(title, artist, None).primary_title
}

fn lyrics_tokens(input: &str) -> Vec<String> {
    fold_diacritics_lower(input)
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .filter(|w| {
            !matches!(
                *w,
                "official" | "music" | "video" | "lyric" | "lyrics" | "mv" | "hd" | "4k"
            )
        })
        .map(String::from)
        .collect()
}

fn token_overlap_metrics(query_toks: &[String], cand_toks: &[String]) -> (f64, f64, bool) {
    if query_toks.is_empty() || cand_toks.is_empty() {
        return (0.0, 0.0, false);
    }
    let mut inter = 0usize;
    let mut unique_q: Vec<&String> = Vec::new();
    for q in query_toks {
        if !unique_q.contains(&q) {
            unique_q.push(q);
        }
    }
    for q in &unique_q {
        if cand_toks.contains(q) {
            inter += 1;
        }
    }
    let mut unique_c_len = 0usize;
    let mut seen_c: Vec<&String> = Vec::new();
    for c in cand_toks {
        if !seen_c.contains(&c) {
            seen_c.push(c);
            unique_c_len += 1;
        }
    }
    let recall = (inter as f64) / (unique_q.len().max(1) as f64);
    let union = (unique_q.len() + unique_c_len).saturating_sub(inter).max(1);
    let jaccard = (inter as f64) / (union as f64);
    let exact = unique_q.len() == unique_c_len && inter == unique_q.len();
    (jaccard, recall, exact)
}

fn artist_similarity(cand_artist: &str, artist_candidates: &[String]) -> f64 {
    if artist_candidates.is_empty() {
        return 0.7;
    }
    let cand_toks = lyrics_tokens(cand_artist);
    let cand_compact = compact_alnum(cand_artist);
    let mut best = 0.0f64;
    for a in artist_candidates {
        let a_compact = compact_alnum(&strip_channel_suffixes(a));
        if !a_compact.is_empty() && !cand_compact.is_empty() {
            if a_compact == cand_compact {
                return 1.0;
            }
            if a_compact.len() >= 4
                && cand_compact.len() >= 4
                && (cand_compact.contains(&a_compact) || a_compact.contains(&cand_compact))
            {
                best = best.max(0.85);
            }
        }
        let a_toks = lyrics_tokens(a);
        let (jac, rec, _) = token_overlap_metrics(&a_toks, &cand_toks);
        best = best.max(jac.max(rec * 0.9));
    }
    best
}

/// Hard fail-closed verification gate for LRCLIB candidates.
/// Returns `Some(score)` when the candidate genuinely matches the parsed track,
/// or `None` when it must be rejected.
pub fn verify_lyrics_candidate(
    candidate: &LrcCandidate,
    query: &ParsedLyricsQuery,
    duration: Option<f64>,
) -> Option<f64> {
    if !candidate.has_synced && !candidate.has_plain {
        return None;
    }

    let cand_core = strip_parentheticals(&strip_smart_quotes(&candidate.track_name), false);
    let cand_full = strip_parentheticals(&strip_smart_quotes(&candidate.track_name), true);
    let cand_core_toks = lyrics_tokens(&cand_core);
    let cand_full_toks = lyrics_tokens(&cand_full);

    // Gate 1: Mandatory title match against at least one cleaned title variant.
    let mut best_jaccard = 0.0f64;
    let mut best_recall = 0.0f64;
    let mut best_exact = false;
    let mut title_ok = false;

    for variant in &query.title_variants {
        let v_toks = lyrics_tokens(variant);
        if v_toks.is_empty() {
            continue;
        }
        for c_toks in [&cand_core_toks, &cand_full_toks] {
            let (jac, rec, exact) = token_overlap_metrics(&v_toks, c_toks);
            let ok = if v_toks.len() == 1 {
                exact || (jac >= 0.50 && c_toks.contains(&v_toks[0]))
            } else {
                rec >= 0.60 || jac >= 0.45
            };
            if ok {
                title_ok = true;
            }
            if jac > best_jaccard || (jac == best_jaccard && rec > best_recall) {
                best_jaccard = jac;
                best_recall = rec;
                best_exact = exact;
            } else if exact {
                best_exact = true;
            }
        }
    }
    if !title_ok {
        return None;
    }

    let best_artist_sim = artist_similarity(&candidate.artist_name, &query.artist_candidates);

    // Gate 2: Reject swapped LRCLIB records (`trackName == artist`, `artistName != artist`),
    // e.g. ID 16354769 (`trackName: "gareth gates"`, `artistName: "with you all the time"`).
    if !query.effective_artist.is_empty() {
        let cand_title_vs_artist = artist_similarity(&candidate.track_name, &query.artist_candidates);
        if cand_title_vs_artist >= 0.70 && best_artist_sim < 0.25 {
            return None;
        }
    }

    // Gate 3: Artist gate (allow unknown artist only if title is nearly exact AND duration <= 4s).
    let dur_diff_opt = match duration {
        Some(local_d) if local_d > 10.0 && candidate.duration > 10.0 => {
            Some(((candidate.duration - local_d).abs(), local_d))
        }
        _ => None,
    };
    if !query.artist_candidates.is_empty() && best_artist_sim < 0.25 {
        let close_exact = best_jaccard >= 0.85 && dur_diff_opt.is_some_and(|(diff, _)| diff <= 4.0);
        if !close_exact {
            return None;
        }
    }

    // Gate 4: Duration gate.
    let duration_bonus = if let Some((diff, local_d)) = dur_diff_opt {
        if diff > 35.0 && (diff / local_d) > 0.25 {
            return None;
        }
        if diff <= 2.5 {
            2.5
        } else if diff <= 6.0 {
            1.8
        } else if diff <= 12.0 {
            0.9
        } else if diff <= 25.0 {
            0.0
        } else {
            -1.2
        }
    } else {
        0.0
    };

    // Gate 5: Version mismatch gate.
    let cand_lower = fold_diacritics_lower(&format!("{} {}", candidate.track_name, candidate.album_name));
    for hard in HARD_REJECT_VARIANTS {
        if cand_lower.contains(hard) && !query.raw_title_has_variant.iter().any(|v| v == hard) {
            return None;
        }
    }
    let mut version_adj = 0.0f64;
    for soft in ["remix", "live", "acoustic"] {
        if cand_lower.contains(soft) && !query.raw_title_has_variant.iter().any(|v| v == soft) {
            version_adj -= 3.0;
        }
    }

    let synced_bonus = if candidate.has_synced { 1.1 } else { 0.2 };
    let exact_bonus = if best_exact { 0.6 } else { 0.0 };
    let best_title_sim = (0.65 * best_jaccard + 0.35 * best_recall).min(1.0);

    Some(4.0 * best_title_sim + 2.2 * best_artist_sim + duration_bonus + synced_bonus + exact_bonus + version_adj)
}

/// Return `input` truncated just before the earliest case-insensitive match of
/// any marker.
///
/// Offsets are computed against `input` itself. The previous version searched a
/// `to_lowercase()` copy and then sliced the original with those byte offsets;
/// lowercasing can change byte length (the Turkish dotted capital I becomes two
/// chars), so the slice could land mid-codepoint and panic.
fn truncate_at_first_marker(input: &str, markers: &[&str]) -> String {
    let lower_markers: Vec<String> = markers.iter().map(|m| m.to_lowercase()).collect();
    let mut cut = input.len();

    for (byte_idx, _) in input.char_indices() {
        if byte_idx == 0 || byte_idx >= cut {
            continue;
        }
        let rest = &input[byte_idx..];
        for marker in &lower_markers {
            let marker_chars = marker.chars().count();
            let prefix: String = rest.chars().take(marker_chars).collect();
            if prefix.chars().count() == marker_chars && prefix.to_lowercase() == *marker {
                cut = byte_idx;
                break;
            }
        }
    }

    input[..cut].trim().to_string()
}

// ── LRCLIB API helpers (blocking, used by agent tools) ─────────────────

const LRCLIB_USER_AGENT: &str = "OmniSpotify/0.1.0 (https://github.com/omni-spotify)";

/// Search lrclib for lyrics candidates. Returns full metadata list.
pub fn search_lyrics_candidates(query: &str) -> Result<Vec<LrcCandidate>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!(
        "https://lrclib.net/api/search?q={}",
        urlencoding::encode(query)
    );

    let res = client
        .get(&url)
        .header("User-Agent", LRCLIB_USER_AGENT)
        .send()
        .map_err(|e| e.to_string())?;

    if !res.status().is_success() {
        return Ok(vec![]);
    }

    let results: Vec<Value> = res.json().map_err(|e| e.to_string())?;
    let candidates: Vec<LrcCandidate> = results
        .iter()
        .filter_map(LrcCandidate::from_value)
        .filter(|c| c.has_synced || c.has_plain)
        .take(10)
        .collect();

    Ok(candidates)
}

/// Fetch full lyrics content by lrclib ID.
pub fn fetch_lyrics_by_id(id: i64) -> Result<Option<Value>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!("https://lrclib.net/api/get/{}", id);
    let res = client
        .get(&url)
        .header("User-Agent", LRCLIB_USER_AGENT)
        .send()
        .map_err(|e| e.to_string())?;

    if !res.status().is_success() {
        return Ok(None);
    }

    let lyrics: Value = res.json().map_err(|e| e.to_string())?;
    if lyrics
        .get("syncedLyrics")
        .and_then(|v| v.as_str())
        .is_some()
        || lyrics.get("plainLyrics").and_then(|v| v.as_str()).is_some()
    {
        Ok(Some(lyrics))
    } else {
        Ok(None)
    }
}

/// Use LLM to pick the best lyrics candidate given local track metadata.
/// Returns the candidate ID or None.
pub fn ai_pick_lyrics(
    candidates: &[LrcCandidate],
    local_title: &str,
    local_artist: &str,
    local_duration: f64,
    model: &str,
    api_base_url: &str,
    api_key: &str,
) -> Result<Option<i64>, String> {
    if candidates.is_empty() {
        return Ok(None);
    }
    let parsed_query = parse_track_metadata(local_title, local_artist, Some(local_duration));
    let verified: Vec<(LrcCandidate, f64)> = candidates
        .iter()
        .filter_map(|c| {
            verify_lyrics_candidate(c, &parsed_query, Some(local_duration)).map(|s| (c.clone(), s))
        })
        .collect();
    if verified.is_empty() {
        return Ok(None);
    }
    // Single candidate is only accepted after passing verify_lyrics_candidate.
    if verified.len() == 1 {
        return Ok(Some(verified[0].0.id));
    }
    let verified_candidates: Vec<LrcCandidate> = verified.iter().map(|(c, _)| c.clone()).collect();
    let best_verified_id = verified
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(c, _)| c.id);

    // Fast Path: System-1 Decision Model (`OmniS1Backend` / calibrated estimator)
    // Evaluates verified candidates in a single forward pass with calibrated probabilities and entropy confidence.
    let active_s1 = crate::app_settings::cached_active_s1_backend();
    let sys1 = crate::system_one::pick_best_lyrics_candidate_with_backend(
        &verified_candidates,
        &parsed_query.primary_title,
        &parsed_query.effective_artist,
        local_duration,
        active_s1.as_deref(),
        None,
    );
    if sys1.valid_match_probability >= 0.68 && sys1.choice_confidence >= 0.35 {
        if let Some(picked_id) = sys1.picked_id {
            if verified_candidates.iter().any(|c| c.id == picked_id) {
                log::info!(
                    "System-1 lyrics picker selected verified candidate {} (conf={:.3}, valid_prob={:.3}, backend={})",
                    picked_id,
                    sys1.choice_confidence,
                    sys1.valid_match_probability,
                    sys1.backend
                );
                return Ok(Some(picked_id));
            }
        }
    }
    let candidates = verified_candidates.as_slice();

    let mut list = String::new();
    for (i, c) in candidates.iter().enumerate() {
        let dur_min = (c.duration as u32) / 60;
        let dur_sec = (c.duration as u32) % 60;
        list.push_str(&format!(
            "{}. ID:{} | \"{}\" — {} | album: {} | dur: {}:{:02} ({}s) | synced: {} | plain: {}\n",
            i + 1,
            c.id,
            c.track_name,
            c.artist_name,
            if c.album_name.is_empty() {
                "(none)"
            } else {
                &c.album_name
            },
            dur_min,
            dur_sec,
            c.duration,
            if c.has_synced { "yes" } else { "no" },
            if c.has_plain { "yes" } else { "no" },
        ));
    }

    let local_min = (local_duration as u32) / 60;
    let local_sec = (local_duration as u32) % 60;

    let prompt = format!(
        r#"You are a lyrics matching expert. Given a local track's metadata and a list of lyrics candidates from LRCLIB, pick the BEST match.

Local track:
  title: "{}"
  artist: "{}"
  duration: {}:{:02} ({:.0}s)

Candidates:
{}
Rules:
1. Duration must be within ±15s of the local track. Strong preference for ±5s.
2. Prefer synced lyrics over plain lyrics.
3. Ignore remix/live/acoustic versions UNLESS the local track title also contains those words.
4. Artist name match is important but flexible (e.g. "DJ Snake" matches "DJ Snake ft. Justin Bieber").
5. If no candidate is acceptable, return "none".

Return ONLY the candidate ID number (e.g. "12345"), or "none". No explanation."#,
        local_title, local_artist, local_min, local_sec, local_duration, list
    );

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;

    let base = api_base_url.trim().trim_end_matches('/');
    let is_ollama_cloud = crate::llm_client::is_ollama_cloud_url(base);
    let is_openai_compat = model.starts_with("openai/") || is_ollama_cloud;

    let url = if is_openai_compat {
        crate::llm_client::normalize_openai_chat_completions_url(base)
    } else {
        format!(
            "{}/api/chat",
            if base.is_empty() {
                "http://127.0.0.1:11434"
            } else {
                base
            }
        )
    };

    let actual_model = if let Some(stripped) = model.strip_prefix("ollama/") {
        stripped
    } else if let Some(stripped) = model.strip_prefix("openai/") {
        stripped
    } else {
        model
    };

    let req_body = if is_openai_compat {
        serde_json::json!({
            "model": actual_model,
            "messages": [
                { "role": "system", "content": "You are a precise lyrics matching assistant. Respond with only an ID number or 'none'." },
                { "role": "user", "content": prompt }
            ],
            "stream": false,
            "temperature": 0.0
        })
    } else {
        serde_json::json!({
            "model": actual_model,
            "messages": [
                { "role": "system", "content": "You are a precise lyrics matching assistant. Respond with only an ID number or 'none'." },
                { "role": "user", "content": prompt }
            ],
            "stream": false,
            "options": { "temperature": 0.0 }
        })
    };

    let mut req_builder = client.post(&url).json(&req_body);
    if !api_key.trim().is_empty() {
        req_builder = req_builder.bearer_auth(api_key.trim());
    }

    let res = req_builder.send().map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        // LLM unavailable → fall back to highest-scoring verified System-1 / gate candidate
        log::warn!("AI lyrics picker unavailable, falling back to verified System-1 candidate");
        return Ok(sys1.picked_id.or(best_verified_id));
    }

    let raw_body = res.text().map_err(|e| e.to_string())?;
    let response_text = match crate::llm_client::parse_response_body(&raw_body) {
        Ok((_, content)) => content.trim().to_string(),
        Err(e) => {
            log::warn!("AI lyrics picker returned an unparseable body: {}", e);
            return Ok(sys1.picked_id.or(best_verified_id));
        }
    };
    if response_text.is_empty() {
        return Ok(sys1.picked_id.or(best_verified_id));
    }

    if response_text.to_lowercase() == "none" {
        return Ok(None);
    }

    // Parse ID from response (might contain extra text, extract first number)
    let id: Option<i64> = response_text.split_whitespace().find_map(|word| {
        word.trim_matches(|c: char| !c.is_ascii_digit())
            .parse()
            .ok()
    });

    // Verify the ID exists in our candidates
    if let Some(picked_id) = id {
        if candidates.iter().any(|c| c.id == picked_id) {
            return Ok(Some(picked_id));
        }
    }

    // If AI returned garbage, fall back to verified System-1 / gate candidate
    Ok(sys1.picked_id.or(best_verified_id))
}

/// Simple heuristic: pick candidate with synced lyrics + closest duration.
/// Filters out remix/live/acoustic unless title contains those words.
#[cfg_attr(not(test), allow(dead_code))]
fn heuristic_pick(
    candidates: &[LrcCandidate],
    local_title: &str,
    local_duration: f64,
) -> Option<i64> {
    let lower_title = local_title.to_lowercase();
    let is_remix = lower_title.contains("remix");
    let is_live = lower_title.contains("live");
    let is_acoustic = lower_title.contains("acoustic");

    let mut best: Option<(i64, f64, bool)> = None; // (id, dur_diff, has_synced)

    for c in candidates {
        let c_lower = c.track_name.to_lowercase();
        // Skip remix/live/acoustic if local isn't
        if !is_remix && c_lower.contains("remix") {
            continue;
        }
        if !is_live && c_lower.contains("live") {
            continue;
        }
        if !is_acoustic && c_lower.contains("acoustic") {
            continue;
        }

        let dur_diff = (c.duration - local_duration).abs();
        if dur_diff > 60.0 {
            continue;
        } // allow up to 60s for music videos

        let dominated = best.is_some_and(|(_, bd, bs)| {
            // Current best is better if: same synced status but closer duration,
            // or has synced while candidate doesn't
            if c.has_synced && !bs {
                false
            }
            // candidate is better (has synced)
            else if !c.has_synced && bs {
                true
            }
            // best is better (has synced)
            else {
                dur_diff >= bd
            } // same type, compare duration
        });

        if !dominated {
            best = Some((c.id, dur_diff, c.has_synced));
        }
    }

    best.map(|(id, _, _)| id)
}

// ── Local Sidecar .lrc Reader & Parser (Read-only!) ─────────────────────

pub fn read_sidecar_lrc(raw_path: &str) -> Option<String> {
    if raw_path.trim().is_empty() {
        return None;
    }
    if raw_path.starts_with("yt:") || raw_path.starts_with("http://") || raw_path.starts_with("https://") {
        return None;
    }

    let mut cleaned = raw_path.trim().to_string();
    for prefix in &[
        "asset://localhost",
        "http://asset.localhost",
        "omni://localhost",
        "http://omni.localhost",
    ] {
        if cleaned.starts_with(prefix) {
            cleaned = cleaned.replace(prefix, "");
            break;
        }
    }
    cleaned = urlencoding::decode(&cleaned)
        .unwrap_or(std::borrow::Cow::Borrowed(&cleaned))
        .into_owned();

    #[cfg(target_os = "windows")]
    if cleaned.starts_with('/') && cleaned.chars().nth(2) == Some(':') {
        cleaned = cleaned[1..].to_string();
    }

    let path = std::path::Path::new(&cleaned);
    let lrc_path = path.with_extension("lrc");
    let target = if lrc_path.is_file() {
        Some(lrc_path)
    } else {
        let lrc_upper = path.with_extension("LRC");
        if lrc_upper.is_file() {
            Some(lrc_upper)
        } else {
            None
        }
    };

    if let Some(p) = target {
        if let Ok(content) = std::fs::read_to_string(&p) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn parse_lrc_content(content: &str) -> (Option<String>, Option<String>) {
    let has_synced = content.lines().any(|line| {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(colon) = rest.find(':') {
                if colon >= 1 && rest[..colon].chars().all(|c| c.is_ascii_digit()) {
                    if let Some(bracket) = rest[colon + 1..].find(']') {
                        let sec = &rest[colon + 1..colon + 1 + bracket];
                        return sec.chars().all(|c| c.is_ascii_digit() || c == '.');
                    }
                }
            }
        }
        false
    });

    if has_synced {
        let plain_lines: Vec<&str> = content
            .lines()
            .map(|l| {
                let mut s = l.trim();
                while let Some(start) = s.find('[') {
                    if let Some(end) = s[start..].find(']') {
                        s = s[start + end + 1..].trim();
                    } else {
                        break;
                    }
                }
                s
            })
            .filter(|s| !s.is_empty())
            .collect();
        let plain = if plain_lines.is_empty() {
            None
        } else {
            Some(plain_lines.join("\n"))
        };
        (Some(content.to_string()), plain)
    } else {
        (None, Some(content.to_string()))
    }
}

// ── Tier 4: Web Lyrics Fallback (lyrics.ovh + allowlisted lyrics sites) ──

pub fn parse_lyrics_ovh_body(raw_body: &str) -> Option<String> {
    let val: Value = serde_json::from_str(raw_body).ok()?;
    let raw = val.get("lyrics").and_then(Value::as_str)?;
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lower = normalized.to_lowercase();
    if lower.contains("<html") || lower.contains("<!doctype") || lower.contains("<script") {
        return None;
    }
    let mut lines: Vec<&str> = normalized.lines().collect();
    if let Some(first) = lines.first() {
        let fl = first.trim().to_lowercase();
        if fl.starts_with("paroles de la chanson ") {
            lines.remove(0);
        }
    }
    let cleaned = lines.join("\n").trim().to_string();
    let non_empty_lines = cleaned.lines().filter(|l| !l.trim().is_empty()).count();
    if cleaned.chars().count() < 40 || non_empty_lines < 3 || cleaned.chars().count() > 20_000 {
        return None;
    }
    Some(cleaned)
}

/// Validate that a web lyrics URL uses HTTPS, has no credentials or custom port,
/// is not an IP literal / loopback, and belongs to `ALLOWED_WEB_LYRICS_HOSTS`.
pub fn is_allowed_web_lyrics_url(raw_url: &str) -> Option<reqwest::Url> {
    let parsed = reqwest::Url::parse(raw_url.trim()).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    if !ALLOWED_WEB_LYRICS_HOSTS.contains(&host.as_str()) {
        return None;
    }
    Some(parsed)
}

/// Extract allowlisted HTTPS lyrics page URLs from DuckDuckGo HTML search output.
pub fn extract_ddg_allowlisted_lyrics_urls(html: &str, max_urls: usize) -> Vec<String> {
    lazy_static::lazy_static! {
        static ref DDG_HREF_RE: regex::Regex = regex::Regex::new(
            r#"(?is)<a[^>]*class="[^"]*\bresult__a\b[^"]*"[^>]*href="([^"]+)""#
        ).unwrap();
    }
    let mut out = Vec::new();
    for cap in DDG_HREF_RE.captures_iter(html) {
        if out.len() >= max_urls {
            break;
        }
        let raw_href = cap
            .get(1)
            .map(|m| m.as_str().replace("&amp;", "&"))
            .unwrap_or_default();
        let target = if let Some(idx) = raw_href.find("uddg=") {
            let enc = raw_href[idx + 5..]
                .split('&')
                .next()
                .unwrap_or("");
            urlencoding::decode(enc)
                .map(|c| c.into_owned())
                .unwrap_or_default()
        } else {
            raw_href
        };
        if let Some(valid) = is_allowed_web_lyrics_url(&target) {
            let s = valid.to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

fn html_fragment_to_lines(fragment: &str) -> String {
    lazy_static::lazy_static! {
        static ref SCRIPT_STYLE_RE: regex::Regex =
            regex::Regex::new(r"(?is)<(script|style|noscript)[^>]*>.*?</(script|style|noscript)>")
                .unwrap();
        static ref BR_RE: regex::Regex = regex::Regex::new(r"(?is)<br\s*/?>").unwrap();
        static ref BLOCK_END_RE: regex::Regex =
            regex::Regex::new(r"(?is)</(p|div|li|h[1-6])>").unwrap();
        static ref TAG_RE: regex::Regex = regex::Regex::new(r"(?is)<[^>]+>").unwrap();
    }
    let s = SCRIPT_STYLE_RE.replace_all(fragment, "");
    let s = BR_RE.replace_all(&s, "\n");
    let s = BLOCK_END_RE.replace_all(&s, "\n");
    let s = TAG_RE.replace_all(&s, "");
    let decoded = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    let mut lines: Vec<String> = Vec::new();
    let mut prev_empty = false;
    for raw_line in decoded.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !prev_empty && !lines.is_empty() {
                lines.push(String::new());
                prev_empty = true;
            }
        } else {
            lines.push(trimmed.to_string());
            prev_empty = false;
        }
    }
    lines.join("\n").trim().to_string()
}

/// Verify that a scraped lyrics page `<title>` matches the requested track title & artist.
pub fn verify_lyrics_page_title(page_title: &str, query: &ParsedLyricsQuery) -> bool {
    let cleaned_page = fold_diacritics_lower(
        &crate::agent::strip_html_and_entities(page_title)
            .replace("Lyrics | Genius Lyrics", "")
            .replace("| Genius Lyrics", "")
            .replace(" - AZLyrics.com", "")
            .replace("Lyrics - ", " ")
            .replace("Lời bài hát ", " ")
            .replace("Loi bai hat ", " ")
            .replace(" - NhacCuaTui", "")
            .replace(" - Lyrics.com", ""),
    );
    let page_toks = lyrics_tokens(&cleaned_page);
    if page_toks.is_empty() {
        return false;
    }

    let mut title_ok = false;
    for variant in &query.title_variants {
        let v_toks = lyrics_tokens(variant);
        if v_toks.is_empty() {
            continue;
        }
        let (_, rec, exact) = token_overlap_metrics(&v_toks, &page_toks);
        if exact || rec >= 0.70 {
            title_ok = true;
            break;
        }
    }
    if !title_ok {
        return false;
    }

    if !query.artist_candidates.is_empty() {
        let page_compact = compact_alnum(&cleaned_page);
        let artist_ok = query.artist_candidates.iter().any(|a| {
            let a_comp = compact_alnum(&strip_channel_suffixes(a));
            if a_comp.len() >= 3 && page_compact.contains(&a_comp) {
                return true;
            }
            let a_toks = lyrics_tokens(a);
            let (_, rec, _) = token_overlap_metrics(&a_toks, &page_toks);
            rec >= 0.65
        });
        if !artist_ok {
            return false;
        }
    }
    true
}

/// Extract clean verified plain lyrics from an allowlisted lyrics HTML page.
pub fn extract_web_lyrics_from_html(
    host: &str,
    html: &str,
    query: &ParsedLyricsQuery,
) -> Option<(String, String)> {
    lazy_static::lazy_static! {
        static ref TITLE_RE: regex::Regex =
            regex::Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap();
        static ref GENIUS_RE: regex::Regex = regex::Regex::new(
            r#"(?is)<div[^>]*data-lyrics-container="true"[^>]*>(.*?)</div>"#
        ).unwrap();
        static ref AZ_RE: regex::Regex = regex::Regex::new(
            r#"(?is)<!--\s*Usage of azlyrics\.com content.*?-->(.*?)</div>"#
        ).unwrap();
        static ref LYRICS_COM_RE: regex::Regex = regex::Regex::new(
            r#"(?is)<pre[^>]*id="lyric-body-text"[^>]*>(.*?)</pre>"#
        ).unwrap();
        static ref NCT_RE: regex::Regex = regex::Regex::new(
            r#"(?is)<p[^>]*id="divLyric"[^>]*>(.*?)</p>"#
        ).unwrap();
        static ref LBH_RE: regex::Regex = regex::Regex::new(
            r#"(?is)<div[^>]*class="[^"]*\b(?:lyric|lyrics-content|entry-content)\b[^"]*"[^>]*>(.*?)</div>"#
        ).unwrap();
    }

    let page_title = TITLE_RE
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| crate::agent::strip_html_and_entities(m.as_str()))
        .unwrap_or_default();
    if page_title.is_empty() || !verify_lyrics_page_title(&page_title, query) {
        return None;
    }

    let host_lower = host.to_ascii_lowercase();
    let raw_text = if host_lower.contains("genius.com") {
        let parts: Vec<String> = GENIUS_RE
            .captures_iter(html)
            .filter_map(|c| c.get(1).map(|m| html_fragment_to_lines(m.as_str())))
            .filter(|s| !s.is_empty())
            .collect();
        parts.join("\n\n")
    } else if host_lower.contains("azlyrics.com") {
        AZ_RE
            .captures(html)
            .and_then(|c| c.get(1))
            .map(|m| html_fragment_to_lines(m.as_str()))
            .unwrap_or_default()
    } else if host_lower.contains("lyrics.com") {
        LYRICS_COM_RE
            .captures(html)
            .and_then(|c| c.get(1))
            .map(|m| html_fragment_to_lines(m.as_str()))
            .unwrap_or_default()
    } else if host_lower.contains("nhaccuatui.com") {
        NCT_RE
            .captures(html)
            .and_then(|c| c.get(1))
            .map(|m| html_fragment_to_lines(m.as_str()))
            .unwrap_or_default()
    } else {
        LBH_RE
            .captures(html)
            .and_then(|c| c.get(1))
            .map(|m| html_fragment_to_lines(m.as_str()))
            .unwrap_or_default()
    };

    let cleaned = raw_text.trim().to_string();
    let non_empty_lines = cleaned.lines().filter(|l| !l.trim().is_empty()).count();
    if cleaned.chars().count() < 60 || non_empty_lines < 4 || cleaned.chars().count() >= 15_000 {
        return None;
    }
    Some((page_title, cleaned))
}

async fn try_lyrics_ovh_fallback(
    client: &reqwest::Client,
    parsed: &ParsedLyricsQuery,
) -> Option<Value> {
    let mut pairs = Vec::new();
    let artists: Vec<&str> = parsed
        .artist_candidates
        .iter()
        .take(2)
        .map(String::as_str)
        .collect();
    if artists.is_empty() {
        return None;
    }
    for title_v in parsed.title_variants.iter().take(2) {
        for artist_v in &artists {
            if pairs.len() >= 2 {
                break;
            }
            pairs.push((title_v.as_str(), *artist_v));
        }
    }
    for (title_v, artist_v) in pairs {
        let url = format!(
            "https://api.lyrics.ovh/v1/{}/{}",
            urlencoding::encode(artist_v),
            urlencoding::encode(title_v)
        );
        let Ok(res) = client
            .get(&url)
            .timeout(std::time::Duration::from_secs(5))
            .header("User-Agent", LRCLIB_USER_AGENT)
            .send()
            .await
        else {
            continue;
        };
        if !res.status().is_success() {
            continue;
        }
        let Ok(body) = res.text().await else {
            continue;
        };
        if let Some(plain) = parse_lyrics_ovh_body(&body) {
            return Some(serde_json::json!({
                "id": 0,
                "trackName": title_v,
                "artistName": artist_v,
                "plainLyrics": plain,
                "source": "web_lyrics",
                "matcherVersion": CURRENT_LYRICS_MATCHER_VERSION
            }));
        }
    }
    None
}

async fn search_web_lyrics_verified(
    client: &reqwest::Client,
    parsed: &ParsedLyricsQuery,
) -> Option<Value> {
    let q = if parsed.effective_artist.is_empty() {
        format!("{} lyrics", parsed.primary_title)
    } else {
        format!("{} {} lyrics", parsed.primary_title, parsed.effective_artist)
    };
    let ddg_url = format!("https://html.duckduckgo.com/html/?q={}", urlencoding::encode(&q));
    let browser_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

    let res = client
        .get(&ddg_url)
        .timeout(std::time::Duration::from_secs(5))
        .header("User-Agent", browser_ua)
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let ddg_html = res.text().await.ok()?;
    let urls = extract_ddg_allowlisted_lyrics_urls(&ddg_html, 2);

    let safe_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 2 {
                attempt.stop()
            } else if is_allowed_web_lyrics_url(attempt.url().as_str()).is_some() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .ok()?;

    for raw_url in urls {
        let Some(parsed_url) = is_allowed_web_lyrics_url(&raw_url) else {
            continue;
        };
        let host = parsed_url.host_str().unwrap_or("").to_string();
        let Ok(page_res) = safe_client
            .get(parsed_url)
            .header("User-Agent", browser_ua)
            .send()
            .await
        else {
            continue;
        };
        if !page_res.status().is_success() {
            continue;
        }
        let Ok(page_html) = page_res.text().await else {
            continue;
        };
        if let Some((_page_title, plain)) = extract_web_lyrics_from_html(&host, &page_html, parsed)
        {
            return Some(serde_json::json!({
                "id": 0,
                "trackName": parsed.primary_title,
                "artistName": parsed.effective_artist,
                "plainLyrics": plain,
                "source": "web_search",
                "matcherVersion": CURRENT_LYRICS_MATCHER_VERSION
            }));
        }
    }
    None
}

// ── Main fetch_lyrics (6-Tier Priority Waterfall) ───────────────────────

fn strip_local_media_uri_prefix(raw_path: &str) -> Option<String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("yt:")
        || trimmed.starts_with("http://") && !trimmed.starts_with("http://asset.localhost") && !trimmed.starts_with("http://omni.localhost")
        || trimmed.starts_with("https://")
    {
        return None;
    }

    let mut cleaned = trimmed.to_string();
    for prefix in [
        "asset://localhost",
        "http://asset.localhost",
        "file://",
        "omni://localhost",
        "http://omni.localhost",
    ] {
        if cleaned.starts_with(prefix) {
            cleaned = cleaned.replacen(prefix, "", 1);
            break;
        }
    }
    cleaned = urlencoding::decode(&cleaned)
        .unwrap_or(std::borrow::Cow::Borrowed(&cleaned))
        .into_owned();

    #[cfg(target_os = "windows")]
    if cleaned.starts_with('/') && cleaned.chars().nth(2) == Some(':') {
        cleaned = cleaned[1..].to_string();
    }

    Some(cleaned)
}

/// Read sidecar `.lrc` / `.LRC` strictly confined to `omni_resolve_path` allowed roots.
fn read_sidecar_lrc_scoped(app: &tauri::AppHandle, audio_path: &str) -> Option<String> {
    let cleaned = strip_local_media_uri_prefix(audio_path)?;
    // Verify the audio file itself (or its canonicalized path) lies within allowed roots.
    let canon_audio = crate::omni_resolve_path(app, &cleaned)?;
    for ext in ["lrc", "LRC"] {
        let candidate = canon_audio.with_extension(ext);
        if let Some(canon_str) = candidate.to_str() {
            if let Some(safe_lrc) = crate::omni_resolve_path(app, canon_str) {
                if let Ok(content) = std::fs::read_to_string(&safe_lrc) {
                    let trimmed = content.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

#[tauri::command]
pub async fn fetch_lyrics(
    app: tauri::AppHandle,
    title: String,
    artist: String,
    duration: Option<f64>,
    track_id: Option<String>,
    file_path: Option<String>,
) -> Result<Option<Value>, String> {
    use tauri::Manager;
    let db_opt = app.try_state::<crate::db::DbState>();
    fetch_lyrics_with_opt_app(
        Some(&app),
        db_opt.as_deref(),
        title,
        artist,
        duration,
        track_id,
        file_path,
    )
    .await
}

pub(crate) async fn fetch_lyrics_with_opt_app(
    app: Option<&tauri::AppHandle>,
    db_state: Option<&crate::db::DbState>,
    title: String,
    artist: String,
    duration: Option<f64>,
    track_id: Option<String>,
    file_path: Option<String>,
) -> Result<Option<Value>, String> {
    fetch_lyrics_with_options(
        app,
        db_state,
        title,
        artist,
        duration,
        track_id,
        file_path,
        FetchLyricsOptions::auto_default(),
    )
    .await
}

fn candidate_to_graphql_json(c: &LrcCandidate) -> Value {
    serde_json::json!({
        "id": c.id,
        "trackName": c.track_name,
        "artistName": c.artist_name,
        "albumName": c.album_name,
        "duration": c.duration,
        "hasSynced": c.has_synced,
        "hasPlain": c.has_plain,
    })
}

fn value_has_lyrics(v: &Value) -> bool {
    v.get("syncedLyrics")
        .and_then(|s| s.as_str())
        .is_some_and(|s| !s.trim().is_empty())
        || v.get("plainLyrics")
            .and_then(|s| s.as_str())
            .is_some_and(|s| !s.trim().is_empty())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_lyrics_with_options(
    app: Option<&tauri::AppHandle>,
    db_state: Option<&crate::db::DbState>,
    title: String,
    artist: String,
    duration: Option<f64>,
    track_id: Option<String>,
    file_path: Option<String>,
    opts: FetchLyricsOptions,
) -> Result<Option<Value>, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let parsed = parse_track_metadata(&title, &artist, duration);

    // ── Mode A: Manual candidate search (does NOT write to DB) ──────────
    if let Some(ref raw_q) = opts.search_query {
        let trimmed_q = raw_q.trim();
        let mut raw_hits: Vec<Value> = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();

        let search_urls = if !trimmed_q.is_empty() {
            vec![format!(
                "https://lrclib.net/api/search?q={}",
                urlencoding::encode(trimmed_q)
            )]
        } else {
            let mut u = Vec::new();
            if !parsed.effective_artist.is_empty() {
                u.push(format!(
                    "https://lrclib.net/api/search?track_name={}&artist_name={}",
                    urlencoding::encode(&parsed.primary_title),
                    urlencoding::encode(&parsed.effective_artist)
                ));
            }
            let fallback_q = if parsed.effective_artist.is_empty() {
                parsed.primary_title.clone()
            } else {
                format!("{} {}", parsed.primary_title, parsed.effective_artist)
            };
            u.push(format!(
                "https://lrclib.net/api/search?q={}",
                urlencoding::encode(&fallback_q)
            ));
            u
        };

        for url in search_urls {
            if let Ok(res) = client
                .get(&url)
                .header("User-Agent", LRCLIB_USER_AGENT)
                .send()
                .await
            {
                if res.status().is_success() {
                    if let Ok(arr) = res.json::<Vec<Value>>().await {
                        for item in arr {
                            if let Some(id) = item.get("id").and_then(Value::as_i64) {
                                if seen_ids.insert(id) {
                                    raw_hits.push(item);
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut scored: Vec<(LrcCandidate, f64)> = raw_hits
            .iter()
            .filter_map(LrcCandidate::from_value)
            .filter(|c| c.has_synced || c.has_plain)
            .map(|c| {
                let s = verify_lyrics_candidate(&c, &parsed, duration).unwrap_or(-100.0);
                (c, s)
            })
            .collect();
        scored.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| b.0.has_synced.cmp(&a.0.has_synced))
                .then_with(|| match duration {
                    Some(d) => (a.0.duration - d)
                        .abs()
                        .total_cmp(&(b.0.duration - d).abs()),
                    None => std::cmp::Ordering::Equal,
                })
        });
        let cand_json: Vec<Value> = scored
            .iter()
            .take(15)
            .map(|(c, _)| candidate_to_graphql_json(c))
            .collect();
        return Ok(Some(serde_json::json!({
            "id": 0,
            "trackName": parsed.primary_title,
            "artistName": parsed.effective_artist,
            "source": "search_candidates",
            "matcherVersion": CURRENT_LYRICS_MATCHER_VERSION,
            "candidates": cand_json,
        })));
    }

    // ── Mode B: Explicit LRCLIB ID selection (persisted as `user`) ──────
    if let Some(chosen_id) = opts.lrclib_id {
        if chosen_id <= 0 {
            return Err("lrclib_id must be positive".to_string());
        }
        let url = format!("https://lrclib.net/api/get/{chosen_id}");
        let res = client
            .get(&url)
            .header("User-Agent", LRCLIB_USER_AGENT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Ok(None);
        }
        let mut lyrics: Value = res.json().await.map_err(|e| e.to_string())?;
        if !value_has_lyrics(&lyrics) {
            return Ok(None);
        }
        let matched_title = lyrics
            .get("trackName")
            .and_then(Value::as_str)
            .map(str::to_string);
        let matched_artist = lyrics
            .get("artistName")
            .and_then(Value::as_str)
            .map(str::to_string);
        let lrc_content = lyrics
            .get("syncedLyrics")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                lyrics
                    .get("plainLyrics")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            });
        if let (Some(content), Some(tid), Some(db_state)) = (
            lrc_content,
            track_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            db_state,
        ) {
            if let Ok(conn) = db_state.writer() {
                let _ = crate::db::save_track_lyrics_with_meta(
                    &conn,
                    tid,
                    Some(&title),
                    Some(&artist),
                    content,
                    "user",
                    matched_title.as_deref(),
                    matched_artist.as_deref(),
                    Some(chosen_id),
                    CURRENT_LYRICS_MATCHER_VERSION,
                );
            }
            if let Some(app_h) = app {
                crate::emit_all(app_h, "lyrics-updated", serde_json::json!({ "track_id": tid }));
            }
        }
        if let Some(obj) = lyrics.as_object_mut() {
            obj.insert("source".to_string(), Value::String("user".to_string()));
            obj.insert(
                "matcherVersion".to_string(),
                Value::Number(CURRENT_LYRICS_MATCHER_VERSION.into()),
            );
        }
        return Ok(Some(lyrics));
    }

    // Only trust caller-supplied `file_path` if it canonicalizes inside allowed library/app roots;
    // otherwise resolve strictly from SQLite `tracks` via `track_id`.
    let trusted_caller_path = app.and_then(|app_h| {
        file_path
            .as_deref()
            .and_then(strip_local_media_uri_prefix)
            .and_then(|cleaned| crate::omni_resolve_path(app_h, &cleaned))
            .and_then(|p| p.to_str().map(String::from))
    });

    let resolved_path = match trusted_caller_path {
        Some(fp) => Some(fp),
        None => {
            if let Some(ref tid) = track_id {
                let tid_clean = tid.trim();
                if !tid_clean.is_empty() {
                    if let Some(db_state) = db_state {
                        if let Ok(conn) = db_state.reader() {
                            crate::db::get_track_by_id(&conn, tid_clean)
                                .ok()
                                .flatten()
                                .map(|t| t.file_path)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        }
    };

    // ── Tier 1: Local sidecar .lrc read (Strictly Read-Only & Root-Scoped!) ─
    if let (Some(app_h), Some(p)) = (app, resolved_path.as_ref()) {
        if let Some(sidecar_content) = read_sidecar_lrc_scoped(app_h, p) {
            let (synced, plain) = parse_lrc_content(&sidecar_content);
            return Ok(Some(serde_json::json!({
                "id": 0,
                "trackName": title,
                "artistName": artist,
                "syncedLyrics": synced,
                "plainLyrics": plain,
                "source": "local_sidecar",
                "matcherVersion": CURRENT_LYRICS_MATCHER_VERSION
            })));
        }
    }

    // ── Tier 2: SQLite track_lyrics table (stale v1 `lrclib` invalidated) ───
    let mut had_stale_v1 = false;
    if !opts.force_refresh {
        if let Some(db_state) = db_state {
            if let Ok(conn) = db_state.reader() {
                let db_lyrics = if let Some(ref tid) = track_id {
                    let tid_clean = tid.trim();
                    if !tid_clean.is_empty() {
                        crate::db::get_track_lyrics(&conn, tid_clean).ok().flatten()
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(ref rec) = db_lyrics {
                    if rec.source == "lrclib" && rec.matcher_version < CURRENT_LYRICS_MATCHER_VERSION {
                        had_stale_v1 = true;
                    }
                }

                let db_lyrics = if had_stale_v1 {
                    None
                } else {
                    match db_lyrics {
                        Some(rec) => Some(rec),
                        None => {
                            if !parsed.primary_title.is_empty() && !parsed.effective_artist.is_empty() {
                                crate::db::get_track_lyrics_by_title_artist(
                                    &conn,
                                    &parsed.primary_title,
                                    &parsed.effective_artist,
                                )
                                .ok()
                                .flatten()
                            } else {
                                None
                            }
                        }
                    }
                };

                if let Some(rec) = db_lyrics {
                    let (synced, plain) = parse_lrc_content(&rec.lrc_content);
                    return Ok(Some(serde_json::json!({
                        "id": rec.lrclib_id.unwrap_or(0),
                        "trackName": rec.matched_title.or(rec.title).unwrap_or_else(|| title.clone()),
                        "artistName": rec.matched_artist.or(rec.artist).unwrap_or_else(|| artist.clone()),
                        "syncedLyrics": synced,
                        "plainLyrics": plain,
                        "source": rec.source,
                        "matcherVersion": rec.matcher_version
                    })));
                }
            }
        }
    }

    let purge_stale_if_needed = || {
        if had_stale_v1 {
            if let (Some(tid), Some(db_state)) = (
                track_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                db_state,
            ) {
                if let Ok(conn) = db_state.writer() {
                    let _ = crate::db::delete_track_lyrics(&conn, tid);
                }
            }
        }
    };

    // Never auto-fetch single-song lyrics for Full Album / 1-Hour / >12 min tracks.
    if parsed.is_non_single && !opts.force_refresh {
        purge_stale_if_needed();
        return Ok(None);
    }

    let cache_to_db = |lyrics_val: &Value, source_tag: &str| {
        if let Some(ref tid) = track_id {
            let tid_clean = tid.trim();
            if !tid_clean.is_empty() {
                let lrc_content = lyrics_val
                    .get("syncedLyrics")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        lyrics_val
                            .get("plainLyrics")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                    });
                let matched_title = lyrics_val.get("trackName").and_then(Value::as_str);
                let matched_artist = lyrics_val.get("artistName").and_then(Value::as_str);
                let lrclib_id = lyrics_val
                    .get("id")
                    .and_then(Value::as_i64)
                    .filter(|&id| id > 0);
                if let Some(content) = lrc_content {
                    if let Some(db_state) = db_state {
                        if let Ok(conn) = db_state.writer() {
                            let _ = crate::db::save_track_lyrics_with_meta(
                                &conn,
                                tid_clean,
                                Some(&title),
                                Some(&artist),
                                content,
                                source_tag,
                                matched_title,
                                matched_artist,
                                lrclib_id,
                                CURRENT_LYRICS_MATCHER_VERSION,
                            );
                        }
                    }
                }
            }
        }
    };

    // ── Tier 3: LRCLIB Structured Queries + Hard Verification Gate + System-1 (Fail-Closed) ─
    let mut query_pairs: Vec<(&str, &str)> = Vec::new();
    for title_v in parsed.title_variants.iter().take(2) {
        if let Some(artist_v) = parsed.artist_candidates.first() {
            if query_pairs.len() < 2 {
                query_pairs.push((title_v.as_str(), artist_v.as_str()));
            }
        }
    }

    // 3a. Exact `/api/get` verified through Hard Verification Gate.
    for (title_v, artist_v) in &query_pairs {
        let mut url_get = format!(
            "https://lrclib.net/api/get?track_name={}&artist_name={}",
            urlencoding::encode(title_v),
            urlencoding::encode(artist_v)
        );
        if let Some(dur) = duration {
            if dur > 1.0 {
                url_get.push_str(&format!("&duration={}", dur.round() as i64));
            }
        }
        if let Ok(res) = client
            .get(&url_get)
            .header("User-Agent", LRCLIB_USER_AGENT)
            .send()
            .await
        {
            if res.status().is_success() {
                if let Ok(mut lyrics) = res.json::<Value>().await {
                    if value_has_lyrics(&lyrics) {
                        let passes = LrcCandidate::from_value(&lyrics)
                            .and_then(|c| verify_lyrics_candidate(&c, &parsed, duration))
                            .is_some();
                        if passes {
                            if let Some(obj) = lyrics.as_object_mut() {
                                obj.insert("source".to_string(), Value::String("lrclib".to_string()));
                                obj.insert(
                                    "matcherVersion".to_string(),
                                    Value::Number(CURRENT_LYRICS_MATCHER_VERSION.into()),
                                );
                            }
                            cache_to_db(&lyrics, "lrclib");
                            return Ok(Some(lyrics));
                        }
                    }
                }
            }
        }
    }

    // 3b. Gather deduplicated candidate pool via structured `track_name` + `artist_name` search.
    let mut raw_results: Vec<Value> = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    let mut search_urls: Vec<String> = Vec::new();

    for (title_v, artist_v) in &query_pairs {
        search_urls.push(format!(
            "https://lrclib.net/api/search?track_name={}&artist_name={}",
            urlencoding::encode(title_v),
            urlencoding::encode(artist_v)
        ));
    }
    let combined_q = if parsed.effective_artist.is_empty() {
        parsed.primary_title.clone()
    } else {
        format!("{} {}", parsed.primary_title, parsed.effective_artist)
    };
    search_urls.push(format!(
        "https://lrclib.net/api/search?q={}",
        urlencoding::encode(&combined_q)
    ));

    for url in search_urls {
        if let Ok(res) = client
            .get(&url)
            .header("User-Agent", LRCLIB_USER_AGENT)
            .send()
            .await
        {
            if res.status().is_success() {
                if let Ok(arr) = res.json::<Vec<Value>>().await {
                    for v in arr {
                        if let Some(id) = v.get("id").and_then(Value::as_i64) {
                            if seen_ids.insert(id) {
                                raw_results.push(v);
                            }
                        }
                    }
                }
            }
        }
    }

    // Only search by title alone when pool is empty AND artist is absent/weak.
    if raw_results.is_empty() && parsed.effective_artist.is_empty() {
        let url_title = format!(
            "https://lrclib.net/api/search?track_name={}",
            urlencoding::encode(&parsed.primary_title)
        );
        if let Ok(res) = client
            .get(&url_title)
            .header("User-Agent", LRCLIB_USER_AGENT)
            .send()
            .await
        {
            if res.status().is_success() {
                if let Ok(arr) = res.json::<Vec<Value>>().await {
                    for v in arr {
                        if let Some(id) = v.get("id").and_then(Value::as_i64) {
                            if seen_ids.insert(id) {
                                raw_results.push(v);
                            }
                        }
                    }
                }
            }
        }
    }

    let mut verified: Vec<(LrcCandidate, f64)> = raw_results
        .iter()
        .filter_map(LrcCandidate::from_value)
        .filter_map(|c| verify_lyrics_candidate(&c, &parsed, duration).map(|s| (c, s)))
        .collect();
    verified.sort_by(|a, b| b.1.total_cmp(&a.1));

    if !verified.is_empty() {
        let best_id = if verified.len() == 1 {
            verified[0].0.id
        } else {
            let top_candidates: Vec<LrcCandidate> = verified
                .iter()
                .take(8)
                .map(|(c, _)| c.clone())
                .collect();
            let fallback_id = top_candidates[0].id;
            let sys1_cands = top_candidates.clone();
            let sys1_title = parsed.primary_title.clone();
            let sys1_artist = parsed.effective_artist.clone();
            let sys1_dur = duration.unwrap_or(0.0);
            let sys1_pick = tokio::task::spawn_blocking(move || {
                let active_s1 = crate::app_settings::cached_active_s1_backend();
                crate::system_one::pick_best_lyrics_candidate_with_backend(
                    &sys1_cands,
                    &sys1_title,
                    &sys1_artist,
                    sys1_dur,
                    active_s1.as_deref(),
                    None,
                )
            })
            .await
            .ok()
            .and_then(|dec| {
                if dec.valid_match_probability >= 0.60 {
                    dec.picked_id
                        .filter(|id| top_candidates.iter().any(|c| c.id == *id))
                } else {
                    None
                }
            });
            sys1_pick.unwrap_or(fallback_id)
        };

        if let Some(mut chosen) = raw_results
            .into_iter()
            .find(|v| v.get("id").and_then(Value::as_i64) == Some(best_id))
        {
            if let Some(obj) = chosen.as_object_mut() {
                obj.insert("source".to_string(), Value::String("lrclib".to_string()));
                obj.insert(
                    "matcherVersion".to_string(),
                    Value::Number(CURRENT_LYRICS_MATCHER_VERSION.into()),
                );
            }
            cache_to_db(&chosen, "lrclib");
            return Ok(Some(chosen));
        }
    }

    // ── Tier 4: Web Lyrics Fallback (lyrics.ovh + allowlisted web pages) ────
    if opts.include_web_fallback && !parsed.is_non_single {
        if let Some(web_val) = try_lyrics_ovh_fallback(&client, &parsed).await {
            cache_to_db(&web_val, "web_lyrics");
            return Ok(Some(web_val));
        }
        if let Some(web_val) = search_web_lyrics_verified(&client, &parsed).await {
            cache_to_db(&web_val, "web_search");
            return Ok(Some(web_val));
        }
    }

    // Nothing verified found — purge stale bad v1 `lrclib` row so wrong lyrics do not linger.
    purge_stale_if_needed();
    Ok(None)
}

pub(crate) fn save_track_lyrics_with_conn(
    conn: &rusqlite::Connection,
    track_id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    lrc_content: &str,
    source: Option<&str>,
    emit: impl FnOnce(&str, serde_json::Value),
) -> Result<(), String> {
    save_track_lyrics_with_meta_with_conn(
        conn,
        track_id,
        title,
        artist,
        lrc_content,
        source,
        None,
        None,
        None,
        emit,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn save_track_lyrics_with_meta_with_conn(
    conn: &rusqlite::Connection,
    track_id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    lrc_content: &str,
    source: Option<&str>,
    matched_title: Option<&str>,
    matched_artist: Option<&str>,
    lrclib_id: Option<i64>,
    emit: impl FnOnce(&str, serde_json::Value),
) -> Result<(), String> {
    let tid = track_id.trim();
    if tid.is_empty() {
        return Err("track_id cannot be empty".to_string());
    }
    let content = lrc_content.trim();
    if content.is_empty() {
        return Err("lrc_content cannot be empty".to_string());
    }
    let src = source.unwrap_or("user");
    crate::db::save_track_lyrics_with_meta(
        conn,
        tid,
        title,
        artist,
        content,
        src,
        matched_title,
        matched_artist,
        lrclib_id,
        CURRENT_LYRICS_MATCHER_VERSION,
    )
    .map_err(|e| e.to_string())?;
    emit("lyrics-updated", serde_json::json!({ "track_id": tid }));
    Ok(())
}

#[tauri::command]
pub async fn save_track_lyrics(
    app: tauri::AppHandle,
    track_id: String,
    title: Option<String>,
    artist: Option<String>,
    lrc_content: String,
    source: Option<String>,
) -> Result<(), String> {
    if let Some(db_state) = app.try_state::<crate::db::DbState>() {
        let conn = db_state.writer().map_err(|e| e.to_string())?;
        save_track_lyrics_with_conn(
            &conn,
            &track_id,
            title.as_deref(),
            artist.as_deref(),
            &lrc_content,
            source.as_deref(),
            |ev, val| {
                crate::emit_all(&app, ev, val);
            },
        )
    } else {
        Err("Database not ready".to_string())
    }
}

/// Normalize an incoming `audio_path` (which may be a local file path, an
/// `asset://` / `omni://` URL, or a virtual YouTube stream URI `yt:<video_id>`)
/// into a physical audio file on disk suitable for `ai_lyrics_aligner.py`.
pub async fn resolve_audio_path_for_alignment(
    app: &tauri::AppHandle,
    raw_audio_path: &str,
) -> Result<std::path::PathBuf, String> {
    let mut cleaned = raw_audio_path.trim().to_string();
    for prefix in &[
        "asset://localhost",
        "http://asset.localhost",
        "omni://localhost",
        "http://omni.localhost",
    ] {
        if cleaned.starts_with(prefix) {
            cleaned = cleaned.replace(prefix, "");
            break;
        }
    }
    cleaned = urlencoding::decode(&cleaned)
        .unwrap_or(std::borrow::Cow::Borrowed(&cleaned))
        .into_owned();

    if cfg!(windows) && cleaned.starts_with('/') && cleaned.chars().nth(2) == Some(':') {
        cleaned = cleaned[1..].to_string();
    }

    if let Some(vid_raw) = cleaned.strip_prefix("yt:") {
        let vid = vid_raw.trim();
        if vid.is_empty() {
            return Err("Mã video YouTube trống, không thể đồng bộ lời bài hát.".to_string());
        }

        // 1. Check if this YouTube stream is already fingerprinted and matched to a local library file
        if let Some((_, local_match)) = crate::worker::get_cached_stream_match(app, vid) {
            if let Some(safe_match) = crate::omni_resolve_path(app, &local_match) {
                return Ok(safe_match);
            }
        }

        // 2. Check if the stream temp file ($TMPDIR/omni_stream_<vid>.*) is already on disk
        for _ in 0..48 {
            if let Some(p) = crate::streamer::find_temp_stream(vid) {
                let still_writing = crate::stream_buffer::lookup(&p).is_some();
                let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                if (!still_writing && len > 64 * 1024) || len >= 2_500_000 {
                    return Ok(p);
                }
            } else {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }

        if let Some(p) = crate::streamer::find_temp_stream(vid) {
            if p.exists() {
                return Ok(p);
            }
        }

        // 3. Download temp stream on demand if not cached yet
        use tauri::Manager;
        if let Some(streamer_state) = app.try_state::<crate::streamer::StreamerState>() {
            let _ = crate::streamer::download_temp_stream(streamer_state, app.clone(), vid)
                .await
                .map_err(|e| format!("Không tải được âm thanh tạm cho '{}': {}", vid, e))?;
            if let Some(p) = crate::streamer::find_temp_stream(vid) {
                if p.exists() {
                    return Ok(p);
                }
            }
        }
        return Err(format!(
            "Không tìm thấy hoặc không tải được file âm thanh tạm cho video YouTube '{}'.",
            vid
        ));
    }

    // Verify local path against `omni_allowed_roots` (library folders + app_data_dir + temp_dir)
    // BEFORE any `.exists()` oracle check or passing the path to Whisper.
    crate::omni_resolve_path(app, &cleaned).ok_or_else(|| {
        "Không tìm thấy hoặc không có quyền truy cập file âm thanh trong thư mục thư viện."
            .to_string()
    })
}

#[tauri::command]
pub async fn align_lyrics_with_ai(
    app: tauri::AppHandle,
    audio_path: String,
    plain_lyrics: String,
) -> Result<String, String> {
    align_or_transcribe_lyrics_with_ai(app, audio_path, Some(plain_lyrics), None, None).await
}

pub(crate) fn extract_ai_aligner_error_summary(stdout: &str, stderr: &str) -> String {
    let filter_lines = |raw: &str| -> Vec<String> {
        raw.replace('\r', "\n")
            .lines()
            .map(str::trim)
            .filter(|line| {
                if line.is_empty() {
                    return false;
                }
                let is_tqdm =
                    line.contains("%|") || line.contains("iB/s]") || line.contains("B/s]");
                let is_warning =
                    line.contains("UserWarning:") || line.contains("warnings.warn(");
                let is_ffmpeg_noise = line.contains("Broken pipe")
                    || line.contains("Error muxing a packet")
                    || line.contains("Error submitting a packet")
                    || line.contains("Task finished with error")
                    || line.contains("Terminating thread")
                    || line.contains("Error writing trailer")
                    || line.contains("Error closing file")
                    || line.contains("Last message repeated");
                !(is_tqdm || is_warning || is_ffmpeg_noise)
            })
            .map(str::to_owned)
            .collect()
    };

    let err_lines = filter_lines(stderr);
    let out_lines = filter_lines(stdout);
    let is_explicit_error = |line: &str| -> bool {
        let upper = line.to_ascii_uppercase();
        upper.contains("ERROR")
            || line.contains("ModuleNotFoundError:")
            || line.contains("ImportError:")
            || line.contains("RuntimeError:")
            || line.contains("FileNotFoundError:")
            || line.contains("ValueError:")
            || line.contains("Exception:")
    };

    let picked = err_lines
        .iter()
        .rev()
        .find(|l| is_explicit_error(l))
        .or_else(|| out_lines.iter().rev().find(|l| is_explicit_error(l)))
        .cloned()
        .unwrap_or_else(|| {
            let source = if !err_lines.is_empty() {
                &err_lines
            } else {
                &out_lines
            };
            let start = source.len().saturating_sub(2);
            source[start..].join(" | ")
        });

    if picked.is_empty() {
        return "Không rõ nguyên nhân lỗi.".to_owned();
    }
    if picked.chars().count() > 320 {
        let mut s: String = picked.chars().take(320).collect();
        s.push('…');
        s
    } else {
        picked
    }
}

pub async fn align_or_transcribe_lyrics_with_ai(
    app: tauri::AppHandle,
    audio_path: String,
    plain_lyrics: Option<String>,
    mode: Option<String>,
    language: Option<String>,
) -> Result<String, String> {
    use std::io::Write;
    use std::process::Command;
    use tauri::Manager;

    let is_transcribe = mode
        .as_deref()
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("transcribe"));
    let lyrics_text = plain_lyrics.unwrap_or_default();
    if !is_transcribe && lyrics_text.trim().is_empty() {
        return Err("Thiếu lời bài hát dạng plain để đồng bộ AI.".to_string());
    }

    // Fail fast with an actionable message instead of spawning the whole script.
    check_ai_sync_available()?;

    let _permit = AI_SYNC_SEMAPHORE
        .acquire()
        .await
        .map_err(|_| "Hàng đợi AI Auto-Sync đã đóng.".to_string())?;

    let resolved_audio_path = resolve_audio_path_for_alignment(&app, &audio_path).await?;

    // BUG-11: try python3.11, python3.12, python3, python in order.
    // Must be the interpreter that HAS stable-ts, not merely the first python.
    let python_bin =
        find_python_for_ai_sync().ok_or_else(|| check_ai_sync_available().unwrap_err())?;

    // `env!("CARGO_MANIFEST_DIR")` points at the build machine's source tree,
    // so this feature could never work from an installed .app. Prefer the
    // bundled resource and fall back to the source tree for `tauri dev`.
    let script_path = app
        .path()
        .resource_dir()
        .map(|dir| dir.join("scripts/ai_lyrics_aligner.py"))
        .ok()
        .filter(|q| q.exists())
        .or_else(|| {
            let dev = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("scripts/ai_lyrics_aligner.py");
            dev.exists().then_some(dev)
        })
        .ok_or_else(|| {
            "Khong tim thay script ai_lyrics_aligner.py trong goi ung dung.".to_string()
        })?;

    let lang_arg = language
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty());

    // Run Whisper forced-alignment / transcription on a blocking thread so we never stall Tauri's async executor.
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(python_bin);
        cmd.env("TQDM_DISABLE", "1");
        cmd.arg(&script_path).arg(&resolved_audio_path);
        let _temp_holder = if is_transcribe {
            cmd.arg("--transcribe");
            None
        } else {
            let mut temp_lyrics_file =
                tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
            write!(temp_lyrics_file, "{}", lyrics_text).map_err(|e| e.to_string())?;
            cmd.arg(temp_lyrics_file.path());
            Some(temp_lyrics_file)
        };
        if let Some(ref lang) = lang_arg {
            cmd.arg(lang);
        }

        let output = cmd
            .output()
            .map_err(|e| format!("Failed to execute python3: {}", e))?;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if output.status.success() {
            let trimmed = stdout.trim().to_string();
            if trimmed.is_empty() {
                let summary = extract_ai_aligner_error_summary(&stdout, &stderr);
                return Err(format!(
                    "AI {} thất bại: Kết quả trả về trống. {}",
                    if is_transcribe { "Transcribe" } else { "Alignment" },
                    summary
                ));
            }
            return Ok(trimmed);
        }

        if stderr.contains("Missing stable-ts") || stdout.contains("Missing stable-ts") {
            return Err("Thiếu thư viện AI. Vui lòng mở Terminal và chạy lệnh: pip3.11 install stable-ts torch --break-system-packages".to_string());
        }

        let summary = extract_ai_aligner_error_summary(&stdout, &stderr);
        Err(format!(
            "AI {} thất bại: {}",
            if is_transcribe { "Transcribe" } else { "Alignment" },
            summary
        ))
    })
    .await
    .map_err(|e| format!("AI Alignment task failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_python_returns_some() {
        // At least one Python binary should exist on macOS
        let result = find_python();
        assert!(
            result.is_some(),
            "should find at least one Python binary on macOS"
        );
    }

    #[test]
    fn test_find_python_always_returns_absolute_path() {
        // Regression guard: it used to return a bare "python3.13" found via
        // `which`. A macOS GUI app has a minimal PATH, so that failed to spawn
        // in the shipped bundle even though it worked in a terminal.
        for candidate in python_candidates() {
            let p = std::path::Path::new(&candidate);
            assert!(
                p.is_absolute(),
                "candidate must be absolute, got: {}",
                candidate
            );
            assert!(p.exists());
        }
    }

    #[test]
    fn test_python_candidates_are_unique() {
        let c = python_candidates();
        let mut sorted = c.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(
            c.len(),
            sorted.len(),
            "candidate list must not repeat entries"
        );
    }

    #[test]
    fn test_find_python_for_ai_sync_agrees_with_availability() {
        // The two must never disagree, or the preflight would pass while the
        // aligner picks an interpreter without the dependency.
        assert_eq!(
            find_python_for_ai_sync().is_some(),
            check_ai_sync_available().is_ok()
        );
    }

    #[test]
    fn test_find_python_returns_valid_path() {
        if let Some(python) = find_python() {
            // Verify it's actually callable
            let output = Command::new(&python).arg("--version").output();
            assert!(
                output.is_ok(),
                "found Python '{}' should be callable",
                python
            );
            if let Ok(out) = output {
                assert!(
                    out.status.success(),
                    "python --version should succeed for '{}'",
                    python
                );
            }
        }
    }

    // ── Title cleaning logic tests ────────────────────────────────────

    #[test]
    fn test_clean_title_plain() {
        assert_eq!(clean_title_smart("Hello", "Adele"), "Hello");
    }

    #[test]
    fn test_clean_title_strips_featured() {
        assert_eq!(clean_title_smart("Song ft. Artist", "Someone"), "Song");
    }

    #[test]
    fn test_clean_title_strips_parenthetical() {
        assert_eq!(
            clean_title_smart("Song (Official Video)", "Someone"),
            "Song"
        );
    }

    #[test]
    fn test_clean_title_strips_brackets() {
        assert_eq!(clean_title_smart("Song [Remix]", "Someone"), "Song");
    }

    #[test]
    fn test_clean_title_strips_trailing_remix() {
        assert_eq!(clean_title_smart("Song Remix", "Someone"), "Song");
    }

    #[test]
    fn test_clean_title_strips_trailing_lyrics() {
        assert_eq!(
            clean_title_smart("Beautiful Song Lyrics", "Someone"),
            "Beautiful Song"
        );
    }

    #[test]
    fn test_clean_title_artist_dash_song() {
        // KEY FIX: When left side of " - " matches artist, take the right side
        assert_eq!(
            clean_title_smart(
                "DJ Snake - Let Me Love You (Official Music Video) ft. Justin Bieber",
                "DJ Snake"
            ),
            "Let Me Love You"
        );
    }

    #[test]
    fn test_clean_title_artist_dash_song_partial_match() {
        // Artist partially matches (e.g. "Sơn Tùng" in "Sơn Tùng MTP")
        assert_eq!(
            clean_title_smart(
                "Sơn Tùng MTP - Hãy Trao Cho Anh (Official MV)",
                "Sơn Tùng MTP"
            ),
            "Hãy Trao Cho Anh"
        );
    }

    #[test]
    fn test_clean_title_song_dash_extra_no_artist_match() {
        // Left side doesn't match artist → keep left (traditional pattern)
        assert_eq!(
            clean_title_smart("Beautiful Song - Radio Edit", "Someone"),
            "Beautiful Song"
        );
    }

    #[test]
    fn test_clean_title_unknown_artist() {
        // When artist is empty/unknown and right side is not a pure noise tag, extract song title.
        assert_eq!(clean_title_smart("Artist - Song Title", ""), "Song Title");
    }

    #[test]
    fn test_parse_track_metadata_real_world_youtube_cases() {
        // 1. Concatenated channel handle + parenthetical subtitle
        let q1 = parse_track_metadata(
            "Gareth Gates - Anyone Of Us (Stupid Mistake)",
            "GarethGatesOfficial",
            Some(231.0),
        );
        assert_eq!(q1.primary_title, "Anyone Of Us (Stupid Mistake)");
        assert!(q1.title_variants.contains(&"Anyone Of Us".to_string()));
        assert_eq!(q1.effective_artist, "Gareth Gates");
        assert!(!q1.is_non_single);

        // 2. Lowercase concatenated channel handle
        let q2 = parse_track_metadata(
            "Ronan Keating - When You Say Nothing At All",
            "ronankeatingofficial",
            Some(253.0),
        );
        assert_eq!(q2.primary_title, "When You Say Nothing At All");
        assert_eq!(q2.effective_artist, "Ronan Keating");

        // 3. Aggregator lyric channel (`7clouds`)
        let q3 = parse_track_metadata("Wham! - Last Christmas (Lyrics)", "7clouds", Some(263.0));
        assert_eq!(q3.primary_title, "Last Christmas");
        assert_eq!(q3.effective_artist, "Wham!");

        // 4. Pipe-delimited Vietnamese MV
        let q4 = parse_track_metadata(
            "Trúc Nhân | VẠN SỰ NHƯ Ý | Official MV",
            "Trúc Nhân",
            Some(245.0),
        );
        assert_eq!(q4.primary_title, "VẠN SỰ NHƯ Ý");
        assert_eq!(q4.effective_artist, "Trúc Nhân");

        // 5. Double-pipe remix / cover attribution
        let q5 = parse_track_metadata(
            "KHÔNG MÔN ĐĂNG HỘ ĐỐI REMIX || Nguyên Vĩ || Sha Băng Cover ",
            "Sha Băng Singer",
            Some(341.0),
        );
        assert_eq!(q5.primary_title, "KHÔNG MÔN ĐĂNG HỘ ĐỐI");
        assert_eq!(q5.effective_artist, "Nguyên Vĩ");
        assert!(q5.artist_candidates.contains(&"Nguyên Vĩ".to_string()));
        assert!(q5.raw_title_has_variant.contains(&"remix".to_string()));

        // 6. Full album mix must be rejected as non-single
        let q6 = parse_track_metadata("Madis - Sail (Full Album 2022)", "Madis", Some(2500.0));
        assert!(q6.is_non_single);

        // 7. Artist names with hyphen/punctuation
        let q7 = parse_track_metadata("Ne-Yo - Mad [Official Video]", "NE-YO", Some(254.0));
        assert_eq!(q7.primary_title, "Mad");
        assert!(q7.effective_artist.to_lowercase().contains("ne-yo") || q7.effective_artist.to_lowercase().contains("ne"));

        let q8 = parse_track_metadata(
            "*NSYNC - Bye Bye Bye (Official Video)",
            "*NSYNC",
            Some(239.0),
        );
        assert_eq!(q8.primary_title, "Bye Bye Bye");
        assert_eq!(q8.effective_artist, "*NSYNC");
    }

    #[test]
    fn test_verify_lyrics_candidate_hard_gates() {
        let q_gareth = parse_track_metadata(
            "Gareth Gates - Anyone Of Us (Stupid Mistake)",
            "GarethGatesOfficial",
            Some(231.0),
        );
        let swapped = LrcCandidate {
            id: 16354769,
            track_name: "gareth gates".into(),
            artist_name: "with you all the time".into(),
            album_name: "".into(),
            duration: 260.0,
            has_synced: true,
            has_plain: true,
        };
        assert_eq!(verify_lyrics_candidate(&swapped, &q_gareth, Some(231.0)), None);

        let wrong_song_same_artist = LrcCandidate {
            id: 99999,
            track_name: "With You All The Time".into(),
            artist_name: "Gareth Gates".into(),
            album_name: "".into(),
            duration: 232.0,
            has_synced: true,
            has_plain: true,
        };
        assert_eq!(
            verify_lyrics_candidate(&wrong_song_same_artist, &q_gareth, Some(231.0)),
            None
        );

        let exact = LrcCandidate {
            id: 15352285,
            track_name: "Anyone Of Us (Stupid Mistake)".into(),
            artist_name: "Gareth Gates".into(),
            album_name: "What My Heart Wants To Say".into(),
            duration: 231.0,
            has_synced: true,
            has_plain: true,
        };
        let short = LrcCandidate {
            id: 32735246,
            track_name: "Anyone of Us".into(),
            artist_name: "Gareth Gates".into(),
            album_name: "".into(),
            duration: 227.0,
            has_synced: true,
            has_plain: true,
        };
        let s_exact = verify_lyrics_candidate(&exact, &q_gareth, Some(231.0)).expect("exact match");
        let s_short = verify_lyrics_candidate(&short, &q_gareth, Some(231.0)).expect("core match");
        assert!(s_exact > s_short, "exact subtitle + duration match must beat shorter variant");

        // Vietnamese diacritic equivalence (`Nguyên Vĩ` == `Nguyễn Vĩ`)
        let q_vi = parse_track_metadata(
            "KHÔNG MÔN ĐĂNG HỘ ĐỐI REMIX || Nguyên Vĩ || Sha Băng Cover ",
            "Sha Băng Singer",
            Some(341.0),
        );
        let cand_vi = LrcCandidate {
            id: 41374831,
            track_name: "Không Môn Đăng Hộ Đối".into(),
            artist_name: "Nguyễn Vĩ".into(),
            album_name: "".into(),
            duration: 341.0,
            has_synced: true,
            has_plain: true,
        };
        assert!(verify_lyrics_candidate(&cand_vi, &q_vi, Some(341.0)).is_some());

        // Karaoke rejected when local title is not karaoke
        let karaoke = LrcCandidate {
            id: 555,
            track_name: "Anyone Of Us (Karaoke Version)".into(),
            artist_name: "Gareth Gates".into(),
            album_name: "".into(),
            duration: 231.0,
            has_synced: true,
            has_plain: true,
        };
        assert_eq!(verify_lyrics_candidate(&karaoke, &q_gareth, Some(231.0)), None);
    }

    #[test]
    fn test_web_lyrics_parsers_and_ssrf_allowlist() {
        let ovh = serde_json::json!({
            "lyrics": "Paroles de la chanson Anyone Of Us\r\nLine one of the song\r\nLine two of the song\r\nLine three of the song"
        })
        .to_string();
        let parsed = parse_lyrics_ovh_body(&ovh).expect("valid lyrics.ovh");
        assert!(!parsed.contains("Paroles de la chanson"));
        assert!(parsed.contains("Line one of the song"));
        assert_eq!(parse_lyrics_ovh_body(r#"{"lyrics":"<html>oops</html>"}"#), None);

        assert!(is_allowed_web_lyrics_url("https://genius.com/Gareth-gates-anyone-of-us-lyrics").is_some());
        assert!(is_allowed_web_lyrics_url("http://genius.com/test").is_none());
        assert!(is_allowed_web_lyrics_url("https://127.0.0.1/lyrics").is_none());
        assert!(is_allowed_web_lyrics_url("https://evil.example/lyrics").is_none());
        assert!(is_allowed_web_lyrics_url("https://genius.com:8443/test").is_none());

        let ddg = r#"
            <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2F127.0.0.1%2Fsecret">Bad</a>
            <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fgenius.com%2FGareth-gates-anyone-of-us-lyrics">Genius</a>
        "#;
        assert_eq!(
            extract_ddg_allowlisted_lyrics_urls(ddg, 3),
            vec!["https://genius.com/Gareth-gates-anyone-of-us-lyrics".to_string()]
        );

        let q = parse_track_metadata("Gareth Gates - Anyone Of Us", "GarethGatesOfficial", None);
        let good_html = r#"
            <html><head><title>Gareth Gates – Anyone Of Us Lyrics | Genius Lyrics</title></head>
            <body><div data-lyrics-container="true">I've been letting you down, down<br/>Girl I know I've been such a fool<br/>Giving into temptation<br/>When I should have played it cool</div></body></html>
        "#;
        let (_t, text) = extract_web_lyrics_from_html("genius.com", good_html, &q).expect("valid genius");
        assert!(text.contains("I've been letting you down"));

        let wrong_title_html = r#"
            <html><head><title>Gareth Gates – With You All The Time Lyrics | Genius Lyrics</title></head>
            <body><div data-lyrics-container="true">When you think you're alone<br/>When you cry cause someone's unfair<br/>You can rest assured<br/>I'm always there</div></body></html>
        "#;
        assert_eq!(extract_web_lyrics_from_html("genius.com", wrong_title_html, &q), None);
    }

    // ── Heuristic pick tests ──────────────────────────────────────────

    #[test]
    fn test_heuristic_pick_prefers_synced() {
        let candidates = vec![
            LrcCandidate {
                id: 1,
                track_name: "Song".into(),
                artist_name: "A".into(),
                album_name: "".into(),
                duration: 200.0,
                has_synced: false,
                has_plain: true,
            },
            LrcCandidate {
                id: 2,
                track_name: "Song".into(),
                artist_name: "A".into(),
                album_name: "".into(),
                duration: 201.0,
                has_synced: true,
                has_plain: true,
            },
        ];
        assert_eq!(heuristic_pick(&candidates, "Song", 200.0), Some(2));
    }

    #[test]
    fn test_heuristic_pick_skips_remix() {
        let candidates = vec![
            LrcCandidate {
                id: 1,
                track_name: "Song (Remix)".into(),
                artist_name: "A".into(),
                album_name: "".into(),
                duration: 200.0,
                has_synced: true,
                has_plain: true,
            },
            LrcCandidate {
                id: 2,
                track_name: "Song".into(),
                artist_name: "A".into(),
                album_name: "".into(),
                duration: 205.0,
                has_synced: true,
                has_plain: true,
            },
        ];
        assert_eq!(heuristic_pick(&candidates, "Song", 200.0), Some(2));
    }

    #[test]
    fn test_heuristic_pick_allows_remix_if_title_has_remix() {
        let candidates = vec![LrcCandidate {
            id: 1,
            track_name: "Song (Remix)".into(),
            artist_name: "A".into(),
            album_name: "".into(),
            duration: 200.0,
            has_synced: true,
            has_plain: true,
        }];
        assert_eq!(heuristic_pick(&candidates, "Song Remix", 200.0), Some(1));
    }

    #[test]
    fn test_heuristic_pick_rejects_too_far_duration() {
        let candidates = vec![LrcCandidate {
            id: 1,
            track_name: "Song".into(),
            artist_name: "A".into(),
            album_name: "".into(),
            duration: 300.0,
            has_synced: true,
            has_plain: true,
        }];
        assert_eq!(heuristic_pick(&candidates, "Song", 200.0), None);
    }

    // ── truncate_at_first_marker (UTF-8 boundary safety) ──────────────

    #[test]
    fn test_truncate_at_first_marker_basic() {
        assert_eq!(truncate_at_first_marker("Song (Live)", &["("]), "Song");
        assert_eq!(truncate_at_first_marker("Song", &["("]), "Song");
    }

    #[test]
    fn test_truncate_at_first_marker_is_case_insensitive() {
        assert_eq!(truncate_at_first_marker("Song REMIX", &[" remix"]), "Song");
    }

    #[test]
    fn test_truncate_at_first_marker_never_panics_on_unicode() {
        // The Turkish dotted capital I lowercases to TWO chars, which used to
        // shift byte offsets and slice mid-codepoint.
        for title in [
            "İstanbul Song (Live)",
            "İİİ remix",
            "Ünïcødé — Bài hát (Official Video)",
            "🎵🎶 Song [MV]",
            "ß ẞ Song ft. X",
        ] {
            let _ = truncate_at_first_marker(title, &[" remix", "(", "[", " ft."]);
        }
    }

    #[test]
    fn test_clean_title_smart_unicode_does_not_panic() {
        for (t, a) in [
            ("İstanbul - Şarkı (Official Video)", "İstanbul"),
            ("🎵 Bài hát ft. Ai đó", "Nghệ sĩ"),
            ("ẞTRAßE Remix", ""),
        ] {
            let _ = clean_title_smart(t, a);
        }
    }

    #[test]
    fn test_clean_title_smart_still_strips_after_fix() {
        assert_eq!(
            clean_title_smart("Song (Official Video)", "Someone"),
            "Song"
        );
        assert_eq!(clean_title_smart("Song ft. Artist", "Someone"), "Song");
        assert_eq!(
            clean_title_smart("Beautiful Song Lyrics", "Someone"),
            "Beautiful Song"
        );
    }

    // ── AI Auto-Sync preflight ────────────────────────────────────────

    #[test]
    fn test_check_ai_sync_available_is_decisive() {
        // Must give a definite answer, and on failure an ACTIONABLE message —
        // the agent relays this text verbatim to the user.
        match check_ai_sync_available() {
            Ok(()) => {}
            Err(e) => {
                assert!(
                    e.contains("pip") || e.contains("Python"),
                    "failure must tell the user how to fix it, got: {}",
                    e
                );
                assert!(!e.trim().is_empty());
            }
        }
    }

    #[test]
    fn test_check_ai_sync_available_is_stable() {
        // Two calls in a row must agree (the success path is cached).
        let a = check_ai_sync_available().is_ok();
        let b = check_ai_sync_available().is_ok();
        assert_eq!(a, b);
    }

    #[test]
    fn test_is_version_manager_shim_filters_shims_only() {
        assert!(is_version_manager_shim("/Users/dev/.asdf/shims/python3"));
        assert!(is_version_manager_shim("/Users/dev/.pyenv/shims/python"));
        assert!(!is_version_manager_shim(
            "/Users/dev/.asdf/installs/python/3.12.7/bin/python3"
        ));
        assert!(!is_version_manager_shim("/opt/homebrew/bin/python3"));
    }

    #[test]
    fn test_yt_uri_resolves_to_temp_stream_file() {
        let vid = "testAIalign1";
        let temp_path = crate::streamer::temp_stream_path(vid).expect("valid video id");
        std::fs::write(&temp_path, vec![0u8; 128 * 1024]).expect("write dummy stream");

        let found = crate::streamer::find_temp_stream(vid);
        let _ = std::fs::remove_file(&temp_path);

        assert_eq!(
            found.as_deref(),
            Some(temp_path.as_path()),
            "yt:<video_id> must resolve to $TMPDIR/omni_stream_<video_id>.mp3"
        );
    }

    // ── Local sidecar and LRC parsing tests ──────────────────────────

    #[test]
    fn test_read_sidecar_lrc_finds_file() {
        let temp_dir = std::env::temp_dir().join(format!("omni_sidecar_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let audio_path = temp_dir.join("song.mp3");
        let lrc_path = temp_dir.join("song.lrc");

        std::fs::write(&audio_path, b"dummy audio").unwrap();
        std::fs::write(&lrc_path, "[00:10.00]Line 1\n[00:20.00]Line 2").unwrap();

        let read = read_sidecar_lrc(audio_path.to_str().unwrap());
        assert_eq!(read.as_deref(), Some("[00:10.00]Line 1\n[00:20.00]Line 2"));

        let _ = std::fs::remove_file(&audio_path);
        let _ = std::fs::remove_file(&lrc_path);
        let _ = std::fs::remove_dir(&temp_dir);
    }

    #[test]
    fn test_read_sidecar_lrc_case_insensitive() {
        let temp_dir = std::env::temp_dir().join(format!("omni_sidecar_upper_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let audio_path = temp_dir.join("track.flac");
        let lrc_path = temp_dir.join("track.LRC");

        std::fs::write(&audio_path, b"dummy flac").unwrap();
        std::fs::write(&lrc_path, "[00:05.00]Upper case ext").unwrap();

        let read = read_sidecar_lrc(audio_path.to_str().unwrap());
        assert_eq!(read.as_deref(), Some("[00:05.00]Upper case ext"));

        let _ = std::fs::remove_file(&audio_path);
        let _ = std::fs::remove_file(&lrc_path);
        let _ = std::fs::remove_dir(&temp_dir);
    }

    #[test]
    fn test_read_sidecar_lrc_ignores_streams_and_empty() {
        assert_eq!(read_sidecar_lrc(""), None);
        assert_eq!(read_sidecar_lrc("   "), None);
        assert_eq!(read_sidecar_lrc("yt:dQw4w9WgXcQ"), None);
        assert_eq!(read_sidecar_lrc("https://example.com/audio.mp3"), None);
    }

    #[test]
    fn test_parse_lrc_content_synced() {
        let content = "[ar:Singer]\n[ti:Song Title]\n[00:12.34]First lyric line\n[00:15.50]Second lyric line";
        let (synced, plain) = parse_lrc_content(content);
        assert_eq!(synced.as_deref(), Some(content));
        assert_eq!(plain.as_deref(), Some("First lyric line\nSecond lyric line"));
    }

    #[test]
    fn test_parse_lrc_content_plain() {
        let content = "Just some plain text lyrics\nWithout timestamps\nAnother line";
        let (synced, plain) = parse_lrc_content(content);
        assert_eq!(synced, None);
        assert_eq!(plain.as_deref(), Some(content));
    }

    #[test]
    fn test_extract_ai_aligner_error_summary_filters_tqdm_and_ffmpeg_noise() {
        let stderr = concat!(
            "0%| | 0.00/139M [00:00<?, ?iB/s]\r",
            "12%|█ | 16.0M/139M [00:05<00:35, 3.51MiB/s]\n",
            "UserWarning: FP16 is not supported on CPU; using FP32 instead\n",
            "  warnings.warn(\"FP16 is not supported on CPU; using FP32 instead\")\n",
            "Language not provided. Auto-detecting language...\n",
            "Detected language: en\n",
            "ERROR during transcription: No module named 'packaging'\n",
            "[aost#0:0/pcm_s16le @ 0x7fe] Error submitting a packet to the muxer: Broken pipe\n",
            "    Last message repeated 1 times\n",
            "[out#0/s16le @ 0x7fe] Error muxing a packet\n",
            "[out#0/s16le @ 0x7fe] Task finished with error: Broken pipe\n",
            "[out#0/s16le @ 0x7fe] Terminating thread with error: Broken pipe\n",
            "[out#0/s16le @ 0x7fe] Error writing trailer: Broken pipe\n",
            "[out#0/s16le @ 0x7fe] Error closing file: Broken pipe\n"
        );
        assert_eq!(
            extract_ai_aligner_error_summary("", stderr),
            "ERROR during transcription: No module named 'packaging'"
        );
    }
}
