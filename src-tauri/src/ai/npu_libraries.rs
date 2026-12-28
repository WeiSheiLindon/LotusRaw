//! The Qualcomm libraries AI denoise needs on the Hexagon NPU. Their license doesn't allow separate copies and they
//! differ per chip, so they aren't in the app: once the user agrees, it downloads the few files this chip needs out of
//! Qualcomm's own package on Maven Central.
//!
//! `npu_libraries.json` says where each file sits in that package (made by a script from the package itself). Only chips
//! whose NPU computes in fp16 are listed. Most of them are untested, so the first run on a phone is checked against the
//! CPU, and a crash during it is remembered.

use crate::ai::models::{system_property, verify_sha256};
use crate::render::gpu::fallback::{app_version, load_record, store_record};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::Emitter;

const DOWNLOAD_NAME: &str = "Qualcomm NPU libraries";
const RECORD_FILE: &str = "npu_denoise.json";
const MAX_ATTEMPTS: u32 = 2;
const RETRY_AFTER_SECONDS: u64 = 24 * 60 * 60;
const FASTRPC_LIBRARIES: [&str; 2] = ["/vendor/lib64/libcdsprpc.so", "/system/lib64/libcdsprpc.so"];

#[derive(Deserialize)]
struct Manifest {
    qnn: String,
    url: String,
    common: Vec<Library>,
    hexagon: HashMap<String, Vec<Library>>,
    chips: HashMap<String, Chip>,
}

/// A file inside the package: where its deflated bytes are, and what they unpack to.
#[derive(Deserialize)]
struct Library {
    name: String,
    offset: u64,
    compressed: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Chip {
    name: String,
    hexagon: String,
}

fn manifest() -> &'static Manifest {
    static MANIFEST: OnceLock<Manifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        serde_json::from_str(include_str!("npu_libraries.json")).expect("valid NPU library list")
    })
}

/// This phone's chip, if its NPU can run AI denoise.
fn chip() -> Option<&'static Chip> {
    static CHIP: OnceLock<Option<&'static Chip>> = OnceLock::new();
    *CHIP.get_or_init(|| {
        let model = system_property("ro.soc.model")?;
        let chips = &manifest().chips;
        chips
            .iter()
            .find(|(prefix, _)| model.starts_with(prefix.as_str()))
            .map(|(_, chip)| chip)
    })
}

fn libraries(chip: &Chip) -> impl Iterator<Item = &'static Library> {
    let manifest = manifest();
    manifest
        .common
        .iter()
        .chain(manifest.hexagon.get(&chip.hexagon).into_iter().flatten())
}

/// Where the libraries are kept. `MainActivity` also tells the NPU driver to look there.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os("RAPIDRAW_NPU_DIR").map(PathBuf::from)
}

/// Why the NPU can't be used, or `None` if it can once its libraries are there.
pub fn unavailable_reason() -> Option<String> {
    if chip().is_none() {
        return Some("this phone's NPU can't run it".to_string());
    }
    if !FASTRPC_LIBRARIES.iter().any(|lib| Path::new(lib).exists()) {
        return Some("this phone has no Qualcomm NPU driver (libcdsprpc.so)".to_string());
    }
    if dir().is_none() {
        return Some("the folder for its libraries is unknown".to_string());
    }
    if consent() == Some(false) {
        return Some("it is turned off in the settings".to_string());
    }
    let record = record();
    let is_recent = |at: u64| now().saturating_sub(at) < RETRY_AFTER_SECONDS;
    if record.attempts >= MAX_ATTEMPTS && is_recent(record.attempted) {
        return Some("the app closed while starting it twice in a row".to_string());
    }
    (record.wrong_results && is_recent(record.attempted))
        .then(|| "its results are wrong on this phone".to_string())
}

/// The user's answer to the download question. The outer `None` means the settings haven't been read yet.
static CONSENT: Mutex<Option<Option<bool>>> = Mutex::new(None);

fn consent() -> Option<bool> {
    let mut consent = CONSENT.lock().unwrap_or_else(|e| e.into_inner());
    *consent.get_or_insert_with(|| {
        let handle = crate::render::gpu::context::app_handle()?;
        crate::app::settings::load_settings(handle.clone())
            .ok()?
            .npu_denoise
    })
}

/// The frontend saves the answer in the settings. `None` asks again the next time.
#[tauri::command]
pub fn answer_npu_download(accepted: Option<bool>) {
    *CONSENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(accepted);
    match accepted {
        // Unpacked, they take over 100 MB.
        Some(false) => {
            if let Some(dir) = dir() {
                let _ = fs::remove_dir_all(dir);
            }
        }
        _ => forget_failure(),
    }
}

/// The name of this phone's chip if its NPU can run AI denoise.
#[tauri::command]
pub fn npu_chip() -> Option<&'static str> {
    chip().map(|chip| chip.name.as_str())
}

