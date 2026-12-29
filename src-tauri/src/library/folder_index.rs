//! A saved list of the folders with photos on the phone, for the folder browser.
//!
//! Only the folders inside "home" folders are saved: top-level folders the user chose. Others can be
//! opened, but aren't searched.
//!
//! Listing a folder is slow on Android, because the system looks up every file in it. Asking for a
//! folder's modification time is fast. So the list is filled from Android's media index, and a folder
//! is only read when it has to be: when its modification time differs, which adding or removing
//! something in it causes, or when the media index reports changes in it. The second check is for
//! memory cards, because PCs and cameras don't always update a folder's time.
//! The folder being looked at is always read again, so it is never out of date.

use crate::decode::formats::is_supported_image_file;
use crate::platform::storage::{self, IndexedFolder, Volume};
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

const SCHEMA_VERSION: i64 = 2;

/// `checked` is the folder's modification time when it was read, or 0 if it has to be read (again).
/// `photos` is NULL until the folder was read once.
const SCHEMA: &str = "
    DROP TABLE IF EXISTS folders;
    DROP TABLE IF EXISTS volumes;
    CREATE TABLE folders (
        path TEXT PRIMARY KEY,
        parent TEXT NOT NULL,
        name TEXT NOT NULL,
        checked INTEGER NOT NULL DEFAULT 0,
        photos INTEGER
    ) WITHOUT ROWID;
    CREATE INDEX folders_parent ON folders (parent);
    CREATE TABLE volumes (path TEXT PRIMARY KEY, version TEXT NOT NULL, generation INTEGER NOT NULL);
";

/// The names of the home folders on each volume the user chose them for, as a JSON list.
const HOMES_SCHEMA: &str =
    "CREATE TABLE IF NOT EXISTS homes (volume TEXT PRIMARY KEY, names TEXT NOT NULL)";
/// Home folders until the user chooses.
const DEFAULT_HOMES: [&str; 3] = ["DCIM", "Pictures", "Download"];

/// Folders that are read at the same time.
const BATCH: usize = 32;
/// Two changes this close together can leave the same modification time.
const TIME_RESOLUTION: Duration = Duration::from_secs(3);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const MAX_RESULTS: usize = 200;

static DB: OnceLock<Mutex<Connection>> = OnceLock::new();
/// Changes when the running scan has to stop.
static SCAN: AtomicU64 = AtomicU64::new(0);
/// Held while scanning, so only one scan runs at a time.
static SCANNING: Mutex<()> = Mutex::new(());
/// The paths of the home folders on the volumes that are there now.
static HOMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Reads the user is waiting for. The scan pauses for them, because memory cards are slow.
static WAITED_FOR: AtomicUsize = AtomicUsize::new(0);

struct Waiting;

