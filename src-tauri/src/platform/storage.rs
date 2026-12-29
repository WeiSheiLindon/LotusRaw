//! Android's storage: the "All files access" permission, the volumes, and what changed on them.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Wry};

#[cfg(target_os = "android")]
struct Storage(tauri::plugin::PluginHandle<Wry>);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Volume {
    pub path: String,
    pub label: String,
    pub is_primary: bool,
    /// The volume's name in Android's media index.
    pub media_name: Option<String>,
}

/// A folder in Android's media index.
#[derive(Deserialize)]
pub struct IndexedFolder {
    pub path: String,
    /// In seconds, 0 if unknown.
    pub modified: i64,
    /// How many files there are per extension, without hidden files.
    pub extensions: HashMap<String, i64>,
}

#[derive(Deserialize)]
pub struct MediaChanges {
    pub version: String,
    pub generation: i64,
    /// All folders, if `version` isn't the one asked about.
    pub index: Option<Vec<IndexedFolder>>,
    /// Otherwise the folders that are new or have changes.
    #[serde(default)]
    pub changed: Vec<String>,
}

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("storage")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = _api
                    .register_android_plugin("io.github.WeiSheiLindon.LotusRaw", "StoragePlugin")?;
                _app.manage(Storage(handle));
            }
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
fn call<T: serde::de::DeserializeOwned>(
    app_handle: &AppHandle,
    command: &str,
    args: impl Serialize,
) -> Result<T, String> {
    use tauri::Manager;
    app_handle
        .state::<Storage>()
        .0
        .run_mobile_plugin(command, args)
        .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "android"))]
fn call<T>(_: &AppHandle, _: &str, _: impl Serialize) -> Result<T, String> {
    Err("Only available on Android.".to_string())
}

/// Blocks, so don't call it on an async thread.
pub fn volumes(app_handle: &AppHandle) -> Result<Vec<Volume>, String> {
    #[derive(Deserialize)]
    struct Volumes {
        volumes: Vec<Volume>,
    }
    call::<Volumes>(app_handle, "volumes", ()).map(|found| found.volumes)
}

/// What Android's media index knows about the folders in `homes`: everything, or only what changed
/// since the `version` and `generation` of an earlier call. Blocks, so don't call it on an async
/// thread.
pub fn media_changes(
    app_handle: &AppHandle,
    media_name: &str,
    homes: &[&str],
    version: Option<&str>,
    generation: i64,
) -> Result<MediaChanges, String> {
    let args = serde_json::json!({
        "mediaName": media_name,
        "homes": homes,
        "version": version,
        "generation": generation,
    });
    call(app_handle, "mediaChanges", args)
}

/// Sends the user to the settings page for "All files access" if the app doesn't have it yet.
#[tauri::command]
pub async fn request_storage_access(app_handle: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        call::<serde_json::Value>(&app_handle, "requestAccess", ()).map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?
}
