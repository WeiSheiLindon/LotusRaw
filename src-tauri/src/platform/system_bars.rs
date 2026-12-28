use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Wry};

#[cfg(target_os = "android")]
struct SystemBars(tauri::plugin::PluginHandle<Wry>);

#[cfg(target_os = "android")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct EditorSystemBars {
    editing: bool,
    hide_status_bar: bool,
    hide_navigation_bar: bool,
}

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("system-bars")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = _api.register_android_plugin(
                    "io.github.WeiSheiLindon.LotusRaw",
                    "SystemBarsPlugin",
                )?;
                _app.manage(SystemBars(handle));
            }
            Ok(())
        })
        .build()
}

/// Sets which of Android's system bars are hidden while a photo is being edited.
#[tauri::command]
pub async fn set_editor_system_bars(
    app_handle: AppHandle,
    editing: bool,
    hide_status_bar: bool,
    hide_navigation_bar: bool,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        app_handle
            .state::<SystemBars>()
            .0
            .run_mobile_plugin_async::<()>(
                "setEditorSystemBars",
                EditorSystemBars {
                    editing,
                    hide_status_bar,
                    hide_navigation_bar,
                },
            )
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app_handle, editing, hide_status_bar, hide_navigation_bar);
        Ok(())
    }
}
