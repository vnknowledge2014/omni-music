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

// ── Smart title cleaner ────────────────────────────────────────────────

/// Improved title cleaning that handles both "Song - Extra" and "Artist - Song" patterns.
/// When the left side of " - " matches the artist, we take the right side (the actual song title).
pub fn clean_title_smart(title: &str, artist: &str) -> String {
    let mut clean = title.to_string();
    let lower_artist = artist.to_lowercase();

    // Step 1: Handle " - " separator smartly
    if let Some(dash_idx) = clean.find(" - ") {
        if dash_idx > 0 {
            let left = clean[..dash_idx].trim();
            let right = clean[dash_idx + 3..].trim();

            // If the left part matches the artist → title is the right part
            // e.g. "DJ Snake - Let Me Love You (Official Video) ft. Justin Bieber"
            //       left="DJ Snake" ≈ artist → take right="Let Me Love You (Official Video) ft. Justin Bieber"
            let left_lower = left.to_lowercase();
            let artist_matches = !lower_artist.is_empty()
                && (left_lower == lower_artist
                    || lower_artist.contains(&left_lower)
                    || left_lower.contains(&lower_artist));

            if artist_matches && !right.is_empty() {
                clean = right.to_string();
            } else {
                // Normal case: "Song Title - Extra Info" → keep left
                clean = left.to_string();
            }
        }
    }

    // Step 2: Strip other separators — "(", "[", "ft.", "feat.", "|", etc.
    let separators = [
        " | ", " / ", "「", "【", "(", "[", " ft.", " ft ", " feat.", " feat ",
    ];
    clean = truncate_at_first_marker(&clean, &separators);

    // Step 3: Strip trailing noise words
    let trailing_markers = [
        " remix",
        " audio",
        " lyrics",
        " video",
        " official",
        " mp3",
        " 320kbps",
        " lossless",
    ];
    truncate_at_first_marker(&clean, &trailing_markers)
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
    // If only one candidate, just return it
    if candidates.len() == 1 {
        return Ok(Some(candidates[0].id));
    }

    // Fast Path: System-1 Decision Model (`OmniS1Backend` / calibrated estimator)
    // Evaluates all candidates in a single forward pass with calibrated probabilities and entropy confidence.
    let active_s1 = crate::app_settings::cached_active_s1_backend();
    let sys1 = crate::system_one::pick_best_lyrics_candidate_with_backend(
        candidates,
        local_title,
        local_artist,
        local_duration,
        active_s1.as_deref(),
        None,
    );
    if sys1.valid_match_probability >= 0.68 && sys1.choice_confidence >= 0.35 {
        if let Some(picked_id) = sys1.picked_id {
            log::info!(
                "System-1 lyrics picker selected candidate {} (conf={:.3}, valid_prob={:.3}, backend={})",
                picked_id,
                sys1.choice_confidence,
                sys1.valid_match_probability,
                sys1.backend
            );
            return Ok(Some(picked_id));
        }
    }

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
        // LLM unavailable → fall back to System-1 / heuristic
        log::warn!("AI lyrics picker unavailable, falling back to System-1 / heuristic");
        return Ok(sys1
            .picked_id
            .or_else(|| heuristic_pick(candidates, local_title, local_duration)));
    }

    let raw_body = res.text().map_err(|e| e.to_string())?;
    // Previously only the Ollama shape (`message.content`) was read, so with an
    // OpenAI-compatible model the picker always saw "none" and gave up.
    // `parse_response_body` covers Ollama, OpenAI, Anthropic and SSE bodies.
    let response_text = match crate::llm_client::parse_response_body(&raw_body) {
        Ok((_, content)) => content.trim().to_string(),
        Err(e) => {
            log::warn!("AI lyrics picker returned an unparseable body: {}", e);
            return Ok(sys1
                .picked_id
                .or_else(|| heuristic_pick(candidates, local_title, local_duration)));
        }
    };
    if response_text.is_empty() {
        return Ok(sys1
            .picked_id
            .or_else(|| heuristic_pick(candidates, local_title, local_duration)));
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

    // If AI returned garbage, fall back to System-1 / heuristic
    Ok(sys1
        .picked_id
        .or_else(|| heuristic_pick(candidates, local_title, local_duration)))
}

