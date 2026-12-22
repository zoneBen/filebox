//! FileBox Tauri desktop shell.

mod bridge;

use std::sync::Arc;

use bridge::{BridgeError, BridgeStatus, DaemonBridge};
use filebox_core::config::AppPaths;
use filebox_ipc::IpcEndpoint;
use serde_json::Value;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, State};

#[tauri::command]
async fn rpc_call(
    bridge: State<'_, Arc<DaemonBridge>>,
    method: String,
    params: Option<Value>,
) -> Result<Value, BridgeError> {
    bridge.inner().call(&method, params).await
}

#[tauri::command]
fn bridge_status(bridge: State<'_, Arc<DaemonBridge>>) -> BridgeStatus {
    bridge.inner().status()
}

#[tauri::command]
fn open_path(path: String) -> Result<(), String> {
    let target = std::path::Path::new(&path);
    if !target.is_absolute() || !target.exists() {
        return Err("path must be an existing absolute path".to_string());
    }
    let result = {
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer").arg(&path).spawn()
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open").arg(&path).spawn()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open").arg(&path).spawn()
        }
        #[cfg(not(any(unix, windows)))]
        {
            return Err("opening paths is not supported on this platform".to_string());
        }
    };
    result.map(|_| ()).map_err(|err| err.to_string())
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "Show FileBox", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit FileBox", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &quit_item])?;
    let mut builder = TrayIconBuilder::with_id("filebox-tray")
        .menu(&menu)
        .tooltip("FileBox");
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

pub fn run() {
    let paths = AppPaths::resolve();
    let endpoint = IpcEndpoint::default_for_paths(&paths);

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let bridge = Arc::new(DaemonBridge::new(
                app.handle().clone(),
                paths.clone(),
                endpoint.clone(),
            ));
            bridge.clone().start();
            app.manage(bridge);
            setup_tray(app)?;

            if let Some(window) = app.get_webview_window("main") {
                let handle = app.handle().clone();
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        if let Some(window) = handle.get_webview_window("main") {
                            let _ = window.hide();
                        }
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![rpc_call, bridge_status, open_path])
        .run(tauri::generate_context!())
        .expect("error while running FileBox");
}
