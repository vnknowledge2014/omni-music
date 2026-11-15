use lofty::{
    file::{AudioFile, TaggedFileExt},
    picture::MimeType,
    probe::Probe,
    tag::{Accessor, TagExt},
};
use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri_plugin_dialog::DialogExt;

use crate::db::{self, DbState, Track};

// Rust's `rodio` (via symphonia) is compiled here with the "symphonia-aac"
// and "symphonia-isomp4" features (see Cargo.toml), so it can already
// *decode* m4a/aac audio — but the scanner previously never recognized
// those extensions, silently skipping such files during a library scan or
// filesystem-watch import.
pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "wav", "m4a", "aac", "ogg"];
const DEBOUNCE: Duration = Duration::from_millis(500);

/// Pick a library folder via the native dialog, scan it in parallel, and
/// persist every discovered track to the shared database. Returns the number
/// of tracks inserted/updated.
pub async fn scan_library_folder(
    app: tauri::AppHandle,
    state: tauri::State<'_, DbState>,
) -> Result<Option<(PathBuf, u32)>, String> {
    let dialog = app.dialog();
    let picked = dialog.file().blocking_pick_folder();

    let folder_path = match picked {
        Some(p) => p,
        None => return Ok(None),
    };

    let std_path: PathBuf = folder_path.into_path().map_err(|e| e.to_string())?;

    let path_clone = std_path.clone();
    let tracks = tauri::async_runtime::spawn_blocking(move || scan_library_path(&path_clone))
        .await
        .map_err(|e| format!("scan thread panicked: {}", e))?;

    let tracks = tracks?;
    let count = tracks.len() as u32;

    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    for track in tracks {
        if let Err(e) = db::insert_track(&conn, &track) {
            eprintln!("Failed to insert track {}: {}", track.file_path, e);
        }
    }

    Ok(Some((std_path, count)))
}

/// Parse a single audio file into the flat `Track` struct used by the rest of
/// the application. This is the only metadata parsing function; both the bulk
/// scanner and the filesystem watcher reuse it.
pub fn parse_track(path: &Path) -> Result<Track, String> {
    let file_path_str = path.to_string_lossy().to_string();
    let id = track_id_from_path(path);

    let tagged_file = Probe::open(path)
        .map_err(|e| format!("Failed to open file: {}", e))?
        .read()
        .map_err(|e| format!("Failed to read metadata: {}", e))?;

    let tag = tagged_file.primary_tag().or_else(|| tagged_file.first_tag());

    let (title, artist, album, cover_url, genre, year) = match tag {
        Some(t) => {
            let title = t
                .title()
                .as_ref()
                .map(|v| v.to_string())
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Unknown Title")
                        .to_string()
                });
            let artist = t
                .artist()
                .as_ref()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "Unknown Artist".to_string());
            let album = t
                .album()
                .as_ref()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "Unknown Album".to_string());
            let cover = t
                .pictures()
                .first()
                .map(|pic| {
                    save_cover_to_disk(pic.mime_type().unwrap_or(&MimeType::Jpeg), pic.data(), path)
                })
                // Empty string (not a remote placeholder URL) — Omni Music is
                // an offline-first local player, so the frontend renders its
                // own local fallback icon instead of depending on network
                // access just to show "no cover art".
                .unwrap_or_default();
            let genre = t.genre().as_deref().map(|v| v.to_string());
            let year = t.year();
            (title, artist, album, cover, genre, year)
        }
        None => {
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Unknown Title")
                .to_string();
            (
                title,
                "Unknown Artist".to_string(),
                "Unknown Album".to_string(),
                String::new(),
                None,
                None,
            )
        }
    };

    let duration = tagged_file.properties().duration().as_secs() as u32;

    Ok(Track {
        id,
        title,
        artist,
        album,
        duration,
        cover_url,
        file_path: file_path_str,
        is_favorite: false,
        play_count: 0,
        genre,
        source_type: db::SourceType::File,
        video_id: None,
        year,
    })
}

/// Recursively scan a library directory, parsing every supported audio file in
/// parallel via `rayon`. Errors for individual files are logged and skipped.
pub fn scan_library_path(path: &Path) -> Result<Vec<Track>, String> {
    let files: Vec<PathBuf> = walkdir::WalkDir::new(path)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| is_audio_file(p))
        .collect();

    let tracks: Vec<Track> = files
        .par_iter()
        .filter_map(|p| match parse_track(p) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("Failed to parse {}: {}", p.display(), e);
                None
            }
        })
        .collect();

    Ok(tracks)
}

