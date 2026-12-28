//! HostDNS desktop GUI (Tauri v2) library entry.
//! HostDNS 桌面 GUI（Tauri v2）库入口。

mod commands;
mod core_client;
mod service_admin;
mod tray;

use core_client::{ConnectionInfo, CoreClient};
use hostdns_common::{CoreEvent, StateSnapshot};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tokio::sync::broadcast;

/// UI-side state shared across commands and window events. / 命令与窗口事件共享的界面侧状态。
#[derive(Default)]
pub struct UiState {
    pub push_paused: AtomicBool,
    pub cached_state: RwLock<Option<StateSnapshot>>,
    pub connection: RwLock<ConnectionInfo>,
}

fn store_connection(ui: &UiState, info: ConnectionInfo) {
    if let Ok(mut guard) = ui.connection.write() {
        *guard = info;
    }
}

/// Resolve the GUI-managed core's paths, and whether an installed system service
/// may be used (explicit environment overrides opt out of it).
/// 解析 GUI 自管核心的路径，以及是否可使用已安装的系统服务（显式环境变量覆盖时不使用）。
fn resolve_paths() -> (PathBuf, PathBuf, bool) {
    let use_system_service = std::env::var_os("HOSTDNS_CONFIG_DIR").is_none()
        && std::env::var_os("HOSTDNS_SOCKET").is_none();
    let config_dir = std::env::var_os("HOSTDNS_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|dir| dir.join("hostdns")))
        .unwrap_or_else(|| PathBuf::from("./hostdns-data"));
    let socket_path = std::env::var_os("HOSTDNS_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir.join("core.sock"));
    (socket_path, config_dir, use_system_service)
}

pub fn run() {
    let (socket_path, config_dir, use_system_service) = resolve_paths();
    tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let client = CoreClient::spawn(
                socket_path.clone(),
                config_dir.clone(),
                use_system_service,
            );
            app.manage(client.clone());
            app.manage(service_admin::ServiceAdmin::new(
                config_dir.clone(),
                use_system_service,
            ));
            app.manage(Arc::new(UiState::default()));
            tray::setup_tray(&handle)?;

            // Forward connection status changes to the frontend.
            // 将连接状态变化转发给前端。
            let mut status_rx = client.subscribe_status();
            let status_app = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match status_rx.recv().await {
                        Ok(info) => {
                            let ui = status_app.state::<Arc<UiState>>().inner().clone();
                            store_connection(ui.as_ref(), info.clone());
                            let _ = status_app.emit("core-status", info);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // Keep cached state + tray menu in sync with core events.
            // 通过核心事件保持缓存状态与托盘菜单同步。
            let mut event_rx = client.subscribe_events();
            let event_app = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match event_rx.recv().await {
                        Ok(CoreEvent::State { state }) => {
                            commands::cache_and_refresh_tray(&event_app, &state);
                        }
                        Ok(CoreEvent::Metrics {
                            metrics, devices, ..
                        }) => {
                            let ui = event_app.state::<Arc<UiState>>();
                            let refresh_snapshot = {
                                let Ok(mut guard) = ui.cached_state.write() else {
                                    continue;
                                };
                                if let Some(cached) = guard.as_mut() {
                                    let old_count = cached.metrics.active_devices;
                                    cached.metrics = metrics;
                                    cached.devices = devices;
                                    if cached.metrics.active_devices != old_count {
                                        Some(cached.clone())
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            };
                            if let Some(snapshot) = refresh_snapshot {
                                tray::refresh_tray(&event_app, &snapshot);
                            }
                        }
                        Ok(CoreEvent::LogBatch(_)) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            let app = window.app_handle().clone();
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    let _ = window.hide();
                    commands::set_push_paused(&app, true);
                }
                WindowEvent::Focused(focused) => {
                    let minimized = window.is_minimized().unwrap_or(false);
                    let visible = window.is_visible().unwrap_or(true);
                    if *focused {
                        if visible && !minimized {
                            commands::set_push_paused(&app, false);
                        }
                    } else if minimized || !visible {
                        commands::set_push_paused(&app, true);
                    }
                }
                WindowEvent::Resized(_) => {
                    let minimized = window.is_minimized().unwrap_or(false);
                    let visible = window.is_visible().unwrap_or(true);
                    if minimized || !visible {
                        commands::set_push_paused(&app, true);
                    } else if window.is_focused().unwrap_or(false) {
                        commands::set_push_paused(&app, false);
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_connection,
            commands::get_state,
            commands::get_logs,
            commands::save_config,
            commands::start_service,
            commands::stop_service,
            commands::clear_logs,
            commands::set_log_stream,
            commands::read_system_hosts,
            commands::apply_resolver,
            commands::remove_resolver,
            commands::fetch_subscription,
            commands::acknowledge_subscription_diff,
            commands::enable_global_takeover,
            commands::disable_global_takeover,
            commands::reset_system_dns,
            commands::acknowledge_recovery,
            commands::subscribe_events,
            service_admin::get_system_service,
            service_admin::install_system_service,
            service_admin::uninstall_system_service,
        ])
        .build(tauri::generate_context!())
        .expect("error while running HostDNS")
        .run(|app, event| {
            // Covers the tray menu and the system quit command alike.
            // 同时覆盖托盘退出与系统退出命令。
            if let RunEvent::Exit = event {
                let client = app.state::<CoreClient>().inner().clone();
                tauri::async_runtime::block_on(client.shutdown_core());
            }
        });
}