/// Makes sure the libraries are there. Returns false if the user doesn't want them or left the photo.
pub fn ensure(
    app_handle: &tauri::AppHandle,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<bool> {
    static DOWNLOADING: Mutex<()> = Mutex::new(());

    let chip = chip().context("this phone's NPU can't run it")?;
    let dir = dir().context("the folder for its libraries is unknown")?;
    let missing = || -> Result<Vec<&'static Library>> {
        let mut missing = Vec::new();
        for library in libraries(chip) {
            if !verify_sha256(&dir.join(&library.name), &library.sha256)? {
                missing.push(library);
            }
        }
        Ok(missing)
    };
    let needed = missing()?;
    if needed.is_empty() {
        return Ok(true);
    }
    if consent().is_none() {
        let bytes: u64 = needed.iter().map(|library| library.compressed).sum();
        let _ = app_handle.emit(
            "npu-download-request",
            serde_json::json!({ "chip": chip.name, "megabytes": bytes.div_ceil(1_000_000) }),
        );
    }
    loop {
        if cancelled() {
            return Ok(false);
        }
        match consent() {
            Some(true) => break,
            Some(false) => return Ok(false),
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }

    let _guard = DOWNLOADING.lock().unwrap_or_else(|e| e.into_inner());
    let missing = missing()?;
    if missing.is_empty() {
        return Ok(true);
    }
    let _ = app_handle.emit("ai-model-download-start", DOWNLOAD_NAME);
    let result = tauri::async_runtime::block_on(download(app_handle, &dir, &missing, cancelled));
    let _ = app_handle.emit(
        "ai-model-download-finish",
        serde_json::json!({
            "name": DOWNLOAD_NAME,
            "error": result.as_ref().err().map(|e| e.to_string()),
            "cancelled": matches!(result, Ok(false)),
        }),
    );
    result.context("could not download Qualcomm's NPU libraries")
}

async fn download(
    app_handle: &tauri::AppHandle,
    dir: &Path,
    missing: &[&Library],
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<bool> {
    fs::create_dir_all(dir)?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    let total: u64 = missing.iter().map(|library| library.compressed).sum();
    let mut received = 0u64;
    let mut reported = Instant::now();
    for library in missing {
        let last = library.offset + library.compressed - 1;
        let mut response = client
            .get(&manifest().url)
            .header("Range", format!("bytes={}-{}", library.offset, last))
            .send()
            .await?
            .error_for_status()?;
        ensure!(
            response.status() == reqwest::StatusCode::PARTIAL_CONTENT,
            "the server doesn't send parts of the package"
        );
        let path = dir.join(&library.name);
        let partial = dir.join(format!(".{}.download", library.name));
        let mut unpacked = flate2::write::DeflateDecoder::new(fs::File::create(&partial)?);
        while let Some(chunk) = response.chunk().await? {
            if cancelled() {
                let _ = fs::remove_file(&partial);
                return Ok(false);
            }
            unpacked.write_all(&chunk)?;
            received += chunk.len() as u64;
            if reported.elapsed() >= Duration::from_millis(200) {
                reported = Instant::now();
                let _ = app_handle.emit(
                    "ai-model-download-progress",
                    serde_json::json!({ "name": DOWNLOAD_NAME, "current": received, "total": total }),
                );
            }
        }
        unpacked.finish()?.sync_all()?;
        // Newer Android versions only load libraries that can't be written to.
        let mut permissions = fs::metadata(&partial)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&partial, permissions)?;
        fs::rename(&partial, &path)?;
        ensure!(
            verify_sha256(&path, &library.sha256)?,
            "{} is damaged",
            library.name
        );
    }
    log::info!("Downloaded the NPU libraries ({} MB)", total / 1_000_000);
    Ok(true)
}

#[derive(Default, Serialize, Deserialize)]
struct Record {
    identity: String,
    attempts: u32,
    attempted: u64,
    works: bool,
    wrong_results: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn record() -> Record {
    let system = system_property("ro.build.fingerprint").unwrap_or_default();
    let identity = format!("QNN {}, {}, {}", manifest().qnn, app_version(), system);
    load_record::<Record>(RECORD_FILE)
        .filter(|record| record.identity == identity)
        .unwrap_or(Record {
            identity,
            ..Record::default()
        })
}

/// Whether the NPU has given correct results on this phone, with this app and Android version.
pub fn is_proven() -> bool {
    record().works
}

static STARTING: AtomicBool = AtomicBool::new(false);

/// Notes that the NPU is about to be started for the first time, so a crash is known the next time.
pub fn begin_attempt() {
    let mut record = record();
    record.attempts += 1;
    record.attempted = now();
    store_record(RECORD_FILE, Some(&record));
    STARTING.store(true, Ordering::Relaxed);
}

/// `works` is `None` if it never got as far as giving results.
pub fn end_attempt(works: Option<bool>) {
    STARTING.store(false, Ordering::Relaxed);
    let mut record = record();
    record.attempts = 0;
    record.works = works == Some(true);
    record.wrong_results = works == Some(false);
    store_record(RECORD_FILE, Some(&record));
}

/// Closing the app while the NPU starts isn't a crash.
pub fn abandon_attempt() {
    if STARTING.load(Ordering::Relaxed) {
        end_attempt(None);
    }
}

/// Lets the NPU be tried again before the day is over.
pub fn forget_failure() {
    let mut record = record();
    if record.attempts > 0 || record.wrong_results {
        record.attempts = 0;
        record.wrong_results = false;
        store_record(RECORD_FILE, Some(&record));
    }
}
