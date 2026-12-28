//! Embedded HTTP diagnostic service (`check.hostdns.internal:5380`).
//! 内嵌 HTTP 诊断服务（`check.hostdns.internal:5380`），供手机扫码验证连通性。

use arc_swap::ArcSwap;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use serde::Serialize;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::acl::{canonical_ip, is_source_allowed};
use crate::observability::{now_ms, MetricsTracker};
use crate::server::{is_diag_domain, RuntimeConfig};

/// How many consecutive ports to probe when the preferred port is taken.
/// 首选端口被占用时向后探测的端口数。
const DIAG_PORT_PROBES: u16 = 20;

/// Dynamic state shown by the diagnostic page. / 诊断页展示的动态状态。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagInfo {
    pub host_lan_ip: Option<IpAddr>,
    pub host_ips: Vec<IpAddr>,
    pub active_env_group: Option<String>,
    pub active_general_groups: Vec<String>,
    /// Environment names of devices bound to their own environment.
    /// 绑定了专属环境的设备对应的环境名。
    pub device_envs: HashMap<IpAddr, String>,
    pub diag_port: u16,
    pub hostname: String,
}

impl DiagInfo {
    /// Environment this device actually resolves with. / 该设备实际使用的环境。
    fn env_for(&self, source: IpAddr) -> Option<&str> {
        self.device_envs
            .get(&canonical_ip(source))
            .or(self.active_env_group.as_ref())
            .map(String::as_str)
    }
}

/// Shared diagnostic HTTP context. / 诊断 HTTP 共享上下文。
pub struct DiagContext {
    pub info: ArcSwap<DiagInfo>,
    /// Live DNS access settings, also applied to this page. / DNS 访问控制设置，同样用于诊断页。
    access: Option<Arc<ArcSwap<RuntimeConfig>>>,
    /// Records visits so the desktop can show how far a phone got.
    /// 记录访问情况，供桌面端展示手机接入进度。
    metrics: Option<Arc<MetricsTracker>>,
}

impl DiagContext {
    pub fn new(info: DiagInfo) -> Self {
        Self {
            info: ArcSwap::from_pointee(info),
            access: None,
            metrics: None,
        }
    }

    pub fn with_metrics(mut self, metrics: Arc<MetricsTracker>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Check access and note the visit. / 校验访问权限并记录访问。
    fn admit(&self, source: IpAddr, headers: &HeaderMap) -> bool {
        let allowed = self.allows(source);
        if let Some(metrics) = &self.metrics {
            if allowed {
                metrics.note_page(source, now_ms(), is_diag_domain(&request_host(headers)));
            } else {
                metrics.note_blocked(source, now_ms());
            }
        }
        allowed
    }

    pub fn with_access(mut self, access: Arc<ArcSwap<RuntimeConfig>>) -> Self {
        self.access = Some(access);
        self
    }

    fn allows(&self, source: IpAddr) -> bool {
        self.access.as_ref().map_or(true, |access| {
            let config = access.load();
            is_source_allowed(
                source,
                config.acl_enabled,
                config.paired_only,
                &config.paired_devices,
            )
        })
    }

    pub fn update(&self, info: DiagInfo) {
        self.info.store(Arc::new(info));
    }
}

/// Running diagnostic HTTP server handle. / 运行中的诊断 HTTP 服务句柄。
pub struct DiagServer {
    pub port: u16,
    handles: Vec<JoinHandle<()>>,
}

impl DiagServer {
    pub fn stop(&self) {
        for handle in &self.handles {
            handle.abort();
        }
    }

    /// Stop and wait until the port is released. / 停止并等待端口释放。
    pub async fn stop_and_wait(self) {
        self.stop();
        for handle in self.handles {
            let _ = handle.await;
        }
    }
}

/// Status payload returned by `/api/status`. / `/api/status` 返回的状态载荷。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagStatus {
    source_ip: IpAddr,
    host_lan_ip: Option<IpAddr>,
    host_ips: Vec<IpAddr>,
    active_env_group: Option<String>,
    active_general_groups: Vec<String>,
    diag_port: u16,
    warnings: Vec<String>,
}

