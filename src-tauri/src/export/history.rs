//! The list of finished exports the user can look back at: when, whether AI denoise was used and on
//! what it ran, and how long everything took.

use crate::ai::denoise_engine::DenoiseDevice;
use crate::library::file_ops::write_file_atomic;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

const HISTORY_FILE: &str = "export_history.json";
const MAX_ENTRIES: usize = 500;

static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportHistoryEntry {
    /// Milliseconds since 1970.
    pub time: u64,
    pub path: String,
    pub file_name: String,
    /// The whole export, with the time AI denoise took even if that happened before.
    pub seconds: f32,
    pub denoised: bool,
    /// Unknown for denoise results made by older versions.
    pub denoise_device: Option<DenoiseDevice>,
    pub denoise_seconds: Option<f32>,
    pub error: Option<String>,
}

fn history_file(app_handle: &AppHandle) -> Option<PathBuf> {
    Some(app_handle.path().app_data_dir().ok()?.join(HISTORY_FILE))
}

fn read(file: &Path) -> Vec<ExportHistoryEntry> {
    std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Measures one export. Waiting for other exports doesn't count.
pub struct ExportTimer {
    started: Instant,
    queued: Cell<Duration>,
    generating: Cell<Duration>,
}

impl ExportTimer {
    pub fn start() -> Self {
        crate::ai::jobs::take_lane_wait();
        Self {
            started: Instant::now(),
            queued: Cell::default(),
            generating: Cell::default(),
        }
    }

    pub fn queue<R>(&self, wait: impl FnOnce() -> R) -> R {
        let started = Instant::now();
        let result = wait();
        self.queued.set(self.queued.get() + started.elapsed());
        result
    }

    /// Runs what makes the missing AI results.
    pub fn generate<R>(&self, work: impl FnOnce() -> R) -> R {
        let started = Instant::now();
        let result = work();
        let queued = crate::ai::jobs::take_lane_wait();
        self.queued.set(self.queued.get() + queued);
        let spent = started.elapsed().saturating_sub(queued);
        self.generating.set(self.generating.get() + spent);
        result
    }

    fn seconds(&self, denoise_seconds: Option<f32>) -> f32 {
        let total = self.started.elapsed().saturating_sub(self.queued.get());
        total_seconds(
            total.as_secs_f32(),
            self.generating.get().as_secs_f32(),
            denoise_seconds.unwrap_or(0.0),
        )
    }
}

/// Denoise that ran during the export is part of `generating`. If it ran before, or started before and
/// only finished during the export, `generating` is shorter than the denoise was.
fn total_seconds(total: f32, generating: f32, denoise: f32) -> f32 {
    total - generating + generating.max(denoise)
}

pub fn record(
    app_handle: &AppHandle,
    timer: &ExportTimer,
    path: &str,
    output_path: &Path,
    adjustments: &serde_json::Value,
    result: &Result<(), String>,
) {
    let Some(file) = history_file(app_handle) else {
        return;
    };
    let denoised = crate::ai::denoise::is_enabled(adjustments)
        && crate::ai::denoise::blend_strength(adjustments).0 > 0.0;
    let run = denoised
        .then(|| crate::ai::denoise::result_info(path, adjustments))
        .flatten();
    let denoise_seconds = run.and_then(|run| run.seconds);
    let entry = ExportHistoryEntry {
        time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        path: path.to_string(),
        file_name: output_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        seconds: timer.seconds(denoise_seconds),
        denoised,
        denoise_device: run.and_then(|run| run.device),
        denoise_seconds,
        error: result.as_ref().err().cloned(),
    };

    {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut entries = read(&file);
        entries.insert(0, entry);
        entries.truncate(MAX_ENTRIES);
        let written = serde_json::to_vec(&entries)
            .map_err(|e| e.to_string())
            .and_then(|json| write_file_atomic(&file, &json).map_err(|e| e.to_string()));
        if let Err(e) = written {
            log::warn!("Failed to save the export history: {}", e);
        }
    }
    let _ = app_handle.emit("export-history-changed", ());
}

#[tauri::command]
pub fn get_export_history(app_handle: AppHandle) -> Vec<ExportHistoryEntry> {
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    history_file(&app_handle)
        .map(|file| read(&file))
        .unwrap_or_default()
}

#[tauri::command]
pub fn clear_export_history(app_handle: AppHandle) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    match history_file(&app_handle).filter(|file| file.exists()) {
        Some(file) => std::fs::remove_file(file).map_err(|e| e.to_string())?,
        None => return Ok(()),
    }
    let _ = app_handle.emit("export-history-changed", ());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::total_seconds;

    #[test]
    fn denoise_counts_once_whenever_it_ran() {
        // During the export, before it, and half before it.
        assert_eq!(total_seconds(12.0, 10.0, 10.0), 12.0);
        assert_eq!(total_seconds(2.0, 0.0, 10.0), 12.0);
        assert_eq!(total_seconds(7.0, 5.0, 10.0), 12.0);
        assert_eq!(total_seconds(2.0, 0.0, 0.0), 2.0);
    }
}
