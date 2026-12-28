//! Secure local IPC server (Unix Domain Socket 0600 + peer UID check / Windows Named Pipe).
//! 安全本地 IPC 服务（Unix Domain Socket 0600 + 对端 UID 校验 / Windows 命名管道）。

use hostdns_common::{IpcMessage, IpcRequest, IpcResponse, MAX_IPC_FRAME_BYTES};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::sync::{broadcast, mpsc};
use tokio::task::{JoinHandle, JoinSet};

use crate::state::AppState;

/// Idle timeout for IPC connections. / IPC 连接空闲超时。
const IPC_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Running IPC server handle. / 运行中的 IPC 服务句柄。
pub struct IpcServer {
    handle: JoinHandle<()>,
    endpoint: PathBuf,
}

impl IpcServer {
    pub fn stop(&self) {
        self.handle.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

#[cfg(unix)]
fn peer_uid(stream: &tokio::net::UnixStream) -> std::io::Result<u32> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::io::AsRawFd;
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        // SAFETY: valid fd owned by `stream`; pointers are valid stack locals.
        let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
        if rc == 0 {
            Ok(uid)
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let cred = stream.peer_cred()?;
        Ok(cred.uid())
    }
}

/// Only the daemon's own UID and the single user authorized at install time may connect.
/// 仅允许守护进程自身 UID 与安装时授权的单个用户连接。
#[cfg(unix)]
fn is_peer_allowed(peer: u32, own: u32, allowed: Option<u32>) -> bool {
    peer == own || allowed == Some(peer)
}

/// Security descriptor granting pipe access to SYSTEM, Administrators and one user.
/// 仅向 SYSTEM、管理员与指定用户授予管道访问权限的安全描述符。
#[cfg(windows)]
struct PipeSecurity(*mut std::ffi::c_void);

// SAFETY: the descriptor is immutable after creation and intentionally never freed.
#[cfg(windows)]
unsafe impl Send for PipeSecurity {}

#[cfg(windows)]
impl PipeSecurity {
    fn for_user(sid: &str) -> Result<Self, String> {
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        if !crate::service::is_valid_sid(sid) {
            return Err(format!("无效的用户 SID: {sid}"));
        }
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{sid})")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: `sddl` is null-terminated and `descriptor` is a valid out pointer.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(format!(
                "创建命名管道权限失败: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self(descriptor))
    }
}

#[cfg(windows)]
fn create_pipe(
    name: &str,
    first: bool,
    security: Option<&PipeSecurity>,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    let mut options = ServerOptions::new();
    options.first_pipe_instance(first);
    let Some(security) = security else {
        return options.create(name);
    };
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0,
        bInheritHandle: 0,
    };
    // SAFETY: `attributes` is valid for the call and its descriptor is never freed.
    unsafe {
        options.create_with_security_attributes_raw(
            name,
            (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
        )
    }
}

/// Start the IPC server for the current user only. / 启动仅限当前用户的 IPC 服务。
pub async fn start_ipc_server(state: Arc<AppState>, endpoint: PathBuf) -> Result<IpcServer, String> {
    start_ipc_server_for(state, endpoint, None).await
}

