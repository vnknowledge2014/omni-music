use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::Command;

/// Ordered list of candidate Python interpreters, as ABSOLUTE paths.
///
/// Absolute matters: a macOS GUI app launched from Finder inherits only a
/// minimal PATH (/usr/bin:/bin:/usr/sbin:/sbin), so returning a bare name like
/// "python3.13" resolved fine in a terminal and then failed to spawn in the
/// shipped app. asdf/pyenv/uv installs also live outside that PATH, so their
/// directories are enumerated explicitly.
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
                if !resolved.is_empty() {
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
    static OK: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if OK.get().is_some() {
        return Ok(());
    }

    if find_python_for_ai_sync().is_some() {
        let _ = OK.set(());
        return Ok(());
    }

    match find_python() {
        Some(py) => Err(format!(
            "Thiếu thư viện AI (stable-ts/torch). Cài bằng: {} -m pip install stable-ts torch. \
             Lưu ý macOS Intel (x86_64): torch chỉ có bản cho Python 3.8-3.12 (torch 2.2.2 là \
             bản cuối cùng), Python 3.13/3.14 không có wheel torch nào",
            py
        )),
        None => Err(
            "Không tìm thấy Python 3. Cài đặt tại https://python.org rồi chạy: \
             pip3 install stable-ts torch"
                .to_string(),
        ),
    }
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

    let base = api_base_url.trim_end_matches('/');
    let is_openai_compat = model.starts_with("openai/");

    let url = if is_openai_compat {
        if base.ends_with("/v1") {
            format!("{}/chat/completions", base)
        } else {
            format!("{}/v1/chat/completions", base)
        }
    } else {
        format!("{}/api/chat", base)
    };

    let actual_model = if model.starts_with("ollama/") {
        model.strip_prefix("ollama/").unwrap_or(model)
    } else if model.starts_with("openai/") {
        model.strip_prefix("openai/").unwrap_or(model)
    } else {
        model
    };

    let req_body = serde_json::json!({
        "model": actual_model,
        "messages": [
            { "role": "system", "content": "You are a precise lyrics matching assistant. Respond with only an ID number or 'none'." },
            { "role": "user", "content": prompt }
        ],
        "stream": false,
        "options": { "temperature": 0.0 }
    });

    let mut req_builder = client.post(&url).json(&req_body);
    if !api_key.trim().is_empty() {
        req_builder = req_builder.bearer_auth(api_key.trim());
    }

    let res = req_builder.send().map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        // LLM unavailable → fall back to heuristic
        log::warn!("AI lyrics picker unavailable, falling back to heuristic");
        return Ok(heuristic_pick(candidates, local_title, local_duration));
    }

    let raw_body = res.text().map_err(|e| e.to_string())?;
    // Previously only the Ollama shape (`message.content`) was read, so with an
    // OpenAI-compatible model the picker always saw "none" and gave up.
    // `parse_response_body` covers Ollama, OpenAI, Anthropic and SSE bodies.
    let response_text = match crate::llm_client::parse_response_body(&raw_body) {
        Ok((_, content)) => content.trim().to_string(),
        Err(e) => {
            log::warn!("AI lyrics picker returned an unparseable body: {}", e);
            return Ok(heuristic_pick(candidates, local_title, local_duration));
        }
    };
    if response_text.is_empty() {
        return Ok(heuristic_pick(candidates, local_title, local_duration));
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

    // If AI returned garbage, fall back to heuristic
    Ok(heuristic_pick(candidates, local_title, local_duration))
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

// ── Main fetch_lyrics (Tầng 1 — deterministic, called by frontend) ─────

#[tauri::command]
pub async fn fetch_lyrics(
    title: String,
    artist: String,
    duration: Option<f64>,
) -> Result<Option<Value>, String> {
    let client = reqwest::Client::new();

    let clean_title = clean_title_smart(&title, &artist);

    let clean_artist = if artist.to_lowercase() == "unknown artist" {
        ""
    } else {
        artist.trim()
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
                        return Ok(Some(lyrics));
                    }
                }
            }
        }
    }

    // 2. Fuzzy search + heuristic selection (duration-aware)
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
                    // Use heuristic to pick best match by duration
                    if let Some(best_id) = heuristic_pick(&candidates, &title, dur) {
                        // Find the original Value for this ID
                        for v in &results {
                            if v.get("id").and_then(|i| i.as_i64()) == Some(best_id) {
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
                            return Ok(Some(lyrics));
                        }
                    }
                }
            }
        }
    }

    Ok(None)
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

    // Convert asset URL to local path if necessary
    let mut local_audio_path = audio_path.clone();
    for prefix in &[
        "asset://localhost",
        "http://asset.localhost",
        "omni://localhost",
        "http://omni.localhost",
    ] {
        if local_audio_path.starts_with(prefix) {
            local_audio_path = local_audio_path.replace(prefix, "");
            break;
        }
    }
    // Decode URL encoding (convertFileSrc might encode it)
    local_audio_path = urlencoding::decode(&local_audio_path)
        .unwrap_or(std::borrow::Cow::Borrowed(&local_audio_path))
        .into_owned();

    // On Windows, the path might start with /C:/..., strip the leading slash
    if cfg!(windows)
        && local_audio_path.starts_with('/')
        && local_audio_path.chars().nth(2) == Some(':')
    {
        local_audio_path = local_audio_path[1..].to_string();
    }

    // Fail fast with an actionable message instead of spawning the whole script.
    check_ai_sync_available()?;

    let mut temp_lyrics_file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    write!(temp_lyrics_file, "{}", plain_lyrics).map_err(|e| e.to_string())?;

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
    let output = Command::new(python_bin)
        .arg(&script_path)
        .arg(local_audio_path)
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
}