impl Waiting {
    fn start() -> Self {
        WAITED_FOR.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITED_FOR.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderEntry {
    path: String,
    name: String,
    /// Photos directly in the folder. `None` if it wasn't read yet.
    photos: Option<i64>,
    folders: i64,
}

#[derive(Serialize)]
pub struct FolderContent {
    /// `None` if the folder wasn't read yet.
    photos: Option<i64>,
    folders: Vec<FolderEntry>,
}

#[derive(Clone, Serialize)]
pub struct Places {
    volumes: Vec<Volume>,
    homes: Vec<String>,
}

#[derive(Clone, Serialize)]
struct Progress {
    folders: usize,
    done: bool,
}

struct Listing {
    checked: i64,
    photos: i64,
    subfolders: Vec<String>,
}

enum Check {
    Unchanged,
    Gone,
    Read(Listing),
}

fn db(app_handle: &AppHandle) -> Result<MutexGuard<'static, Connection>, String> {
    static OPENING: Mutex<()> = Mutex::new(());
    if DB.get().is_none() {
        let _opening = OPENING.lock().unwrap_or_else(|e| e.into_inner());
        if DB.get().is_none() {
            let dir = app_handle
                .path()
                .app_data_dir()
                .map_err(|e| e.to_string())?;
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let conn = open(&dir.join("folders.db")).map_err(|e| e.to_string())?;
            let _ = DB.set(Mutex::new(conn));
        }
    }
    Ok(DB
        .get()
        .expect("just set")
        .lock()
        .unwrap_or_else(|e| e.into_inner()))
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version != SCHEMA_VERSION {
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    conn.execute_batch(HOMES_SCHEMA)?;
    Ok(conn)
}

/// Folders without photos of the user, or that Android doesn't let apps read.
fn is_ignored(parent: &str, name: &str) -> bool {
    let lower = name.to_lowercase();
    matches!(
        lower.as_str(),
        ".thumbnails" | "system volume information" | "$recycle.bin" | "lost.dir"
    ) || lower.starts_with(".trash")
        || (parent.ends_with("/Android") && matches!(lower.as_str(), "data" | "obb"))
}

fn modified(path: &Path) -> Option<i64> {
    let time = fs::metadata(path)
        .ok()
        .filter(|meta| meta.is_dir())?
        .modified()
        .ok()?;
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    Some((since_epoch.as_nanos() as i64).max(1))
}

/// Reads one folder. Only needs the names and types of its files, which is fast on memory cards too.
fn read(path: &str, modified: i64) -> Listing {
    let mut photos = 0;
    let mut subfolders = Vec::new();
    match fs::read_dir(path) {
        Ok(entries) => {
            for entry in entries.filter_map(Result::ok) {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let name = entry.file_name();
                if file_type.is_dir() {
                    if let Some(name) = name.to_str().filter(|name| !is_ignored(path, name)) {
                        subfolders.push(name.to_string());
                    }
                } else if file_type.is_file() && is_supported_image_file(&name) {
                    photos += 1;
                }
            }
        }
        Err(e) => log::warn!("Could not read folder {}: {}", path, e),
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as i64;
    let settled = now - modified > TIME_RESOLUTION.as_nanos() as i64;
    Listing {
        checked: if settled { modified } else { 0 },
        photos,
        subfolders,
    }
}

/// Times from the media index are in whole seconds.
fn is_same_time(modified: i64, checked: i64) -> bool {
    const SECOND: i64 = 1_000_000_000;
    modified == checked || (checked % SECOND == 0 && modified / SECOND == checked / SECOND)
}

fn check(path: &str, checked: i64) -> Check {
    match modified(Path::new(path)) {
        None => Check::Gone,
        Some(modified) if is_same_time(modified, checked) => Check::Unchanged,
        Some(modified) => Check::Read(read(path, modified)),
    }
}

/// The range of paths inside a folder: '0' is the character after '/'.
fn inside(path: &str) -> (String, String) {
    (format!("{path}/"), format!("{path}0"))
}

fn is_inside(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn homes() -> Vec<String> {
    HOMES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn is_in_home(path: &str) -> bool {
    homes().iter().any(|home| is_inside(path, home))
}

/// Looks up which home folders the user chose, and which of those are there.
fn find_homes(app_handle: &AppHandle, volumes: &[Volume]) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for volume in volumes {
        let chosen: Option<String> = db(app_handle)?
            .query_row(
                "SELECT names FROM homes WHERE volume = ?1",
                [&volume.path],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let chosen: Option<Vec<String>> =
            chosen.and_then(|names| serde_json::from_str(&names).ok());
        let is_home = |name: &str| match &chosen {
            Some(names) => names.iter().any(|chosen| chosen == name),
            None => DEFAULT_HOMES
                .iter()
                .any(|home| home.eq_ignore_ascii_case(name)),
        };
        let names = read(&volume.path, 0).subfolders;
        found.extend(
            names
                .iter()
                .filter(|name| is_home(name))
                .map(|name| format!("{}/{name}", volume.path)),
        );
    }
    *HOMES.lock().unwrap_or_else(|e| e.into_inner()) = found.clone();
    Ok(found)
}

fn remove(tx: &Transaction, path: &str) -> rusqlite::Result<()> {
    let (from, to) = inside(path);
    tx.prepare_cached("DELETE FROM folders WHERE path = ?1 OR (path > ?2 AND path < ?3)")?
        .execute(params![path, from, to])?;
    Ok(())
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Saves what was read and returns the subfolders that weren't known before.
fn save(tx: &Transaction, path: &str, listing: &Listing) -> rusqlite::Result<Vec<String>> {
    let (parent, name) = split(path);
    tx.prepare_cached(
        "INSERT INTO folders (path, parent, name, checked, photos) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (path) DO UPDATE SET checked = excluded.checked, photos = excluded.photos",
    )?
    .execute(params![path, parent, name, listing.checked, listing.photos])?;
    let known: HashSet<String> = tx
        .prepare_cached("SELECT name FROM folders WHERE parent = ?1")?
        .query_map([path], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let current: HashSet<&str> = listing.subfolders.iter().map(String::as_str).collect();
    for gone in known.iter().filter(|name| !current.contains(name.as_str())) {
        remove(tx, &format!("{path}/{gone}"))?;
    }
    let mut added = Vec::new();
    for name in current.into_iter().filter(|name| !known.contains(*name)) {
        let child = format!("{path}/{name}");
        tx.prepare_cached(
            "INSERT OR IGNORE INTO folders (path, parent, name) VALUES (?1, ?2, ?3)",
        )?
        .execute([child.as_str(), path, name])?;
        added.push(child);
    }
    Ok(added)
}

/// Adds a folder and the ones it is in, if they aren't known yet. Returns false for ignored ones.
fn add(tx: &Transaction, home: &str, folder: &str) -> rusqlite::Result<bool> {
    let mut parent = split(home).0.to_string();
    for name in folder[parent.len()..].split('/').skip(1) {
        if is_ignored(&parent, name) {
            return Ok(false);
        }
        let path = format!("{parent}/{name}");
        tx.prepare_cached(
            "INSERT OR IGNORE INTO folders (path, parent, name) VALUES (?1, ?2, ?3)",
        )?
        .execute([&path, &parent, name])?;
        parent = path;
    }
    Ok(true)
}

/// Saves a folder from the media index. Its time tells later whether that is still right.
fn save_indexed(tx: &Transaction, folder: &IndexedFolder) -> rusqlite::Result<()> {
    let photos: i64 = folder
        .extensions
        .iter()
        .filter(|(extension, _)| is_supported_image_file(format!("a.{extension}")))
        .map(|(_, count)| count)
        .sum();
    tx.prepare_cached("UPDATE folders SET checked = ?2, photos = ?3 WHERE path = ?1")?
        .execute(params![
            folder.path,
            folder.modified * 1_000_000_000,
            photos
        ])?;
    Ok(())
}

/// Asks Android's media index what changed in the home folders of a volume since the last scan, or
/// for everything in them the first time.
fn use_media_index(app_handle: &AppHandle, volume: &Volume, homes: &[&str]) -> Result<(), String> {
    let Some(media_name) = &volume.media_name else {
        return Ok(());
    };
    let last: Option<(String, i64)> = {
        let conn = db(app_handle)?;
        let mut is_new = false;
        for home in homes {
            is_new |= !conn
                .prepare_cached("SELECT 1 FROM folders WHERE path = ?1")
                .and_then(|mut query| query.exists([home]))
                .map_err(|e| e.to_string())?;
        }
        conn.query_row(
            "SELECT version, generation FROM volumes WHERE path = ?1",
            [&volume.path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .filter(|_| !is_new)
    };
    let version = last.as_ref().map(|(version, _)| version.as_str());
    let generation = last.as_ref().map_or(0, |(_, generation)| *generation);
    let changes = storage::media_changes(app_handle, media_name, homes, version, generation)?;

    let mut conn = db(app_handle)?;
    let saved = (|| {
        let tx = conn.transaction()?;
        let home_of = |folder: &str| homes.iter().find(|home| is_inside(folder, home));
        for folder in changes.index.iter().flatten() {
            if let Some(home) = home_of(&folder.path)
                && add(&tx, home, &folder.path)?
            {
                save_indexed(&tx, folder)?;
            }
        }
        for folder in &changes.changed {
            if let Some(home) = home_of(folder)
                && add(&tx, home, folder)?
            {
                tx.prepare_cached("UPDATE folders SET checked = 0 WHERE path = ?1")?
                    .execute([folder])?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO volumes (path, version, generation) VALUES (?1, ?2, ?3)",
            params![volume.path, changes.version, changes.generation],
        )?;
        tx.commit()
    })();
    saved.map_err(|e: rusqlite::Error| e.to_string())
}

/// Checks a folder and everything in it, and reads what changed. Folders that are known to need it
/// come first, because even asking for the others' times can take a minute on a memory card, when
/// Android doesn't have them in memory anymore. What was read is saved as it goes, so a scan that is
/// stopped continues where it was.
fn scan(
    app_handle: &AppHandle,
    root: &str,
    is_stopped: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(usize),
) -> Result<(usize, usize), String> {
    if modified(Path::new(root)).is_none() {
        return Err(format!("Could not open {root}"));
    }
    let mut queue: VecDeque<(String, i64)> = {
        let (from, to) = inside(root);
        db(app_handle)?
            .prepare_cached(
                "SELECT path, checked FROM folders
                 WHERE path = ?1 OR (path > ?2 AND path < ?3)
                 ORDER BY checked <> 0, path",
            )
            .and_then(|mut query| {
                query
                    .query_map(params![root, from, to], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?
                    .collect()
            })
            .map_err(|e| e.to_string())?
    };
    if !queue.iter().any(|(path, _)| path == root) {
        queue.push_front((root.to_string(), 0));
    }
    let (mut checked, mut read_again) = (0, 0);
    while !queue.is_empty() && !is_stopped() {
        if WAITED_FOR.load(Ordering::Relaxed) > 0 {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let batch: Vec<(String, i64)> = queue.drain(..queue.len().min(BATCH)).collect();
        let results: Vec<(String, Check)> = batch
            .into_par_iter()
            .map(|(path, known)| {
                let result = check(&path, known);
                (path, result)
            })
            .collect();
        checked += results.len();
        if results
            .iter()
            .any(|(_, result)| !matches!(result, Check::Unchanged))
        {
            let mut conn = db(app_handle)?;
            let saved = (|| {
                let tx = conn.transaction()?;
                for (path, result) in &results {
                    match result {
                        Check::Unchanged => {}
                        Check::Gone => remove(&tx, path)?,
                        Check::Read(listing) => {
                            read_again += 1;
                            let added = save(&tx, path, listing)?;
                            for path in added {
                                queue.push_front((path, 0));
                            }
                        }
                    }
                }
                tx.commit()
            })();
            saved.map_err(|e: rusqlite::Error| e.to_string())?;
        }
        on_progress(checked);
    }
    Ok((checked, read_again))
}

fn progress_reporter(app_handle: &AppHandle) -> impl FnMut(usize) + '_ {
    let mut last = Instant::now();
    move |folders| {
        if last.elapsed() >= PROGRESS_INTERVAL {
            last = Instant::now();
            let progress = Progress {
                folders,
                done: false,
            };
            let _ = app_handle.emit("folder-scan-progress", progress);
        }
    }
}

fn entries(conn: &Connection, filter: &str, values: &[String]) -> Result<Vec<FolderEntry>, String> {
    let sql = format!(
        "SELECT path, name, photos, (SELECT count(*) FROM folders c WHERE c.parent = f.path)
         FROM folders f WHERE {filter}"
    );
    conn.prepare_cached(&sql)
        .and_then(|mut query| {
            query
                .query_map(rusqlite::params_from_iter(values), |row| {
                    Ok(FolderEntry {
                        path: row.get(0)?,
                        name: row.get(1)?,
                        photos: row.get(2)?,
                        folders: row.get(3)?,
                    })
                })?
                .collect()
        })
        .map_err(|e| e.to_string())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

/// Returns the storage volumes and home folders, and brings the saved folders up to date in the background.
#[tauri::command]
pub async fn start_folder_scan(app_handle: AppHandle) -> Result<Places, String> {
    let id = SCAN.fetch_add(1, Ordering::Relaxed) + 1;
    let app = app_handle.clone();
    let places = blocking(move || {
        let volumes = storage::volumes(&app)?;
        let homes = find_homes(&app, &volumes)?;
        Ok(Places { volumes, homes })
    })
    .await?;
    let to_scan = places.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _scanning = SCANNING.lock().unwrap_or_else(|e| e.into_inner());
        let is_stopped = || SCAN.load(Ordering::Relaxed) != id;
        let start = Instant::now();
        let mut report = progress_reporter(&app_handle);
        let (mut total, mut total_read) = (0, 0);
        // The index comes first: it fills an empty list at once.
        for volume in &to_scan.volumes {
            let homes: Vec<&str> = to_scan
                .homes
                .iter()
                .map(String::as_str)
                .filter(|home| is_inside(home, &volume.path))
                .collect();
            if is_stopped() || homes.is_empty() {
                continue;
            }
            if let Err(e) = use_media_index(&app_handle, volume, &homes) {
                log::warn!("Could not use the media index of {}: {}", volume.path, e);
            }
        }
        let indexed = start.elapsed();
        let _ = app_handle.emit(
            "folder-scan-progress",
            Progress {
                folders: 0,
                done: false,
            },
        );
        for home in &to_scan.homes {
            if is_stopped() {
                break;
            }
            match scan(&app_handle, home, &is_stopped, &mut |checked| {
                report(total + checked)
            }) {
                Ok((checked, read_again)) => {
                    total += checked;
                    total_read += read_again;
                }
                Err(e) => log::warn!("Folder scan: {}", e),
            }
        }
        let stopped = is_stopped();
        log::info!(
            "Folder scan {}: {} folders checked, {} read, in {:?} (media index: {:?})",
            if stopped { "stopped" } else { "done" },
            total,
            total_read,
            start.elapsed(),
            indexed
        );
        if !stopped {
            let progress = Progress {
                folders: total,
                done: true,
            };
            let _ = app_handle.emit("folder-scan-progress", progress);
        }
    });
    Ok(places)
}

#[tauri::command]
pub fn stop_folder_scan() {
    SCAN.fetch_add(1, Ordering::Relaxed);
}

/// Adds a top-level folder to the home folders or removes it. The next scan uses the new choice.
#[tauri::command]
pub async fn set_home_folder(
    app_handle: AppHandle,
    path: String,
    is_home: bool,
) -> Result<(), String> {
    stop_folder_scan();
    blocking(move || {
        let _scanning = SCANNING.lock().unwrap_or_else(|e| e.into_inner());
        let volume = split(&path).0;
        let mut names: Vec<String> = homes()
            .iter()
            .filter(|home| **home != path && split(home).0 == volume)
            .map(|home| split(home).1.to_string())
            .collect();
        if is_home {
            names.push(split(&path).1.to_string());
        }
        let names = serde_json::to_string(&names).map_err(|e| e.to_string())?;
        let mut conn = db(&app_handle)?;
        let saved = (|| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT OR REPLACE INTO homes (volume, names) VALUES (?1, ?2)",
                [volume, &names],
            )?;
            if !is_home {
                remove(&tx, &path)?;
            }
            tx.commit()
        })();
        saved.map_err(|e: rusqlite::Error| e.to_string())
    })
    .await
}

/// Returns what is saved about a folder.
#[tauri::command]
pub async fn known_folder(app_handle: AppHandle, path: String) -> Result<FolderContent, String> {
    blocking(move || {
        let conn = db(&app_handle)?;
        let photos: Option<i64> = conn
            .query_row(
                "SELECT photos FROM folders WHERE path = ?1",
                [&path],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .flatten();
        Ok(FolderContent {
            photos,
            folders: entries(&conn, "parent = ?1", &[path])?,
        })
    })
    .await
}

/// Reads a folder and returns what is in it now.
#[tauri::command]
pub async fn browse_folder(app_handle: AppHandle, path: String) -> Result<FolderContent, String> {
    blocking(move || {
        let _waiting = Waiting::start();
        let modified =
            modified(Path::new(&path)).ok_or_else(|| format!("Could not open {path}"))?;
        let listing = read(&path, modified);
        let mut conn = db(&app_handle)?;
        if is_in_home(&path) {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            save(&tx, &path, &listing)
                .and_then(|_| tx.commit())
                .map_err(|e| e.to_string())?;
        }
        let mut known: HashMap<String, FolderEntry> =
            entries(&conn, "parent = ?1", std::slice::from_ref(&path))?
                .into_iter()
                .map(|entry| (entry.name.clone(), entry))
                .collect();
        let folders = listing
            .subfolders
            .into_iter()
            .map(|name| {
                known.remove(&name).unwrap_or_else(|| FolderEntry {
                    path: format!("{path}/{name}"),
                    name,
                    photos: None,
                    folders: 0,
                })
            })
            .collect();
        Ok(FolderContent {
            photos: Some(listing.photos),
            folders,
        })
    })
    .await
}

/// Reads a folder and everything in it again, whether or not it looks changed. Returns how many
/// folders that were.
#[tauri::command]
pub async fn rescan_folders(app_handle: AppHandle, path: String) -> Result<usize, String> {
    blocking(move || {
        // At the top of a volume that means its home folders.
        let roots: Vec<String> = if is_in_home(&path) {
            vec![path]
        } else {
            let mut homes = homes();
            homes.retain(|home| is_inside(home, &path));
            homes
        };
        for root in &roots {
            let (from, to) = inside(root);
            db(&app_handle)?
                .execute(
                    "UPDATE folders SET checked = 0 WHERE path = ?1 OR (path > ?2 AND path < ?3)",
                    params![root, from, to],
                )
                .map_err(|e| e.to_string())?;
        }
        let mut report = progress_reporter(&app_handle);
        let id = SCAN.load(Ordering::Relaxed);
        let is_stopped = || SCAN.load(Ordering::Relaxed) != id;
        let start = Instant::now();
        let (mut checked, mut read_again) = (0, 0);
        for root in &roots {
            let (more, more_read) = scan(&app_handle, root, &is_stopped, &mut |folders| {
                report(checked + folders)
            })?;
            checked += more;
            read_again += more_read;
        }
        log::info!(
            "Rescan of {} folders ({} read) in {:?}",
            checked,
            read_again,
            start.elapsed()
        );
        Ok(checked)
    })
    .await
}

/// Finds folders by name. Every word has to be in the path, the last one in the folder's own name.
#[tauri::command]
pub async fn search_folders(
    app_handle: AppHandle,
    query: String,
) -> Result<Vec<FolderEntry>, String> {
    blocking(move || {
        let words: Vec<String> = query
            .split_whitespace()
            .map(|word| {
                let escaped = word
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                format!("%{escaped}%")
            })
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let conditions: Vec<String> = (1..=words.len())
            .map(|i| {
                let column = if i == words.len() { "name" } else { "path" };
                format!("{column} LIKE ?{i} ESCAPE '\\'")
            })
            .collect();
        let filter = format!(
            "{}
             ORDER BY length(name), path LIMIT {MAX_RESULTS}",
            conditions.join(" AND ")
        );
        entries(&*db(&app_handle)?, &filter, &words)
    })
    .await
}
