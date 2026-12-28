//! System tray menu: quick environment switch, service toggle, device count and quit.
//! 系统托盘菜单：快速切换环境、启停服务、活跃设备数与退出。

use crate::commands::set_push_paused;
use crate::core_client::CoreClient;
use crate::UiState;
use hostdns_common::{GroupKind, IpcRequest, IpcResponse, StateSnapshot};
use std::sync::Arc;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

const TRAY_ID: &str = "hostdns-tray";

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_menu(app, None)?;
    let icon = Image::from_bytes(include_bytes!("../icons/tray.png"))?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .icon_as_template(true)
        .tooltip("HostDNS")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn build_menu(app: &AppHandle, state: Option<&StateSnapshot>) -> tauri::Result<Menu<tauri::Wry>> {
    let show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let env_header = MenuItem::with_id(app, "env-header", "环境切换（单选）", false, None::<&str>)?;
    let sep_top = PredefinedMenuItem::separator(app)?;
    let sep_mid = PredefinedMenuItem::separator(app)?;
    let sep_bottom = PredefinedMenuItem::separator(app)?;

    let running = state.map(|s| s.service.is_running()).unwrap_or(false);
    let toggle = MenuItem::with_id(
        app,
        "toggle-service",
        if running {
            "停止 DNS 服务"
        } else {
            "启动 DNS 服务"
        },
        true,
        None::<&str>,
    )?;
    let device_count = state.map(|s| s.metrics.active_devices).unwrap_or(0);
    let devices = MenuItem::with_id(
        app,
        "devices",
        format!("活跃设备: {device_count}"),
        false,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "退出 HostDNS", true, None::<&str>)?;

    let mut items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = Vec::new();
    items.push(Box::new(show));
    items.push(Box::new(sep_top));
    items.push(Box::new(env_header));
    if let Some(state) = state {
        let own = state
            .config
            .groups
            .iter()
            .filter(|group| group.kind == GroupKind::Environment)
            .map(|group| (group.id.as_str(), group.name.clone()));
        let team = state.team_environments.iter().map(|environment| {
            let label = format!("{} · {}", environment.name, environment.subscription_name);
            (environment.id.as_str(), label)
        });
        for (id, label) in own.chain(team) {
            let checked = state.config.active_env_group.as_deref() == Some(id);
            let item = CheckMenuItem::with_id(
                app,
                format!("env:{id}"),
                &label,
                true,
                checked,
                None::<&str>,
            )?;
            items.push(Box::new(item));
        }
    }
    items.push(Box::new(sep_mid));
    items.push(Box::new(toggle));
    items.push(Box::new(devices));
    items.push(Box::new(sep_bottom));
    items.push(Box::new(quit));

    let refs: Vec<&dyn IsMenuItem<tauri::Wry>> = items.iter().map(|item| item.as_ref()).collect();
    Menu::with_items(app, &refs)
}

pub fn refresh_tray(app: &AppHandle, state: &StateSnapshot) {
    let Ok(menu) = build_menu(app, Some(state)) else {
        return;
    };
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_menu(Some(menu));
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    set_push_paused(app, false);
}

fn log_failure(action: &str, result: Result<IpcResponse, String>) {
    match result {
        Ok(IpcResponse::Error { message }) | Err(message) => {
            tracing::warn!("托盘操作「{action}」失败: {message}");
        }
        Ok(_) => {}
    }
}

fn handle_menu(app: &AppHandle, id: &str) {
    match id {
        "show" => {
            show_main_window(app);
        }
        "quit" => {
            app.exit(0);
        }
        other => {
            let client = app.state::<CoreClient>().inner().clone();
            let app_handle = app.clone();
            let action = other.to_string();
            tauri::async_runtime::spawn(async move {
                if action == "toggle-service" {
                    let running = app_handle
                        .state::<Arc<UiState>>()
                        .cached_state
                        .read()
                        .ok()
                        .and_then(|guard| guard.as_ref().map(|s| s.service.is_running()))
                        .unwrap_or(false);
                    let request = if running {
                        IpcRequest::StopService
                    } else {
                        IpcRequest::StartService
                    };
                    log_failure("切换 DNS 服务", client.request(request).await);
                } else if let Some(group_id) = action.strip_prefix("env:") {
                    let snapshot = match client.request(IpcRequest::GetState).await {
                        Ok(IpcResponse::State { state }) => Some(*state),
                        _ => None,
                    };
                    if let Some(state) = snapshot {
                        let mut config = state.config.clone();
                        config.active_env_group = Some(group_id.to_string());
                        // A disabled environment would stay without effect. / 已停用的环境不会生效。
                        for group in config.groups.iter_mut().filter(|g| g.id == group_id) {
                            group.enabled = true;
                        }
                        config.strip_subscription_payload();
                        log_failure(
                            "切换环境",
                            client.request(IpcRequest::SaveConfig { config }).await,
                        );
                    }
                }
            });
        }
    }
}