/// Start the IPC server, additionally authorizing `allowed_user` (a UID on Unix,
/// a SID on Windows) so an unprivileged GUI can reach the system service.
/// 启动 IPC 服务，并额外授权 `allowed_user`（Unix 为 UID，Windows 为 SID），
/// 使非特权 GUI 可以连接系统服务。
///
/// Time: O(1) bind. Space: O(1) per connection. / 绑定 O(1)，每连接 O(1) 内存。
pub async fn start_ipc_server_for(
    state: Arc<AppState>,
    endpoint: PathBuf,
    allowed_user: Option<&str>,
) -> Result<IpcServer, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use tokio::net::{UnixListener, UnixStream};
        let allowed_uid = allowed_user
            .map(|user| {
                user.parse::<u32>()
                    .map_err(|_| format!("无效的授权用户 UID: {user}"))
            })
            .transpose()?;
        if let Some(parent) = endpoint.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建 IPC 目录失败: {e}"))?;
        }
        if endpoint.exists() {
            if UnixStream::connect(&endpoint).await.is_ok() {
                return Err(format!("已有 hostdns-core 实例在监听 {}", endpoint.display()));
            }
            let _ = std::fs::remove_file(&endpoint);
        }
        let listener = UnixListener::bind(&endpoint)
            .map_err(|e| format!("绑定 IPC 套接字 {} 失败: {e}", endpoint.display()))?;
        std::fs::set_permissions(&endpoint, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("设置 IPC 套接字权限失败: {e}"))?;
        // Hand the 0600 socket to the authorized user. / 将 0600 套接字交给授权用户。
        if let Some(uid) = allowed_uid {
            std::os::unix::fs::chown(&endpoint, Some(uid), None)
                .map_err(|e| format!("设置 IPC 套接字所有者失败: {e}"))?;
        }
        // SAFETY: geteuid is always safe.
        let expected_uid = unsafe { libc::geteuid() };
        let handle = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _addr)) => match peer_uid(&stream) {
                        Ok(uid) if is_peer_allowed(uid, expected_uid, allowed_uid) => {
                            let state = state.clone();
                            tokio::spawn(async move {
                                handle_connection(state, stream).await;
                            });
                        }
                        Ok(uid) => {
                            tracing::warn!("拒绝不同 UID ({uid}) 的 IPC 连接");
                        }
                        Err(err) => {
                            tracing::warn!("无法校验 IPC 对端凭据: {err}");
                        }
                    },
                    Err(err) => {
                        tracing::warn!("IPC accept 失败: {err}");
                    }
                }
            }
        });
        Ok(IpcServer { handle, endpoint })
    }
    #[cfg(windows)]
    {
        let pipe_name = r"\\.\pipe\hostdns-core";
        let security = allowed_user.map(PipeSecurity::for_user).transpose()?;
        let mut server = create_pipe(pipe_name, true, security.as_ref())
            .map_err(|e| format!("创建命名管道失败: {e}"))?;
        let handle = tokio::spawn(async move {
            loop {
                if server.connect().await.is_err() {
                    break;
                }
                let connected = server;
                match create_pipe(pipe_name, false, security.as_ref()) {
                    Ok(next) => server = next,
                    Err(err) => {
                        tracing::warn!("创建下一个命名管道实例失败: {err}");
                        break;
                    }
                }
                let state = state.clone();
                tokio::spawn(async move {
                    handle_connection(state, connected).await;
                });
            }
        });
        Ok(IpcServer { handle, endpoint })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (state, endpoint, allowed_user);
        Err("当前平台不支持本地 IPC".to_string())
    }
}

async fn handle_connection<S>(state: Arc<AppState>, stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);
    let (tx, mut rx) = mpsc::channel::<String>(256);

    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if write_half.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if write_half.write_all(b"\n").await.is_err() {
                break;
            }
            if write_half.flush().await.is_err() {
                break;
            }
        }
    });

    // Forward core events (log batches, state, metrics) to this client.
    // 将核心事件（日志微批、状态、指标）转发给该客户端。
    let mut events = state.logs.subscribe();
    let event_tx = tx.clone();
    let event_task = tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    if let Ok(line) = serde_json::to_string(&IpcMessage::Event { event }) {
                        if event_tx.send(line).await.is_err() {
                            break;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    state.gui_connected.store(true, Ordering::Relaxed);
    // Downloads run beside the read loop so they cannot hold up heartbeats, whose
    // absence would roll back the global DNS takeover.
    // 下载与读取循环并行，避免阻塞心跳而误触发全局接管回滚。
    let mut downloads = JoinSet::new();
    let mut line: Vec<u8> = Vec::new();
    loop {
        line.clear();
        while downloads.try_join_next().is_some() {}
        let mut limited = (&mut reader).take(MAX_IPC_FRAME_BYTES as u64 + 1);
        match tokio::time::timeout(IPC_IDLE_TIMEOUT, limited.read_until(b'\n', &mut line)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(_)) => {}
        }
        if line.len() > MAX_IPC_FRAME_BYTES {
            send_response(&tx, 0, error_response("IPC 消息超过大小上限")).await;
            break;
        }
        if line.trim_ascii().is_empty() {
            continue;
        }
        let sent = match serde_json::from_slice::<IpcMessage>(&line) {
            Ok(IpcMessage::Request {
                id,
                request: request @ IpcRequest::FetchSubscription { .. },
            }) => {
                let state = state.clone();
                let tx = tx.clone();
                downloads.spawn(async move {
                    let response = handle_request(&state, request).await;
                    send_response(&tx, id, response).await;
                });
                true
            }
            Ok(IpcMessage::Request { id, request }) => {
                let response = handle_request(&state, request).await;
                send_response(&tx, id, response).await
            }
            Ok(_) => send_response(&tx, 0, error_response("非请求帧")).await,
            Err(_) => send_response(&tx, 0, error_response("无效的 IPC JSON 请求")).await,
        };
        if !sent {
            break;
        }
    }
    downloads.shutdown().await;
    event_task.abort();
    let _ = event_task.await;
    drop(tx);
    let _ = writer.await;
    state.gui_connected.store(false, Ordering::Relaxed);
}

