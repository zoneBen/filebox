//! FileBox Tauri desktop shell.

mod bridge;
mod dokan;

use std::sync::Arc;

use bridge::{BridgeError, BridgeStatus, DaemonBridge};
use filebox_core::config::AppPaths;
use filebox_ipc::IpcEndpoint;
use serde_json::{json, Value};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::Wry;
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
    let mut candidate = std::path::PathBuf::from(path.trim());
    // Windows drive mount points like "Z:" are not `Path::is_absolute()`
    // without a root separator; Explorer expects "Z:\".
    #[cfg(target_os = "windows")]
    {
        let text = candidate.to_string_lossy();
        let bytes = text.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            candidate.push("\\");
        }
    }
    if !candidate.is_absolute() || !candidate.exists() {
        return Err(format!(
            "path must be an existing absolute path: {}",
            candidate.display()
        ));
    }
    let result = {
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer")
                .arg(candidate.as_os_str())
                .spawn()
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg(candidate.as_os_str())
                .spawn()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open")
                .arg(candidate.as_os_str())
                .spawn()
        }
        #[cfg(not(any(unix, windows)))]
        {
            return Err("opening paths is not supported on this platform".to_string());
        }
    };
    result.map(|_| ()).map_err(|err| err.to_string())
}

fn quit_with_cleanup(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Some(bridge) = app.try_state::<Arc<DaemonBridge>>() {
            let bridge = bridge.inner().clone();
            // Unmount every active mount before quitting; then ask the daemon
            // to shut down so no background mount/worker survives the app.
            if let Ok(mounts) = bridge.call("mount.list", Some(json!({}))).await {
                if let Some(items) = mounts.as_array() {
                    for mount in items {
                        if let Some(mount_id) = mount.get("mount_id").and_then(Value::as_str) {
                            if let Err(err) = bridge
                                .call("mount.unmount", Some(json!({ "mount_id": mount_id })))
                                .await
                            {
                                eprintln!("filebox-desktop: failed to unmount {mount_id}: {err:?}");
                            }
                        }
                    }
                }
            }
            let _ = bridge.call("system.shutdown", Some(json!({}))).await;
        }
        app.exit(0);
    });
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

struct TrayItems {
    show: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

fn tray_labels(language: &str) -> (&'static str, &'static str) {
    if language.eq_ignore_ascii_case("en-US") {
        ("Show FileBox", "Quit FileBox")
    } else {
        ("显示 FileBox", "退出 FileBox")
    }
}

#[tauri::command]
fn set_tray_language(items: State<'_, TrayItems>, language: String) -> Result<(), String> {
    let (show, quit) = tray_labels(&language);
    items.show.set_text(show).map_err(|err| err.to_string())?;
    items.quit.set_text(quit).map_err(|err| err.to_string())?;
    Ok(())
}

fn setup_tray(app: &tauri::App) -> tauri::Result<TrayItems> {
    let (show_label, quit_label) = tray_labels("zh-CN");
    let show_item = MenuItem::with_id(app, "show", show_label, true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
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
            "quit" => quit_with_cleanup(app.clone()),
            _ => {}
        })
        .build(app)?;
    Ok(TrayItems {
        show: show_item,
        quit: quit_item,
    })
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
            app.manage(setup_tray(app)?);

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
        .invoke_handler(tauri::generate_handler![
            rpc_call,
            bridge_status,
            open_path,
            set_tray_language,
            dokan::mount_driver_status,
            dokan::install_mount_driver
        ])
        .run(tauri::generate_context!())
        .expect("error while running FileBox");
}
