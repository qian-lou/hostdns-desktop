//! Reconnecting local IPC client to `hostdns-core`.
//! 与 `hostdns-core` 通信的自动重连本地 IPC 客户端。

use hostdns_common::{CoreEvent, IpcMessage, IpcRequest, IpcResponse, MAX_IPC_FRAME_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc, oneshot, RwLock};

const RECONNECT_DELAY: Duration = Duration::from_millis(800);
const SPAWN_COOLDOWN: Duration = Duration::from_secs(5);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Above the largest configurable subscription timeout (60 s). / 大于订阅超时上限（60 秒）。
const FETCH_TIMEOUT: Duration = Duration::from_secs(70);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
/// Characters of a startup error shown to the user. / 向用户展示的启动错误最大字符数。
const MAX_START_ERROR_CHARS: usize = 240;

/// Why the last core started by the GUI is not running. / 上次由 GUI 拉起的核心未能运行的原因。
type StartError = Arc<Mutex<Option<String>>>;

fn set_start_error(slot: &StartError, error: Option<String>) {
    if let Ok(mut guard) = slot.lock() {
        *guard = error;
    }
}

/// Connection status exposed to the UI. / 暴露给界面的连接状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub connected: bool,
    pub message: Option<String>,
}

impl Default for ConnectionInfo {
    fn default() -> Self {
        Self {
            connected: false,
            message: Some("尚未连接 hostdns-core".to_string()),
        }
    }
}

enum ClientCommand {
    Request {
        request: IpcRequest,
        reply: oneshot::Sender<Result<IpcResponse, String>>,
    },
}

/// Cloneable handle used by Tauri commands and tray actions. / 供 Tauri 命令与托盘操作使用的句柄。
#[derive(Clone)]
pub struct CoreClient {
    cmd_tx: mpsc::Sender<ClientCommand>,
    event_tx: broadcast::Sender<CoreEvent>,
    status_tx: broadcast::Sender<ConnectionInfo>,
    status: Arc<RwLock<ConnectionInfo>>,
    /// Set while quitting so the core is not started again. / 退出中，不再拉起核心。
    quitting: Arc<AtomicBool>,
    /// Set while the system service is being changed. / 正在变更系统服务。
    held: Arc<AtomicBool>,
}

/// Keeps the app from starting a core of its own until dropped.
/// 存在期间应用不会自行拉起核心。
pub struct SpawnHold(Arc<AtomicBool>);