/// Start a background filesystem watcher on `path` that keeps the SQLite
/// library in sync with new, modified, moved, and deleted audio files.
///
/// The watcher runs on its own thread and opens a dedicated SQLite connection
/// (WAL mode permits concurrent readers/writers). A debounce buffer prevents
/// repeated parse/insert storms while a file is being copied or touched.
pub fn start_library_watcher(
    app: tauri::AppHandle,
    paths: Vec<PathBuf>,
    db_path: PathBuf,
) -> Result<RecommendedWatcher, String> {
    let (tx, rx) = crossbeam_channel::unbounded::<notify::Result<Event>>();

    let mut watcher = RecommendedWatcher::new(
        move |res: notify::Result<Event>| {
            // A send failure only happens when the watcher thread has shut down,
            // which is harmless.
            let _ = tx.send(res);
        },
        Config::default(),
    )
    .map_err(|e| format!("failed to create watcher: {}", e))?;

    for path in &paths {
        watcher
            .watch(path, RecursiveMode::Recursive)
            .map_err(|e| format!("failed to watch {}: {}", path.display(), e))?;
    }

    let app_clone = app.clone();
    std::thread::spawn(move || {
        let conn = match db::open_db(&db_path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!(
                    "Watcher failed to open database at {}: {}",
                    db_path.display(),
                    e
                );
                return;
            }
        };

        let mut pending: HashMap<PathBuf, PendingKind> = HashMap::new();
        let mut deadlines: HashMap<PathBuf, Instant> = HashMap::new();

        loop {
            let timeout = deadlines
                .values()
                .map(|d| d.saturating_duration_since(Instant::now()))
                .min()
                .unwrap_or(Duration::from_secs(60));

            match rx.recv_timeout(timeout) {
                Ok(Ok(event)) => handle_event(event, &mut pending, &mut deadlines),
                Ok(Err(e)) => eprintln!("Watcher event error: {}", e),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }

            let now = Instant::now();
            let ready: Vec<(PathBuf, PendingKind)> = deadlines
                .iter()
                .filter(|(_, d)| **d <= now)
                .map(|(p, _)| (p.clone(), *pending.get(p).unwrap_or(&PendingKind::Add)))
                .collect();

            for (path, kind) in ready {
                pending.remove(&path);
                deadlines.remove(&path);
                process_pending_change(&conn, &path, kind, &app_clone);
            }
        }
    });

    Ok(watcher)
}

/// Non-public state carried by the background watcher for a path that has
/// recently changed. `Add` covers create/modify/rename-to; `Remove` covers
/// delete/rename-from.
#[derive(Clone, Copy)]
enum PendingKind {
    Add,
    Remove,
    ProcessMeta,
}

