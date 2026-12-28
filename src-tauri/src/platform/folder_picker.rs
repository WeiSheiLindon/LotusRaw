use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Wry};

#[cfg(target_os = "android")]
struct FolderPicker(tauri::plugin::PluginHandle<Wry>);

#[cfg(target_os = "android")]
#[derive(serde::Deserialize)]
struct PickedFolder {
    path: Option<String>,
}

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("folder-picker")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = _api.register_android_plugin(
                    "io.github.WeiSheiLindon.LotusRaw",
                    "FolderPickerPlugin",
                )?;
                _app.manage(FolderPicker(handle));
            }
            Ok(())
        })
        .build()
}

/// Asks for a folder with Android's picker and returns its path, or `None` if the user cancelled.
#[tauri::command]
pub async fn pick_android_folder(app_handle: AppHandle) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let picker = app_handle.state::<FolderPicker>();
        let picked: PickedFolder = picker
            .0
            .run_mobile_plugin_async("pickFolder", ())
            .await
            .map_err(|e| e.to_string())?;
        Ok(picked.path)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app_handle;
        Err("The Android folder picker is only available on Android.".to_string())
    }
}