impl Drop for SpawnHold {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

impl CoreClient {
    /// Spawn the background connection actor. / 启动后台连接任务。
    ///
    /// With `use_system_service`, an installed system service always takes
    /// precedence over a core spawned by the GUI.
    /// `use_system_service` 为真时，已安装的系统服务始终优先于 GUI 自行拉起的核心。
    pub fn spawn(socket_path: PathBuf, config_dir: PathBuf, use_system_service: bool) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(64);
        let quitting = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicBool::new(false));
        let (event_tx, _) = broadcast::channel(1024);
        let (status_tx, _) = broadcast::channel(16);
        let status = Arc::new(RwLock::new(ConnectionInfo::default()));
        let actor = Actor {
            socket_path,
            config_dir,
            use_system_service,
            event_tx: event_tx.clone(),
            status_tx: status_tx.clone(),
            status: status.clone(),
            quitting: quitting.clone(),
            held: held.clone(),
        };
        tauri::async_runtime::spawn(actor.run(cmd_rx));
        Self {
            cmd_tx,
            event_tx,
            status_tx,
            status,
            quitting,
            held,
        }
    }

    /// Stop starting cores while the system service is being changed.
    /// 变更系统服务期间暂停拉起核心。
    pub fn hold(&self) -> SpawnHold {
        self.held.store(true, Ordering::Relaxed);
        SpawnHold(self.held.clone())
    }

    /// Ask a core started by the GUI to exit; the system service keeps running.
    /// 请求由 GUI 拉起的核心退出；系统服务会继续运行。
    pub async fn shutdown_core(&self) {
        self.quitting.store(true, Ordering::Relaxed);
        self.stop_managed_core().await;
    }

    /// Like `shutdown_core`, for an app that keeps running. / 同上，但应用继续运行。
    pub async fn stop_managed_core(&self) {
        let request = self.request(IpcRequest::Shutdown);
        if let Ok(Ok(IpcResponse::Error { message })) =
            tokio::time::timeout(SHUTDOWN_TIMEOUT, request).await
        {
            tracing::debug!("核心未退出: {message}");
        }
    }

    pub async fn request(&self, request: IpcRequest) -> Result<IpcResponse, String> {
        let timeout = match request {
            IpcRequest::FetchSubscription { .. } => FETCH_TIMEOUT,
            _ => REQUEST_TIMEOUT,
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        self.cmd_tx
            .send(ClientCommand::Request {
                request,
                reply: reply_tx,
            })
            .await
            .map_err(|_| "核心客户端已停止".to_string())?;
        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("核心连接已关闭".to_string()),
            Err(_) => Err("请求 hostdns-core 超时".to_string()),
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<CoreEvent> {
        self.event_tx.subscribe()
    }

    pub fn subscribe_status(&self) -> broadcast::Receiver<ConnectionInfo> {
        self.status_tx.subscribe()
    }

    pub async fn connection(&self) -> ConnectionInfo {
        self.status.read().await.clone()
    }
}

struct Actor {
    socket_path: PathBuf,
    config_dir: PathBuf,
    use_system_service: bool,
    event_tx: broadcast::Sender<CoreEvent>,
    status_tx: broadcast::Sender<ConnectionInfo>,
    status: Arc<RwLock<ConnectionInfo>>,
    /// Set while quitting so the core is not started again. / 退出中，不再拉起核心。
    quitting: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
}

impl Actor {
    async fn set_status(&self, connected: bool, message: Option<String>) {
        let info = ConnectionInfo { connected, message };
        let mut guard = self.status.write().await;
        if *guard == info {
            return;
        }
        *guard = info.clone();
        drop(guard);
        let _ = self.status_tx.send(info);
    }

    async fn run(self, mut cmd_rx: mpsc::Receiver<ClientCommand>) {
        let mut last_spawn: Option<std::time::Instant> = None;
        let start_error = StartError::default();
        loop {
            // Re-evaluated on every attempt so installing the service is picked up.
            // 每次重连都重新判断，以便识别新安装的系统服务。
            let managed = self.use_system_service && hostdns_common::system_service_installed();
            let endpoint = if managed {
                hostdns_common::system_socket_path().unwrap_or_else(|| self.socket_path.clone())
            } else {
                self.socket_path.clone()
            };
            match connect_stream(&endpoint).await {
                Ok(stream) => {
                    set_start_error(&start_error, None);
                    self.set_status(true, None).await;
                    run_connected(stream, &mut cmd_rx, &self.event_tx).await;
                    self.set_status(
                        false,
                        Some("与 hostdns-core 的连接已断开，正在重连…".to_string()),
                    )
                    .await;
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
                Err(err) => {
                    let should_spawn = last_spawn
                        .map(|t| t.elapsed() >= SPAWN_COOLDOWN)
                        .unwrap_or(true);
                    // A second core would fight the service for port 53.
                    // 再拉起一个核心会与系统服务争用 53 端口。
                    let held = self.held.load(Ordering::Relaxed);
                    if should_spawn
                        && !managed
                        && !held
                        && !self.quitting.load(Ordering::Relaxed)
                    {
                        last_spawn = Some(std::time::Instant::now());
                        if let Err(spawn_err) =
                            spawn_core(&self.socket_path, &self.config_dir, &start_error)
                        {
                            set_start_error(&start_error, Some(spawn_err));
                        }
                    }
                    let reason = start_error.lock().ok().and_then(|guard| guard.clone());
                    self.set_status(
                        false,
                        Some(if held {
                            "正在等待系统授权并更新服务…".to_string()
                        } else if managed {
                            format!("无法连接 HostDNS 系统服务（{err}），正在重试…若持续失败，请重新安装系统服务")
                        } else if let Some(reason) = reason {
                            format!("核心服务启动失败：{reason}")
                        } else {
                            format!("未连接到 hostdns-core（{err}），正在重试…")
                        }),
                    )
                    .await;
                    let deadline = tokio::time::sleep(RECONNECT_DELAY);
                    tokio::pin!(deadline);
                    loop {
                        tokio::select! {
                            _ = &mut deadline => break,
                            cmd = cmd_rx.recv() => match cmd {
                                Some(ClientCommand::Request { reply, .. }) => {
                                    let _ = reply.send(Err("hostdns-core 未运行或未连接".to_string()));
                                }
                                None => return,
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(unix)]
type CoreStream = tokio::net::UnixStream;

#[cfg(unix)]
async fn connect_stream(path: &Path) -> Result<CoreStream, String> {
    tokio::net::UnixStream::connect(path)
        .await
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(windows)]
type CoreStream = tokio::net::windows::named_pipe::NamedPipeClient;

#[cfg(windows)]
async fn connect_stream(_path: &Path) -> Result<CoreStream, String> {
    use tokio::net::windows::named_pipe::ClientOptions;
    ClientOptions::new()
        .open(r"\\.\pipe\hostdns-core")
        .map_err(|e| e.to_string())
}

pub(crate) fn find_core_binary() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("HOSTDNS_CORE_BIN") {
        let candidate = PathBuf::from(path);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["hostdns-core", "hostdns-core.exe"] {
                let candidate = dir.join(name);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    for profile in ["release", "debug"] {
        let candidate = workspace_root
            .join("target")
            .join(profile)
            .join("hostdns-core");
        if candidate.exists() {
            return Some(candidate);
        }
        let windows_candidate = workspace_root
            .join("target")
            .join(profile)
            .join("hostdns-core.exe");
        if windows_candidate.exists() {
            return Some(windows_candidate);
        }
    }
    None
}

/// Shorten the core's stderr to its first two lines. / 将核心的错误输出精简为前两行。
fn summarize_start_error(stderr: &str, status: &str) -> String {
    let text = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    if text.contains("unexpected argument") {
        // An older core rejects options this GUI passes. / 旧版核心不认识当前界面传入的参数。
        return "核心程序与界面版本不一致，请重新构建核心（pnpm sidecar:dev）后重启应用".to_string();
    }
    if text.is_empty() {
        return format!("进程已退出（{status}）");
    }
    text.chars().take(MAX_START_ERROR_CHARS).collect()
}

fn spawn_core(
    socket_path: &Path,
    config_dir: &Path,
    start_error: &StartError,
) -> Result<(), String> {
    if std::env::var_os("HOSTDNS_NO_AUTOSPAWN").is_some() {
        return Err("已禁用自动拉起".to_string());
    }
    let Some(binary) = find_core_binary() else {
        return Err("未找到 hostdns-core 可执行文件".to_string());
    };
    std::process::Command::new(&binary)
        .arg("--config-dir")
        .arg(config_dir)
        .arg("--socket")
        .arg(socket_path)
        .arg("--gui-managed")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map(|mut child| {
            let start_error = start_error.clone();
            // Reap the child when it exits and keep the reason if it failed.
            // 子进程退出后回收，失败时保留原因。
            std::thread::spawn(move || {
                let mut output = Vec::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_end(&mut output);
                }
                if let Ok(status) = child.wait() {
                    if !status.success() {
                        let stderr = String::from_utf8_lossy(&output);
                        let error = summarize_start_error(&stderr, &status.to_string());
                        set_start_error(&start_error, Some(error));
                    }
                }
            });
        })
        .map_err(|e| format!("无法运行 {}: {e}", binary.display()))
}

fn encode_line(frame: &IpcMessage) -> std::io::Result<Vec<u8>> {
    let mut data = serde_json::to_vec(frame).map_err(std::io::Error::other)?;
    data.push(b'\n');
    Ok(data)
}

async fn write_line<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &IpcMessage,
) -> std::io::Result<()> {
    write_encoded(writer, &encode_line(frame)?).await
}

async fn write_encoded<W: AsyncWrite + Unpin>(
    writer: &mut W,
    data: &[u8],
) -> std::io::Result<()> {
    writer.write_all(data).await?;
    writer.flush().await
}

async fn run_connected<S>(
    stream: S,
    cmd_rx: &mut mpsc::Receiver<ClientCommand>,
    event_tx: &broadcast::Sender<CoreEvent>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (read_half, mut write_half) = tokio::io::split(stream);
    // `Lines::next_line` is cancellation safe; `read_line` would drop partially
    // read frames whenever another `select!` branch wins.
    // `Lines::next_line` 可安全取消；`read_line` 在其他分支先完成时会丢失已读的半帧。
    let mut lines = BufReader::new(read_half).lines();
    let mut pending: HashMap<u64, oneshot::Sender<Result<IpcResponse, String>>> = HashMap::new();
    let mut next_id = 1u64;
    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let hello = IpcMessage::Request {
        id: 0,
        request: IpcRequest::Hello {
            version: hostdns_common::IPC_VERSION.to_string(),
            pid: std::process::id(),
        },
    };
    if write_line(&mut write_half, &hello).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            read = lines.next_line() => {
                match read {
                    Ok(None) | Err(_) => break,
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            match serde_json::from_str::<IpcMessage>(trimmed) {
                                Ok(IpcMessage::Response { id, response }) => {
                                    if let Some(reply) = pending.remove(&id) {
                                        let _ = reply.send(Ok(response));
                                    }
                                }
                                Ok(IpcMessage::Event { event }) => {
                                    let _ = event_tx.send(event);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(ClientCommand::Request { request, reply }) => {
                        let id = next_id;
                        next_id = next_id.wrapping_add(1);
                        let frame = IpcMessage::Request { id, request };
                        let data = match encode_line(&frame) {
                            Ok(data) if data.len() <= MAX_IPC_FRAME_BYTES => data,
                            Ok(_) => {
                                // The core would drop the connection. / 核心会因此断开连接。
                                let _ = reply.send(Err("内容过大，超过 16 MB 上限".to_string()));
                                continue;
                            }
                            Err(err) => {
                                let _ = reply.send(Err(format!("编码请求失败: {err}")));
                                continue;
                            }
                        };
                        if write_encoded(&mut write_half, &data).await.is_err() {
                            let _ = reply.send(Err("写入 IPC 失败".to_string()));
                            break;
                        }
                        pending.insert(id, reply);
                    }
                    None => return,
                }
            }
            _ = heartbeat.tick() => {
                let frame = IpcMessage::Request {
                    id: 0,
                    request: IpcRequest::Heartbeat {
                        ts_ms: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64,
                    },
                };
                if write_line(&mut write_half, &frame).await.is_err() {
                    break;
                }
            }
        }
    }
    for (_, reply) in pending.drain() {
        let _ = reply.send(Err("与 hostdns-core 的连接已断开".to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_error_is_readable() {
        let outdated = "error: unexpected argument '--gui-managed' found\n\nUsage: hostdns-core";
        assert!(summarize_start_error(outdated, "exit status: 2").contains("版本不一致"));
        assert_eq!(
            summarize_start_error("\n绑定失败\n\n详情\n忽略\n", "exit status: 1"),
            "绑定失败 详情"
        );
        assert_eq!(
            summarize_start_error("", "signal: 9"),
            "进程已退出（signal: 9）"
        );
        let long = "长".repeat(1_000);
        assert_eq!(
            summarize_start_error(&long, "").chars().count(),
            MAX_START_ERROR_CHARS
        );
    }

    async fn next_request_id<R: AsyncRead + Unpin>(
        lines: &mut tokio::io::Lines<BufReader<R>>,
    ) -> u64 {
        loop {
            let line = lines.next_line().await.unwrap().expect("client closed");
            match serde_json::from_str::<IpcMessage>(&line).unwrap() {
                // id 0 is hello/heartbeat. / id 0 为握手与心跳。
                IpcMessage::Request { id, .. } if id != 0 => return id,
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn response_survives_interruption_by_another_request() {
        let (client, server) = tokio::io::duplex(1024 * 1024);
        let (cmd_tx, mut cmd_rx) = mpsc::channel(4);
        let (event_tx, _events) = broadcast::channel(4);
        let actor =
            tokio::spawn(async move { run_connected(client, &mut cmd_rx, &event_tx).await });
        let (server_read, mut server_write) = tokio::io::split(server);
        let mut requests = BufReader::new(server_read).lines();

        let (first_tx, first_rx) = oneshot::channel();
        let first = ClientCommand::Request {
            request: IpcRequest::ReadSystemHosts,
            reply: first_tx,
        };
        assert!(cmd_tx.send(first).await.is_ok());
        let id = next_request_id(&mut requests).await;

        let content = "10.0.0.1 a.dev.com ".repeat(2_000);
        let mut frame = serde_json::to_vec(&IpcMessage::Response {
            id,
            response: IpcResponse::Text {
                content: content.clone(),
            },
        })
        .unwrap();
        frame.push(b'\n');
        let (head, tail) = frame.split_at(frame.len() / 2);
        server_write.write_all(head).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Interrupt the half-finished read with another command. / 用另一条命令打断读取。
        let (second_tx, _second_rx) = oneshot::channel();
        let second = ClientCommand::Request {
            request: IpcRequest::GetState,
            reply: second_tx,
        };
        assert!(cmd_tx.send(second).await.is_ok());
        next_request_id(&mut requests).await;
        server_write.write_all(tail).await.unwrap();

        let reply = tokio::time::timeout(Duration::from_secs(2), first_rx)
            .await
            .expect("response was lost")
            .unwrap()
            .unwrap();
        match reply {
            IpcResponse::Text { content: got } => assert_eq!(got, content),
            other => panic!("unexpected response: {other:?}"),
        }
        actor.abort();
    }
}