/// Inspect a raw `notify` event and schedule debounced work for any supported
/// audio paths.
fn handle_event(
    event: Event,
    pending: &mut HashMap<PathBuf, PendingKind>,
    deadlines: &mut HashMap<PathBuf, Instant>,
) {
    match event.kind {
        EventKind::Create(_)
        | EventKind::Modify(ModifyKind::Data(_))
        | EventKind::Modify(ModifyKind::Any) => {
            for path in event.paths {
                if is_audio_file(&path) {
                    pending.insert(path.clone(), PendingKind::Add);
                    deadlines.insert(path, Instant::now() + DEBOUNCE);
                } else if is_meta_json(&path) {
                    pending.insert(path.clone(), PendingKind::ProcessMeta);
                    deadlines.insert(path, Instant::now() + DEBOUNCE);
                }
            }
        }
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            for path in event.paths {
                // Do not check is_audio_file here because a directory might have been removed,
                // and we need to delete all tracks within it.
                pending.insert(path.clone(), PendingKind::Remove);
                deadlines.insert(path, Instant::now() + DEBOUNCE);
            }
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            for path in event.paths {
                if is_audio_file(&path) {
                    pending.insert(path.clone(), PendingKind::Add);
                    deadlines.insert(path, Instant::now() + DEBOUNCE);
                } else if is_meta_json(&path) {
                    pending.insert(path.clone(), PendingKind::ProcessMeta);
                    deadlines.insert(path, Instant::now() + DEBOUNCE);
                }
            }
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            // Treat the first path as the old location and the second as the new
            // location when two paths are present.
            if let [from, to] = event.paths.as_slice() {
                // Do not check is_audio_file for 'from' since it could be a directory rename
                pending.insert(from.clone(), PendingKind::Remove);
                deadlines.insert(from.clone(), Instant::now() + DEBOUNCE);

                if is_audio_file(to) {
                    pending.insert(to.clone(), PendingKind::Add);
                    deadlines.insert(to.clone(), Instant::now() + DEBOUNCE);
                } else if is_meta_json(to) {
                    pending.insert(to.clone(), PendingKind::ProcessMeta);
                    deadlines.insert(to.clone(), Instant::now() + DEBOUNCE);
                }
            } else {
                for path in event.paths {
                    if is_audio_file(&path) {
                        pending.insert(path.clone(), PendingKind::Add);
                        deadlines.insert(path, Instant::now() + DEBOUNCE);
                    } else if is_meta_json(&path) {
                        pending.insert(path.clone(), PendingKind::ProcessMeta);
                        deadlines.insert(path, Instant::now() + DEBOUNCE);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Execute one debounced filesystem change against the database.
fn process_pending_change(
    conn: &rusqlite::Connection,
    path: &Path,
    kind: PendingKind,
    app: &tauri::AppHandle,
) {
    match kind {
        PendingKind::Add => match parse_track(path) {
            Ok(track) => match db::insert_track(conn, &track) {
                Ok(_) => {
                    println!("Watcher added/updated track: {}", path.display());
                    crate::emit_all(app, "metadata_fixed", "track_added");
                }
                Err(e) => eprintln!("Watcher failed to insert {}: {}", path.display(), e),
            },
            Err(e) => eprintln!("Watcher failed to parse {}: {}", path.display(), e),
        },
        PendingKind::Remove => {
            let file_path = path.to_string_lossy().to_string();
            match db::delete_track_by_path(conn, &file_path) {
                Ok(true) => {
                    println!("Watcher removed track: {}", path.display());
                    crate::emit_all(app, "metadata_fixed", "track_deleted");
                }
                Ok(false) => {}
                Err(e) => eprintln!("Watcher failed to delete {}: {}", path.display(), e),
            }
        }
        PendingKind::ProcessMeta => {
            process_meta_json(path);
        }
    }
}

fn is_audio_file(path: &Path) -> bool {
    // Ignore audio files in the .raw intermediate directory
    if path.components().any(|c| c.as_os_str() == ".raw") {
        return false;
    }

    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn track_id_from_path(path: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.to_string_lossy().as_bytes());
    let hash = format!("{:x}", hasher.finalize());
    hash.chars().take(16).collect()
}

fn save_cover_to_disk(mime: &MimeType, data: &[u8], path: &Path) -> String {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let covers_dir = parent.join(".covers");
    if std::fs::create_dir_all(&covers_dir).is_err() {
        return String::new();
    }

    let ext = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if data.starts_with(b"\xFF\xD8\xFF") {
        "jpg"
    } else if data.starts_with(b"RIFF") && data.len() > 11 && &data[8..12] == b"WEBP" {
        "webp"
    } else if data.starts_with(b"GIF8") {
        "gif"
    } else {
        match mime {
            MimeType::Jpeg => "jpg",
            MimeType::Png => "png",
            MimeType::Gif => "gif",
            MimeType::Bmp => "bmp",
            _ => "jpg",
        }
    };

    let mut hasher = Sha256::new();
    hasher.update(data);
    let hash = format!("{:x}", hasher.finalize());
    let filename = format!("{}.{}", &hash[0..16], ext);
    let cover_path = covers_dir.join(filename);

    if !cover_path.exists() {
        let _ = std::fs::write(&cover_path, data);
    }

    format!("asset://localhost{}", cover_path.to_string_lossy())
}

fn is_meta_json(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e == "json")
        .unwrap_or(false)
        && path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .ends_with(".meta.json")
}

#[derive(serde::Deserialize)]
struct TrackMeta {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    // year is deserialized from .meta.json but not yet stored in the DB schema.
    genre: Option<String>,
    #[allow(dead_code)]
    year: Option<u32>,
    cover_url: Option<String>,
}

fn process_meta_json(meta_path: &Path) {
    // Read the meta.json
    let content = match std::fs::read_to_string(meta_path) {
        Ok(c) => c,
        Err(_) => return,
    };
    let meta: TrackMeta = match serde_json::from_str(&content) {
        Ok(m) => m,
        Err(_) => return,
    };

    // Find the corresponding mp3 file
    let file_name = meta_path.file_name().unwrap().to_string_lossy();
    let id = file_name.replace(".meta.json", "");
    let mp3_path = meta_path.with_file_name(format!("{}.mp3", id));

    if !mp3_path.exists() {
        return;
    }

    // Apply ID3 tags using lofty
    let mut tagged_file = match Probe::open(&mp3_path).and_then(|p| p.read()) {
        Ok(f) => f,
        Err(_) => return,
    };

    let tag = match tagged_file.primary_tag_mut() {
        Some(t) => t,
        None => {
            if let Some(first_tag) = tagged_file.first_tag_mut() {
                first_tag
            } else {
                let tag_type = tagged_file.primary_tag_type();
                tagged_file.insert_tag(lofty::tag::Tag::new(tag_type));
                tagged_file.primary_tag_mut().unwrap()
            }
        }
    };

    if let Some(title) = &meta.title {
        tag.set_title(title.to_string());
    }
    if let Some(artist) = &meta.artist {
        tag.set_artist(artist.to_string());
    }
    if let Some(album) = &meta.album {
        tag.set_album(album.to_string());
    }
    if let Some(genre) = &meta.genre {
        tag.set_genre(genre.to_string());
    }

    // Download and attach cover art (SSRF-guarded + size-capped).
    if let Some(url) = &meta.cover_url {
        if !url.is_empty() {
            match crate::downloader::fetch_remote_image(url) {
                Ok(bytes) => {
                    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                        MimeType::Png
                    } else {
                        MimeType::Jpeg
                    };
                    tag.push_picture(lofty::picture::Picture::new_unchecked(
                        lofty::picture::PictureType::CoverFront,
                        Some(mime),
                        None,
                        bytes,
                    ));
                }
                Err(e) => eprintln!("Skipping meta.json cover {}: {}", url, e),
            }
        }
    }

    if let Err(e) = tag.save_to_path(&mp3_path, lofty::config::WriteOptions::default()) {
        eprintln!("Failed to save ID3 tags for {}: {}", mp3_path.display(), e);
        return;
    }

    // Move the file
    let library_dir = meta_path.parent().unwrap().parent().unwrap();

    // Metadata in a .meta.json is untrusted input: replacing only "/" left
    // "..", "\\" and control characters intact, so a crafted file could move
    // the mp3 outside the library directory.
    use crate::downloader::sanitize_path_component;
    let artist_folder =
        sanitize_path_component(meta.artist.as_deref().unwrap_or(""), "Unknown Artist");
    let album_folder =
        sanitize_path_component(meta.album.as_deref().unwrap_or(""), "Unknown Album");
    let title_file = sanitize_path_component(meta.title.as_deref().unwrap_or(&id), &id);

    let target_dir = library_dir.join(&artist_folder).join(&album_folder);
    if let Err(e) = std::fs::create_dir_all(&target_dir) {
        eprintln!("Failed to create directory {}: {}", target_dir.display(), e);
        return;
    }

    let target_path = target_dir.join(format!("{}.mp3", title_file));
    if let Err(e) = std::fs::rename(&mp3_path, &target_path) {
        eprintln!("Failed to move file to {}: {}", target_path.display(), e);
        return;
    }

    println!(
        "Successfully processed and moved: {}",
        target_path.display()
    );

    // Cleanup
    let _ = std::fs::remove_file(meta_path);
    let info_json = meta_path.with_file_name(format!("{}.info.json", id));
    let raw_json = meta_path.with_file_name(format!("{}.raw.json", id));
    let _ = std::fs::remove_file(info_json);
    let _ = std::fs::remove_file(raw_json);
}

pub fn batch_edit_metadata(
    conn: &rusqlite::Connection,
    track_ids: Vec<String>,
    artist: Option<String>,
    album: Option<String>,
    genre: Option<String>,
) -> Result<(), String> {
    // First, collect all file paths
    let mut files_to_edit = vec![];
    for id in &track_ids {
        let mut stmt = conn
            .prepare("SELECT file_path FROM tracks WHERE id = ?1")
            .map_err(|e| e.to_string())?;
        if let Ok(path) = stmt.query_row(rusqlite::params![id], |row| row.get::<_, String>(0)) {
            files_to_edit.push(path);
        }
    }

    // Edit them using lofty
    for path_str in files_to_edit {
        let path = std::path::Path::new(&path_str);
        if !path.exists() {
            continue;
        }

        let mut tagged_file = match Probe::open(path).and_then(|p| p.read()) {
            Ok(f) => f,
            Err(_) => continue,
        };

        let tag = match tagged_file.primary_tag_mut() {
            Some(t) => t,
            None => {
                if let Some(first_tag) = tagged_file.first_tag_mut() {
                    first_tag
                } else {
                    let tag_type = tagged_file.primary_tag_type();
                    tagged_file.insert_tag(lofty::tag::Tag::new(tag_type));
                    tagged_file.primary_tag_mut().unwrap()
                }
            }
        };

        if let Some(ref a) = artist {
            tag.set_artist(a.clone());
        }
        if let Some(ref al) = album {
            tag.set_album(al.clone());
        }
        if let Some(ref g) = genre {
            tag.set_genre(g.clone());
        }

        let _ = tag.save_to_path(path, lofty::config::WriteOptions::default());

        // Re-index immediately. Relying on the filesystem watcher meant edits to
        // tracks outside a watched folder never reached the database, so the UI
        // kept showing stale artist/album/genre until a full rescan.
        if let Ok(track) = parse_track(path) {
            let _ = db::insert_track(conn, &track);
        }
    }

    Ok(())
}

pub fn single_edit_metadata(
    conn: &rusqlite::Connection,
    track_id: &str,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    genre: Option<String>,
    year: Option<u32>,
) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT file_path FROM tracks WHERE id = ?1")
        .map_err(|e| e.to_string())?;
    let path_str: String = stmt
        .query_row(rusqlite::params![track_id], |row| row.get(0))
        .map_err(|e| format!("Track not found in DB: {}", e))?;

    let path = std::path::Path::new(&path_str);
    if !path.exists() {
        return Err("File not found on disk".into());
    }

    let mut tagged_file = Probe::open(path)
        .and_then(|p| p.read())
        .map_err(|e| e.to_string())?;

    let tag = match tagged_file.primary_tag_mut() {
        Some(t) => t,
        None => {
            if let Some(first_tag) = tagged_file.first_tag_mut() {
                first_tag
            } else {
                let tag_type = tagged_file.primary_tag_type();
                tagged_file.insert_tag(lofty::tag::Tag::new(tag_type));
                tagged_file.primary_tag_mut().unwrap()
            }
        }
    };

    if let Some(ref t) = title {
        if !t.is_empty() {
            tag.set_title(t.clone());
        }
    }
    if let Some(ref a) = artist {
        if !a.is_empty() {
            tag.set_artist(a.clone());
        }
    }
    if let Some(ref al) = album {
        if !al.is_empty() {
            tag.set_album(al.clone());
        }
    }
    if let Some(ref g) = genre {
        if !g.is_empty() {
            tag.set_genre(g.clone());
        }
    }
    if let Some(y) = year {
        tag.set_year(y);
    }

    tag.save_to_path(path, lofty::config::WriteOptions::default())
        .map_err(|e| e.to_string())?;

    // Keep the database in sync with what we just wrote to disk (see above).
    if let Ok(updated) = parse_track(path) {
        let _ = db::insert_track(conn, &updated);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    // ── is_audio_file ─────────────────────────────────────────────────

    #[test]
    fn test_is_audio_file_mp3() {
        assert!(is_audio_file(Path::new("/music/song.mp3")));
    }

    #[test]
    fn test_is_audio_file_flac() {
        assert!(is_audio_file(Path::new("/music/song.flac")));
    }

    #[test]
    fn test_is_audio_file_wav() {
        assert!(is_audio_file(Path::new("/music/song.wav")));
    }

    #[test]
    fn test_is_audio_file_uppercase() {
        assert!(is_audio_file(Path::new("/music/song.MP3")));
    }

    #[test]
    fn test_is_audio_file_txt() {
        assert!(!is_audio_file(Path::new("/music/readme.txt")));
    }

    #[test]
    fn test_is_audio_file_jpg() {
        assert!(!is_audio_file(Path::new("/music/cover.jpg")));
    }

    #[test]
    fn test_is_audio_file_no_extension() {
        assert!(!is_audio_file(Path::new("/music/somefile")));
    }

    #[test]
    fn test_is_audio_file_raw_dir_excluded() {
        assert!(!is_audio_file(Path::new("/music/.raw/song.mp3")));
    }

    #[test]
    fn test_is_audio_file_nested_raw_excluded() {
        assert!(!is_audio_file(Path::new(
            "/music/downloads/.raw/track.flac"
        )));
    }

    // ── track_id_from_path ────────────────────────────────────────────

    #[test]
    fn test_track_id_deterministic() {
        let id1 = track_id_from_path(Path::new("/music/song.mp3"));
        let id2 = track_id_from_path(Path::new("/music/song.mp3"));
        assert_eq!(id1, id2, "same path should produce same ID");
    }

    #[test]
    fn test_track_id_different_paths() {
        let id1 = track_id_from_path(Path::new("/music/song_a.mp3"));
        let id2 = track_id_from_path(Path::new("/music/song_b.mp3"));
        assert_ne!(id1, id2, "different paths should produce different IDs");
    }

    #[test]
    fn test_track_id_length() {
        let id = track_id_from_path(Path::new("/some/very/long/path/to/a/song.mp3"));
        assert_eq!(id.len(), 16, "track ID should always be 16 chars");
    }

    #[test]
    fn test_track_id_hex_only() {
        let id = track_id_from_path(Path::new("/music/🎵.mp3"));
        assert!(
            id.chars().all(|c| c.is_ascii_hexdigit()),
            "track ID should only contain hex chars, got: {}",
            id
        );
    }

    // ── is_meta_json ──────────────────────────────────────────────────

    #[test]
    fn test_is_meta_json_true() {
        assert!(is_meta_json(Path::new("/music/track.meta.json")));
    }

    #[test]
    fn test_is_meta_json_false_plain_json() {
        assert!(!is_meta_json(Path::new("/music/track.json")));
    }

    #[test]
    fn test_is_meta_json_false_mp3() {
        assert!(!is_meta_json(Path::new("/music/track.mp3")));
    }

    #[test]
    fn test_is_meta_json_false_no_ext() {
        assert!(!is_meta_json(Path::new("/music/metadata")));
    }

    // ── scan_library_path ─────────────────────────────────────────────

    #[test]
    fn test_scan_library_path_empty_dir() {
        let dir = tempfile::tempdir().unwrap();
        let tracks = scan_library_path(dir.path()).unwrap();
        assert!(tracks.is_empty(), "empty directory should yield no tracks");
    }

    #[test]
    fn test_scan_library_path_ignores_non_audio() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("readme.txt"), "hello").unwrap();
        std::fs::write(dir.path().join("cover.jpg"), [0xFF, 0xD8]).unwrap();
        let tracks = scan_library_path(dir.path()).unwrap();
        assert!(tracks.is_empty(), "non-audio files should be ignored");
    }

    #[test]
    fn test_parse_track_reads_year_and_populates_albums_year() {
        let dir = tempfile::tempdir().unwrap();
        let audio_path = dir.path().join("year_test.wav");

        // Synthesize valid 44-byte PCM mono 44.1kHz WAV
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&40u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&88200u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&4u32.to_le_bytes());
        wav.extend_from_slice(&[0u8, 0, 0, 0]);
        std::fs::write(&audio_path, &wav).unwrap();

        // Tag the file with year 1999
        {
            use lofty::file::TaggedFileExt;
            use lofty::tag::{Accessor, TagExt};
            let mut tf = lofty::probe::Probe::open(&audio_path).unwrap().read().unwrap();
            let tag = match tf.primary_tag_mut() {
                Some(t) => t,
                None => {
                    let tag_type = tf.primary_tag_type();
                    tf.insert_tag(lofty::tag::Tag::new(tag_type));
                    tf.primary_tag_mut().unwrap()
                }
            };
            tag.set_title("Californication".into());
            tag.set_artist("Red Hot Chili Peppers".into());
            tag.set_album("Californication".into());
            tag.set_year(1999);
            tag.save_to_path(&audio_path, lofty::config::WriteOptions::default()).unwrap();
        }

        // 1. Verify parse_track extracts year 1999
        let track = parse_track(&audio_path).expect("parse_track should succeed");
        assert_eq!(track.year, Some(1999));

        // 2. Insert into database and verify albums.year is 1999
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::init_db(&conn).unwrap();
        crate::db::insert_track(&conn, &track).unwrap();

        let albums = crate::db::get_albums(&conn).unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Californication");
        assert_eq!(albums[0].year, Some(1999), "albums.year must be populated from lofty tag.year()");
    }
}