fn error_response(message: &str) -> IpcResponse {
    IpcResponse::Error {
        message: message.to_string(),
    }
}

/// Queue a response; returns `false` when the connection is gone.
/// 将响应加入发送队列；连接已断开时返回 `false`。
async fn send_response(tx: &mpsc::Sender<String>, id: u64, response: IpcResponse) -> bool {
    match serde_json::to_string(&IpcMessage::Response { id, response }) {
        Ok(encoded) => tx.send(encoded).await.is_ok(),
        Err(err) => {
            tracing::warn!("IPC 响应编码失败: {err}");
            true
        }
    }
}

async fn handle_request(state: &Arc<AppState>, request: IpcRequest) -> IpcResponse {
    match request {
        IpcRequest::Hello { version, pid } => {
            tracing::info!("GUI 已连接 (version={version}, pid={pid})");
            state.mark_heartbeat();
            IpcResponse::Ok
        }
        IpcRequest::Heartbeat { ts_ms: _ } => {
            state.mark_heartbeat();
            IpcResponse::Ok
        }
        IpcRequest::GetState => IpcResponse::State {
            state: Box::new(state.snapshot()),
        },
        IpcRequest::GetLogs => IpcResponse::Logs {
            records: state.logs.recent(),
        },
        IpcRequest::SaveConfig { config } => match state.apply_config(config).await {
            Ok(snapshot) => IpcResponse::State {
                state: Box::new(snapshot),
            },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::StartService => match state.start_service().await {
            Ok(()) => IpcResponse::State {
                state: Box::new(state.snapshot()),
            },
            Err(err) => IpcResponse::Error {
                message: err.message,
            },
        },
        IpcRequest::StopService => {
            state.stop_service_serialized().await;
            IpcResponse::State {
                state: Box::new(state.snapshot()),
            }
        }
        IpcRequest::ClearLogs => {
            state.clear_logs();
            IpcResponse::Ok
        }
        IpcRequest::SetLogStream { enabled } => {
            state.set_log_stream(enabled);
            IpcResponse::Ok
        }
        IpcRequest::ReadSystemHosts => match state.read_system_hosts() {
            Ok(content) => IpcResponse::Text { content },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::ApplyResolver { domains } => match state.apply_resolver(&domains) {
            Ok(_) => IpcResponse::State {
                state: Box::new(state.snapshot()),
            },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::RemoveResolver => match state.remove_resolver() {
            Ok(()) => IpcResponse::State {
                state: Box::new(state.snapshot()),
            },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::FetchSubscription { id } => match state.fetch_subscription_now(&id).await {
            Ok(snapshot) => IpcResponse::State {
                state: Box::new(snapshot),
            },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::AcknowledgeSubscriptionDiff { id, fetched_at_ms } => {
            match state
                .acknowledge_subscription_diff(&id, fetched_at_ms)
                .await
            {
                Ok(snapshot) => IpcResponse::State {
                    state: Box::new(snapshot),
                },
                Err(message) => IpcResponse::Error { message },
            }
        }
        IpcRequest::EnableGlobalTakeover => match state.enable_global_takeover() {
            Ok(()) => IpcResponse::State {
                state: Box::new(state.snapshot()),
            },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::DisableGlobalTakeover => match state.disable_global_takeover() {
            Ok(()) => IpcResponse::State {
                state: Box::new(state.snapshot()),
            },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::ResetSystemDns => match state.reset_system_dns() {
            Ok(()) => IpcResponse::State {
                state: Box::new(state.snapshot()),
            },
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::Shutdown => match state.request_shutdown() {
            Ok(()) => IpcResponse::Ok,
            Err(message) => IpcResponse::Error { message },
        },
        IpcRequest::AcknowledgeRecovery => {
            state.acknowledge_recovery();
            IpcResponse::State {
                state: Box::new(state.snapshot()),
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_own_and_authorized_uids_are_allowed() {
        assert!(is_peer_allowed(501, 501, None));
        assert!(!is_peer_allowed(501, 0, None));
        assert!(is_peer_allowed(501, 0, Some(501)));
        assert!(is_peer_allowed(0, 0, Some(501)));
        assert!(!is_peer_allowed(502, 0, Some(501)));
    }
}