/// Host name the client used, without the port. / 客户端访问时使用的主机名（不含端口）。
fn request_host(headers: &HeaderMap) -> String {
    headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(':').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn denied() -> Response {
    (StatusCode::FORBIDDEN, "该设备未被允许访问 HostDNS").into_response()
}

/// Bind every address on one port, or fail without keeping any of them.
/// 在同一端口绑定全部地址，任一失败则全部放弃。
async fn bind_all(bind_ips: &[IpAddr], port: u16) -> std::io::Result<Vec<TcpListener>> {
    // Some systems let a specific address shadow another program's wildcard listener,
    // so probe the wildcard address first.
    // 部分系统允许具体地址遮蔽其他程序的通配监听，因此先探测通配地址。
    drop(TcpListener::bind(("0.0.0.0", port)).await?);
    let mut listeners = Vec::with_capacity(bind_ips.len());
    for ip in bind_ips {
        listeners.push(TcpListener::bind((*ip, port)).await?);
    }
    Ok(listeners)
}

/// Start the diagnostic HTTP server on the given addresses, incrementing the port on conflicts.
/// 启动诊断 HTTP 服务；端口冲突时自动递增探测。
///
/// Time: O(P) bind attempts (P <= 21). Space: O(1). / 时间复杂度 O(P)，空间复杂度 O(1)。
pub async fn start_diag_server(
    ctx: Arc<DiagContext>,
    bind_ips: &[IpAddr],
    preferred_port: u16,
) -> Result<DiagServer, String> {
    let mut bound: Option<(Vec<TcpListener>, u16)> = None;
    let mut last_err = String::new();
    for offset in 0..=DIAG_PORT_PROBES {
        let Some(port) = preferred_port.checked_add(offset) else {
            break;
        };
        match bind_all(bind_ips, port).await {
            Ok(listeners) => {
                bound = Some((listeners, port));
                break;
            }
            Err(err) => {
                last_err = format!("端口 {port}: {err}");
                if err.kind() != std::io::ErrorKind::AddrInUse
                    && err.kind() != std::io::ErrorKind::PermissionDenied
                {
                    break;
                }
            }
        }
    }
    let Some((listeners, port)) = bound else {
        return Err(format!("诊断 HTTP 服务启动失败: {last_err}"));
    };
    let mut info = (*ctx.info.load_full()).clone();
    info.diag_port = port;
    ctx.update(info);

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/status", get(status_handler))
        .route("/api/ping", get(ping_handler))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .with_state(ctx);
    let handles = listeners
        .into_iter()
        .map(|listener| {
            let app = app.clone();
            tokio::spawn(async move {
                if let Err(err) = axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                {
                    tracing::warn!("诊断 HTTP 服务异常退出: {err}");
                }
            })
        })
        .collect();
    Ok(DiagServer { port, handles })
}

/// Reached by the page through the check domain, which proves that DNS works.
/// 由诊断页通过诊断域名访问，成功即说明 DNS 已生效。
async fn ping_handler(
    State(ctx): State<Arc<DiagContext>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !ctx.admit(peer.ip(), &headers) {
        return denied();
    }
    StatusCode::NO_CONTENT.into_response()
}

fn build_warnings(source: IpAddr, host: &str, info: &DiagInfo) -> Vec<String> {
    let mut warnings = Vec::new();
    let is_v6 = matches!(source, IpAddr::V6(v6) if v6.to_ipv4_mapped().is_none());
    if is_v6 {
        warnings.push(
            "检测到 IPv6 来源：若手机通过 IPv6 DNS 解析，可能绕过本工具。请在 Wi-Fi 设置中关闭 IPv6，或确认 DNS 仅指向宿主机 IPv4。"
                .to_string(),
        );
    }
    if !host.is_empty() && !is_diag_domain(host) {
        warnings.push(format!(
            "当前访问地址为 {host}，不是诊断域名 check.hostdns.internal：可能未经过本工具 DNS 解析（请检查是否开启 DoH / 私人 DNS / 代理，或直接使用 IP 访问）。"
        ));
    }
    if info.host_lan_ip.is_none() {
        warnings.push("宿主机尚未探测到可用的局域网 IPv4 网卡，请检查 Wi-Fi / 以太网连接。".to_string());
    }
    warnings
}

async fn status_handler(
    State(ctx): State<Arc<DiagContext>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !ctx.admit(peer.ip(), &headers) {
        return denied();
    }
    let info = ctx.info.load_full();
    let warnings = build_warnings(peer.ip(), &request_host(&headers), &info);
    Json(DiagStatus {
        source_ip: peer.ip(),
        host_lan_ip: info.host_lan_ip,
        host_ips: info.host_ips.clone(),
        active_env_group: info.env_for(peer.ip()).map(str::to_string),
        active_general_groups: info.active_general_groups.clone(),
        diag_port: info.diag_port,
        warnings,
    })
    .into_response()
}

async fn index_handler(
    State(ctx): State<Arc<DiagContext>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !ctx.admit(peer.ip(), &headers) {
        return denied();
    }
    let info = ctx.info.load_full();
    // Opening the page by address is the normal first step, not something to warn about.
    // 用 IP 打开诊断页是正常的第一步，无需警告。
    let warnings = build_warnings(peer.ip(), "", &info);
    let connected = is_diag_domain(&request_host(&headers));
    let env_name = info.env_for(peer.ip());
    Html(render_page(peer.ip(), &info, env_name, &warnings, connected)).into_response()
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

const PAGE: &str = include_str!("diag_page.html");

/// `connected`: this request itself was resolved by HostDNS. Otherwise the page keeps
/// probing the check domain and updates itself once the device's DNS is changed.
/// `connected`：本次访问已由 HostDNS 解析；否则页面会持续探测诊断域名，DNS 改好后自动更新。
fn render_page(
    source: IpAddr,
    info: &DiagInfo,
    env_name: Option<&str>,
    warnings: &[String],
    connected: bool,
) -> String {
    let warnings_html = if warnings.is_empty() {
        String::new()
    } else {
        let items: String = warnings
            .iter()
            .map(|warning| format!("<li>{}</li>", escape_html(warning)))
            .collect();
        format!("<h2>注意</h2><ul class=\"warnings\">{items}</ul>")
    };
    let host_ip = info
        .host_lan_ip
        .map_or_else(|| "未找到局域网地址".to_string(), |ip| ip.to_string());
    let general = if info.active_general_groups.is_empty() {
        "无".to_string()
    } else {
        info.active_general_groups.join("、")
    };
    // User-controlled names go last so they cannot introduce another placeholder.
    // 用户可控的名称最后替换，避免引入其他占位符。
    PAGE.replace("__STATE__", if connected { "ok" } else { "wait" })
        .replace("__PORT__", &info.diag_port.to_string())
        .replace("__HOST_IP__", &host_ip)
        .replace("__SOURCE_IP__", &canonical_ip(source).to_string())
        .replace("__WARNINGS__", &warnings_html)
        .replace("__GENERAL__", &escape_html(&general))
        .replace("__ENV__", &escape_html(env_name.unwrap_or("未选择环境")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv6Addr;

    #[test]
    fn warnings_detect_ipv6_and_non_diag_host() {
        let info = DiagInfo {
            host_lan_ip: Some("192.168.1.10".parse().unwrap()),
            diag_port: 5380,
            hostname: "mac".into(),
            ..DiagInfo::default()
        };
        assert!(build_warnings("192.168.1.50".parse().unwrap(), "check.hostdns.internal", &info).is_empty());
        let w = build_warnings("192.168.1.50".parse().unwrap(), "192.168.1.10", &info);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("不是诊断域名"));
        let v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let w = build_warnings(v6, "check.hostdns.internal", &info);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("IPv6"));
    }

    #[test]
    fn page_shows_the_environment_bound_to_the_device() {
        let bound: IpAddr = "192.168.1.50".parse().unwrap();
        let info = DiagInfo {
            active_env_group: Some("开发".into()),
            device_envs: HashMap::from([(bound, "预发".to_string())]),
            ..DiagInfo::default()
        };
        assert_eq!(info.env_for(bound), Some("预发"));
        assert_eq!(info.env_for("192.168.1.51".parse().unwrap()), Some("开发"));
    }

    #[test]
    fn access_follows_dns_acl() {
        let info = DiagInfo::default();
        assert!(DiagContext::new(info.clone()).allows("8.8.8.8".parse().unwrap()));
        let access = Arc::new(ArcSwap::from_pointee(RuntimeConfig {
            ttl_seconds: 1,
            acl_enabled: true,
            paired_only: true,
            paired_devices: vec!["192.168.1.50".parse().unwrap()],
        }));
        let ctx = DiagContext::new(info).with_access(access);
        assert!(ctx.allows("127.0.0.1".parse().unwrap()));
        assert!(ctx.allows("192.168.1.50".parse().unwrap()));
        assert!(!ctx.allows("192.168.1.51".parse().unwrap()));
    }

    #[test]
    fn html_escapes_user_controlled_values() {
        let info = DiagInfo {
            host_lan_ip: Some("192.168.1.10".parse().unwrap()),
            active_env_group: Some("<script>alert(1)</script>".into()),
            diag_port: 5380,
            hostname: "mac".into(),
            ..DiagInfo::default()
        };
        let source = "192.168.1.50".parse().unwrap();
        let html = render_page(source, &info, info.env_for(source), &[], true);
        assert!(html.contains("data-state=\"ok\""));
        for placeholder in ["__STATE__", "__PORT__", "__HOST_IP__", "__ENV__"] {
            assert!(!html.contains(placeholder), "left over: {placeholder}");
        }
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("192.168.1.50"));
        assert!(html.contains("192.168.1.10"));
    }
}
