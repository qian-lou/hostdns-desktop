//! Tauri commands bridging the React frontend to `hostdns-core` over IPC.
//! 将 React 前端通过 IPC 桥接到 `hostdns-core` 的 Tauri 命令。

use crate::core_client::{ConnectionInfo, CoreClient};
use crate::UiState;
use hostdns_common::{AppConfig, CoreEvent, IpcRequest, IpcResponse, LogRecord, StateSnapshot};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::broadcast;

pub(crate) fn expect_state(response: IpcResponse) -> Result<StateSnapshot, String> {
    match response {
        IpcResponse::State { state } => Ok(*state),
        IpcResponse::Error { message } => Err(message),
        other => Err(format!("意外的核心响应: {other:?}")),
    }
}

/// Update cached state and refresh the tray menu. / 更新缓存状态并刷新托盘菜单。
pub fn cache_and_refresh_tray(app: &AppHandle, state: &StateSnapshot) {
    let ui = app.state::<Arc<UiState>>();
    if let Ok(mut guard) = ui.cached_state.write() {
        *guard = Some(state.clone());
    }
    crate::tray::refresh_tray(app, state);
}

/// Pause/resume log & state push to the UI (used when minimized/hidden to tray).
/// 暂停/恢复向界面推送日志与状态（最小化或隐藏至托盘时使用）。
pub fn set_push_paused(app: &AppHandle, paused: bool) {
    let ui = app.state::<Arc<UiState>>();
    let previous = ui.push_paused.swap(paused, Ordering::Relaxed);
    if previous == paused {
        return;
    }
    let client = app.state::<CoreClient>().inner().clone();
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = client
            .request(IpcRequest::SetLogStream { enabled: !paused })
            .await;
        if !paused {
            let _ = app_handle.emit("logs-resumed", ());
        }
    });
}

#[tauri::command]
pub async fn get_connection(client: State<'_, CoreClient>) -> Result<ConnectionInfo, String> {
    Ok(client.connection().await)
}

#[tauri::command]
pub async fn get_state(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::GetState).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn get_logs(client: State<'_, CoreClient>) -> Result<Vec<LogRecord>, String> {
    match client.request(IpcRequest::GetLogs).await? {
        IpcResponse::Logs { records } => Ok(records),
        IpcResponse::Error { message } => Err(message),
        other => Err(format!("意外的核心响应: {other:?}")),
    }
}

#[tauri::command]
pub async fn save_config(
    app: AppHandle,
    mut config: AppConfig,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    config.strip_subscription_payload();
    let snapshot = expect_state(
        client
            .request(IpcRequest::SaveConfig { config })
            .await?,
    )?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn start_service(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::StartService).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn stop_service(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::StopService).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn clear_logs(client: State<'_, CoreClient>) -> Result<(), String> {
    match client.request(IpcRequest::ClearLogs).await? {
        IpcResponse::Ok => Ok(()),
        IpcResponse::Error { message } => Err(message),
        other => Err(format!("意外的核心响应: {other:?}")),
    }
}

#[tauri::command]
pub async fn set_log_stream(enabled: bool, client: State<'_, CoreClient>) -> Result<(), String> {
    match client
        .request(IpcRequest::SetLogStream { enabled })
        .await?
    {
        IpcResponse::Ok => Ok(()),
        IpcResponse::Error { message } => Err(message),
        other => Err(format!("意外的核心响应: {other:?}")),
    }
}

#[tauri::command]
pub async fn read_system_hosts(client: State<'_, CoreClient>) -> Result<String, String> {
    match client.request(IpcRequest::ReadSystemHosts).await? {
        IpcResponse::Text { content } => Ok(content),
        IpcResponse::Error { message } => Err(message),
        other => Err(format!("意外的核心响应: {other:?}")),
    }
}

#[tauri::command]
pub async fn apply_resolver(
    app: AppHandle,
    domains: Vec<String>,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(
        client
            .request(IpcRequest::ApplyResolver { domains })
            .await?,
    )?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn remove_resolver(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::RemoveResolver).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn fetch_subscription(
    app: AppHandle,
    id: String,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(
        client
            .request(IpcRequest::FetchSubscription { id })
            .await?,
    )?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn acknowledge_subscription_diff(
    app: AppHandle,
    id: String,
    fetched_at_ms: Option<u64>,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(
        client
            .request(IpcRequest::AcknowledgeSubscriptionDiff { id, fetched_at_ms })
            .await?,
    )?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn enable_global_takeover(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::EnableGlobalTakeover).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn disable_global_takeover(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::DisableGlobalTakeover).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn reset_system_dns(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::ResetSystemDns).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn acknowledge_recovery(
    app: AppHandle,
    client: State<'_, CoreClient>,
) -> Result<StateSnapshot, String> {
    let snapshot = expect_state(client.request(IpcRequest::AcknowledgeRecovery).await?)?;
    cache_and_refresh_tray(&app, &snapshot);
    Ok(snapshot)
}

/// Stream core events (log batches, state, metrics) to the frontend via a Tauri Channel.
/// 通过 Tauri Channel 将核心事件（日志微批、状态、指标）流式推送给前端。
#[tauri::command]
pub async fn subscribe_events(
    channel: Channel<CoreEvent>,
    client: State<'_, CoreClient>,
    ui: State<'_, Arc<UiState>>,
) -> Result<(), String> {
    let mut receiver = client.subscribe_events();
    let ui = ui.inner().clone();
    tauri::async_runtime::spawn(async move {
        loop {
            match receiver.recv().await {
                Ok(event) => {
                    if ui.push_paused.load(Ordering::Relaxed) {
                        continue;
                    }
                    if channel.send(event).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    Ok(())
}