/// Simple heuristic: pick candidate with synced lyrics + closest duration.
/// Filters out remix/live/acoustic unless title contains those words.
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

// ── Main fetch_lyrics (3-Tier Priority Waterfall) ───────────────────────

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
    let clean_title = clean_title_smart(&title, &artist);

    let clean_artist = if artist.to_lowercase() == "unknown artist" {
        ""
    } else {
        artist.trim()
    };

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
                "source": "local_sidecar"
            })));
        }
    }

    // ── Tier 2: SQLite track_lyrics table ───────────────────────────────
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

            let db_lyrics = match db_lyrics {
                Some(rec) => Some(rec),
                None => {
                    if !clean_title.is_empty() && !clean_artist.is_empty() {
                        crate::db::get_track_lyrics_by_title_artist(&conn, &clean_title, clean_artist)
                            .ok()
                            .flatten()
                    } else {
                        None
                    }
                }
            };

            if let Some(rec) = db_lyrics {
                let (synced, plain) = parse_lrc_content(&rec.lrc_content);
                return Ok(Some(serde_json::json!({
                    "id": 0,
                    "trackName": rec.title.unwrap_or_else(|| title.clone()),
                    "artistName": rec.artist.unwrap_or_else(|| artist.clone()),
                    "syncedLyrics": synced,
                    "plainLyrics": plain,
                    "source": rec.source
                })));
            }
        }
    }

    // ── Tier 3: LRCLIB API fetch with Auto-Caching into SQLite ──────────
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let cache_to_db = |lyrics_val: &Value| {
        if let Some(ref tid) = track_id {
            let tid_clean = tid.trim();
            if !tid_clean.is_empty() {
                let lrc_content = lyrics_val
                    .get("syncedLyrics")
                    .and_then(|v| v.as_str())
                    .or_else(|| lyrics_val.get("plainLyrics").and_then(|v| v.as_str()));
                if let Some(content) = lrc_content {
                    if let Some(db_state) = db_state {
                        if let Ok(conn) = db_state.writer() {
                            let _ = crate::db::save_track_lyrics(
                                &conn,
                                tid_clean,
                                Some(&title),
                                Some(&artist),
                                content,
                                "lrclib",
                            );
                        }
                    }
                }
            }
        }
    };

    // 1. Exact match with duration (most accurate — lrclib matches ±2s)
    if !clean_artist.is_empty() {
        let mut url_get = format!(
            "https://lrclib.net/api/get?track_name={}&artist_name={}",
            urlencoding::encode(&clean_title),
            urlencoding::encode(clean_artist)
        );
        if let Some(dur) = duration {
            url_get.push_str(&format!("&duration={}", dur.round() as i64));
        }

        if let Ok(res) = client
            .get(&url_get)
            .header("User-Agent", LRCLIB_USER_AGENT)
            .send()
            .await
        {
            if res.status() == 200 {
                if let Ok(lyrics) = res.json::<Value>().await {
                    if lyrics
                        .get("syncedLyrics")
                        .and_then(|v| v.as_str())
                        .is_some()
                        || lyrics.get("plainLyrics").and_then(|v| v.as_str()).is_some()
                    {
                        cache_to_db(&lyrics);
                        return Ok(Some(lyrics));
                    }
                }
            }
        }
    }

    // 2. Fuzzy search + System-1 / heuristic selection (duration-aware)
    let search_query = if clean_artist.is_empty() {
        clean_title.clone()
    } else {
        format!("{} {}", clean_title, clean_artist)
    };

    let url_search = format!(
        "https://lrclib.net/api/search?q={}",
        urlencoding::encode(&search_query)
    );

    if let Ok(res) = client
        .get(&url_search)
        .header("User-Agent", LRCLIB_USER_AGENT)
        .send()
        .await
    {
        if res.status() == 200 {
            if let Ok(results) = res.json::<Vec<Value>>().await {
                let candidates: Vec<LrcCandidate> = results
                    .iter()
                    .filter_map(LrcCandidate::from_value)
                    .filter(|c| c.has_synced || c.has_plain)
                    .collect();

                if let Some(dur) = duration {
                    // Use System-1 calibrated decision first, falling back to heuristic.
                    // Offload onto blocking pool because System-1 remote probing uses a
                    // synchronous client that must not park tokio HTTP workers.
                    let sys1_candidates = candidates.clone();
                    let sys1_title = clean_title.clone();
                    let sys1_artist = clean_artist.to_string();
                    let best_id = tokio::task::spawn_blocking(move || {
                        let active_s1 = crate::app_settings::cached_active_s1_backend();
                        crate::system_one::pick_best_lyrics_candidate_with_backend(
                            &sys1_candidates,
                            &sys1_title,
                            &sys1_artist,
                            dur,
                            active_s1.as_deref(),
                            None,
                        )
                        .picked_id
                    })
                    .await
                    .ok()
                    .flatten()
                    .or_else(|| heuristic_pick(&candidates, &title, dur));

                    if let Some(best_id) = best_id {
                        // Find the original Value for this ID
                        for v in &results {
                            if v.get("id").and_then(|i| i.as_i64()) == Some(best_id) {
                                cache_to_db(v);
                                return Ok(Some(v.clone()));
                            }
                        }
                    }
                }

                // Heuristic failed or no duration → return first result with lyrics
                for v in &results {
                    if v.get("syncedLyrics").and_then(|s| s.as_str()).is_some()
                        || v.get("plainLyrics").and_then(|s| s.as_str()).is_some()
                    {
                        cache_to_db(v);
                        return Ok(Some(v.clone()));
                    }
                }
            }
        }
    }

    // 3. Title-only fallback
    if !clean_artist.is_empty() {
        let title_only_url = format!(
            "https://lrclib.net/api/search?q={}",
            urlencoding::encode(&clean_title)
        );

        if let Ok(res) = client
            .get(&title_only_url)
            .header("User-Agent", LRCLIB_USER_AGENT)
            .send()
            .await
        {
            if res.status() == 200 {
                if let Ok(results) = res.json::<Vec<Value>>().await {
                    for lyrics in results {
                        if lyrics
                            .get("syncedLyrics")
                            .and_then(|v| v.as_str())
                            .is_some()
                            || lyrics.get("plainLyrics").and_then(|v| v.as_str()).is_some()
                        {
                            cache_to_db(&lyrics);
                            return Ok(Some(lyrics));
                        }
                    }
                }
            }
        }
    }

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
    let tid = track_id.trim();
    if tid.is_empty() {
        return Err("track_id cannot be empty".to_string());
    }
    let content = lrc_content.trim();
    if content.is_empty() {
        return Err("lrc_content cannot be empty".to_string());
    }
    let src = source.unwrap_or("user");
    crate::db::save_track_lyrics(conn, tid, title, artist, content, src)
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
    use std::io::Write;
    use std::process::Command;
    use tauri::Manager;

    // Fail fast with an actionable message instead of spawning the whole script.
    check_ai_sync_available()?;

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

    // Run Whisper forced-alignment on a blocking thread so we never stall Tauri's async executor.
    tokio::task::spawn_blocking(move || {
        let mut temp_lyrics_file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        write!(temp_lyrics_file, "{}", plain_lyrics).map_err(|e| e.to_string())?;

        let output = Command::new(python_bin)
            .arg(&script_path)
            .arg(&resolved_audio_path)
            .arg(temp_lyrics_file.path())
            .output()
            .map_err(|e| format!("Failed to execute python3: {}", e))?;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if output.status.success() {
            let trimmed = stdout.trim().to_string();
            if trimmed.is_empty() {
                return Err(format!(
                    "AI Alignment thất bại: Kết quả trả về trống.\n{}",
                    stderr
                ));
            }
            return Ok(trimmed);
        }

        if stderr.contains("Missing stable-ts") || stdout.contains("Missing stable-ts") {
            return Err("Thiếu thư viện AI. Vui lòng mở Terminal và chạy lệnh: pip3.11 install stable-ts torch --break-system-packages".to_string());
        }

        Err(format!("AI Alignment thất bại: {}\n{}", stdout, stderr))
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
            assert!(
                candidate.starts_with('/'),
                "candidate must be absolute, got: {}",
                candidate
            );
            assert!(std::path::Path::new(&candidate).exists());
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
        // When artist is empty/unknown, don't try to match
        assert_eq!(clean_title_smart("Artist - Song Title", ""), "Artist");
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
}
