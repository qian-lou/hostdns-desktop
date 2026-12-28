//! Application state orchestration for the privileged core daemon.
//! 特权核心守护进程的应用状态编排。

use arc_swap::ArcSwap;
use hostdns_common::{
    AppConfig, CoreEvent, GroupDiagnostics, GroupKind, NetInterface, ServiceStatus, StateSnapshot,
    TeamEnvironment,
};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::acl::{canonical_ip, RateLimiter};
use crate::diag::{start_diag_server, DiagContext, DiagInfo, DiagServer};
use crate::engine::{active_groups_in_priority, compile_rules, new_shared_engine, SharedRuleEngine};
use crate::global_dns::{self, DnsBackend, TakeoverRecord};
use crate::netif::{self, DnsBackup};
use crate::observability::{now_ms, LogPipeline, MetricsTracker};
use crate::resolver_macos;
use crate::server::{
    resolve_bind_ips, start_dns_listeners, DnsRuntime, RunningDnsService, RuntimeConfig, StartError,
};
use crate::subscription;
use crate::upstream::{ResolverSettings, UpstreamResolver};

/// Interval for metrics broadcasts. / 指标广播间隔。
const METRICS_INTERVAL: Duration = Duration::from_secs(1);
/// Interval for interface change polling. / 网卡变更轮询间隔。
const NETWORK_POLL_INTERVAL: Duration = Duration::from_secs(3);
/// Interval for GUI heartbeat and subscription scheduling ticks. / GUI 心跳与订阅调度轮询间隔。
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(1);
/// Default GUI heartbeat timeout before global takeover rollback. / 全局接管自动回滚的默认 GUI 心跳超时。
const DEFAULT_HEARTBEAT_TIMEOUT_MS: u64 = 10_000;
/// Global takeover requires the standard DNS port. / 全局接管要求标准 DNS 端口。
const TAKEOVER_DNS_PORT: u16 = 53;
/// Automatic start attempts (one per network poll) after a failed rebind.
/// 重新绑定失败后的自动重试次数（每次网卡轮询一次）。
const REBIND_RETRIES: u32 = 5;

/// Filesystem endpoints used by the core. / 核心使用的文件系统端点。
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub socket_path: PathBuf,
}

impl AppPaths {
    pub fn new(config_dir: PathBuf, socket_path: Option<PathBuf>) -> Self {
        let config_file = config_dir.join("config.json");
        let socket_path = socket_path.unwrap_or_else(|| config_dir.join("core.sock"));
        Self {
            config_dir,
            config_file,
            socket_path,
        }
    }

    pub fn default_paths() -> Self {
        let config_dir = std::env::var_os("HOSTDNS_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| dirs::config_dir().map(|dir| dir.join("hostdns")))
            .unwrap_or_else(|| PathBuf::from("./hostdns-data"));
        let socket = std::env::var_os("HOSTDNS_SOCKET").map(PathBuf::from);
        Self::new(config_dir, socket)
    }
}

/// Optional in-memory overrides for development runs. / 开发运行时的内存覆盖项。
#[derive(Debug, Clone, Default)]
pub struct LoadOverrides {
    pub dns_port: Option<u16>,
    pub diag_port: Option<u16>,
    pub auto_start: Option<bool>,
}

struct ServiceSlot {
    dns: Option<RunningDnsService>,
    diag: Option<DiagServer>,
    status: ServiceStatus,
}

/// Shared core application state. / 共享的核心应用状态。
pub struct AppState {
    pub paths: AppPaths,
    pub config: RwLock<AppConfig>,
    pub engine: SharedRuleEngine,
    pub diagnostics: RwLock<Vec<GroupDiagnostics>>,
    pub upstream: Arc<UpstreamResolver>,
    pub limiter: Arc<RateLimiter>,
    pub metrics: Arc<MetricsTracker>,
    pub logs: Arc<LogPipeline>,
    pub runtime_config: Arc<ArcSwap<RuntimeConfig>>,
    pub diag_ips: Arc<ArcSwap<Vec<IpAddr>>>,
    pub diag_ctx: Arc<DiagContext>,
    pub interfaces: RwLock<Vec<NetInterface>>,
    pub selected_lan_ip: RwLock<Option<IpAddr>>,
    pub dhcp: RwLock<DnsBackup>,
    pub resolver_domains: RwLock<Vec<String>>,
    pub hostname: String,
    pub gui_connected: AtomicBool,
    pub gui_last_heartbeat_ms: AtomicU64,
    heartbeat_timeout_ms: AtomicU64,
    dns_backend: RwLock<Box<dyn DnsBackend>>,
    global_takeover_active: AtomicBool,
    dns_recovery_notice: RwLock<Option<String>>,
    subscription_inflight: Mutex<HashSet<String>>,
    service: Mutex<ServiceSlot>,
    interface_fingerprint: Mutex<Vec<(String, IpAddr)>>,
    /// Serializes config changes and listener start/stop. / 串行化配置变更与监听启停。
    lifecycle: tokio::sync::Mutex<()>,
    rebind_retries: AtomicU32,
    gui_managed: AtomicBool,
    shutdown: Notify,
}

/// Load config from disk, returning `None` when missing or invalid. / 从磁盘读取配置。
pub fn load_config(path: &Path) -> Option<AppConfig> {
    let raw = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<AppConfig>(&raw) {
        Ok(config) => Some(config),
        Err(err) => {
            tracing::warn!("配置文件解析失败，使用默认配置: {err}");
            None
        }
    }
}

fn resolver_domains_path(config_dir: &Path) -> PathBuf {
    config_dir.join("resolver_domains.json")
}

/// Domains the user asked to take over; adopts files written by older versions.
/// 用户要求接管的域名；兼容旧版本已写入的文件。
fn load_resolver_domains(config_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(resolver_domains_path(config_dir))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(resolver_macos::managed_domains)
}

/// Load the config, moving an unreadable file aside so that the next save cannot
/// destroy the user's rules. Returns the config and an optional user notice.
/// 读取配置；文件无法读取或解析时先将其移走保留，避免下次保存覆盖用户规则。
/// 返回配置与可选的用户提示。
pub fn load_config_or_preserve(path: &Path) -> (AppConfig, Option<String>) {
    let reason = match std::fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<AppConfig>(&raw) {
            Ok(config) => return (config, None),
            Err(err) => err.to_string(),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return (AppConfig::default(), None);
        }
        Err(err) => err.to_string(),
    };
    let backup = path.with_extension(format!("json.corrupt-{}", now_ms()));
    let notice = match std::fs::rename(path, &backup) {
        Ok(()) => format!(
            "配置文件无法读取（{reason}），已使用默认配置。原文件保留在 {}",
            backup.display()
        ),
        Err(err) => format!(
            "配置文件无法读取（{reason}），且备份失败（{err}）。请先手动备份 {} 再修改设置",
            path.display()
        ),
    };
    tracing::error!("{notice}");
    (AppConfig::default(), Some(notice))
}

/// Persist config atomically. / 原子持久化配置。
pub fn save_config_file(path: &Path, config: &AppConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(config)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, json)?;
    // Subscription tokens are stored in here. / 其中可能包含订阅访问令牌。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn detect_hostname() -> String {
    if let Ok(name) = std::env::var("HOSTNAME") {
        if !name.trim().is_empty() {
            return name;
        }
    }
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "hostdns-host".to_string())
}

/// Name of an enabled environment, whether personal or from the team.
/// 已启用环境的名称（个人或团队环境）。
fn environment_name(config: &AppConfig, team: &[TeamEnvironment], id: &str) -> Option<String> {
    config
        .groups
        .iter()
        .find(|group| group.id == id && group.kind == GroupKind::Environment && group.enabled)
        .map(|group| group.name.clone())
        .or_else(|| {
            team.iter()
                .find(|environment| environment.id == id)
                .map(|environment| environment.name.clone())
        })
}

/// What the check page shows for a config. / 诊断页展示的配置信息。
fn diag_info(config: &AppConfig, lan_ip: Option<IpAddr>, port: u16, hostname: &str) -> DiagInfo {
    let team = config.team_environments();
    DiagInfo {
        host_lan_ip: lan_ip,
        // Only the LAN address is published: other interfaces (VPN etc.) are private.
        // 仅公开局域网地址，其他网卡（如 VPN）不对外展示。
        host_ips: lan_ip.into_iter().collect(),
        active_env_group: config
            .active_env_group
            .as_deref()
            .and_then(|id| environment_name(config, &team, id)),
        active_general_groups: active_groups_in_priority(config)
            .into_iter()
            .filter(|group| group.kind == GroupKind::General)
            .map(|group| group.name.clone())
            .collect(),
        device_envs: config
            .device_env_bindings
            .iter()
            .filter_map(|binding| {
                environment_name(config, &team, &binding.env_group_id)
                    .map(|name| (canonical_ip(binding.ip), name))
            })
            .collect(),
        diag_port: port,
        hostname: hostname.to_string(),
    }
}

/// Preserve core-managed subscription runtime fields when the GUI saves config.
/// GUI 保存配置时保留核心托管的订阅运行态字段。
///
/// Time: O(S^2) for S subscriptions (typically tiny). Space: O(S). / 时间复杂度 O(S²)，空间复杂度 O(S)。
fn merge_subscription_runtime(old: &AppConfig, new: &mut AppConfig) {
    for sub in &mut new.subscriptions {
        if let Some(prev) = old
            .subscriptions
            .iter()
            .find(|s| s.id == sub.id && s.url == sub.url)
        {
            sub.content = prev.content.clone();
            sub.etag = prev.etag.clone();
            sub.last_checked_ms = prev.last_checked_ms;
            sub.last_success_ms = prev.last_success_ms;
            sub.last_error = prev.last_error.clone();
            sub.last_changed_ms = prev.last_changed_ms;
            sub.pending_diff = prev.pending_diff.clone();
            sub.pending_content = prev.pending_content.clone();
        } else {
            // New or re-pointed subscription: nothing in it has been approved yet.
            // 新增或更换地址的订阅：尚无任何已确认内容。
            sub.content = String::new();
            sub.etag = None;
            sub.last_checked_ms = None;
            sub.last_success_ms = None;
            sub.last_error = None;
            sub.last_changed_ms = None;
            sub.pending_diff = None;
            sub.pending_content = None;
        }
    }
}

fn default_heartbeat_timeout_ms() -> u64 {
    std::env::var("HOSTDNS_HEARTBEAT_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value >= 100)
        .unwrap_or(DEFAULT_HEARTBEAT_TIMEOUT_MS)
}

impl AppState {
    pub fn load(paths: AppPaths) -> Arc<Self> {
        Self::load_with_overrides(paths, LoadOverrides::default())
    }

    pub fn load_with_overrides(paths: AppPaths, overrides: LoadOverrides) -> Arc<Self> {
        Self::load_with_backend(paths, overrides, global_dns::system_backend())
    }

    pub fn load_with_backend(
        paths: AppPaths,
        overrides: LoadOverrides,
        backend: Box<dyn DnsBackend>,
    ) -> Arc<Self> {
        let (mut config, config_notice) = load_config_or_preserve(&paths.config_file);
        if let Some(port) = overrides.dns_port {
            config.dns_port = port;
        }
        if let Some(port) = overrides.diag_port {
            config.diag_http_port = port;
        }
        if let Some(auto_start) = overrides.auto_start {
            config.auto_start = auto_start;
        }
        config.sanitize();

        let compiled = compile_rules(&config);
        let interfaces = netif::list_interfaces();
        let fingerprint = netif::interface_fingerprint(&interfaces);
        let selected_lan_ip = netif::select_lan_ip(config.preferred_lan_ip, &interfaces);
        let mut dhcp = netif::refresh_dhcp_snapshot(&paths.config_dir);
        // Dirty-state self-check: a persisted takeover record means the previous
        // process died without restoring system DNS.
        // 脏状态自检：存在持久化接管记录说明上次进程未恢复系统 DNS 即异常退出。
        let mut global_takeover_active = false;
        let mut dns_recovery_notice = None;
        if let Some(record) = dhcp.takeover.clone() {
            match backend.restore(&record) {
                Ok(()) => {
                    dhcp.takeover = None;
                    let _ = netif::save_backup(&paths.config_dir, &dhcp);
                    dns_recovery_notice = Some(
                        "检测到上次异常退出遗留的全局 DNS 接管，已自动恢复系统 DNS。".to_string(),
                    );
                }
                Err(err) => {
                    global_takeover_active = true;
                    dns_recovery_notice = Some(format!(
                        "检测到遗留的全局 DNS 接管且自动恢复失败，请点击“一键重置网络 DNS”: {err}"
                    ));
                }
            }
        }
        if let Some(config_notice) = config_notice {
            dns_recovery_notice = Some(match dns_recovery_notice {
                Some(dns_notice) => format!("{config_notice}；{dns_notice}"),
                None => config_notice,
            });
        }
        let dhcp_dns = netif::usable_nameservers(&dhcp);

        let mut local_ips = netif::local_ip_set(&interfaces);
        local_ips.insert(IpAddr::V4(Ipv4Addr::LOCALHOST));
        local_ips.insert(IpAddr::V6(Ipv6Addr::LOCALHOST));
        if let Some(lan) = selected_lan_ip {
            local_ips.insert(lan);
        }
        let upstream = Arc::new(UpstreamResolver::new(ResolverSettings::from_config(
            &config,
            &dhcp_dns,
            local_ips.iter().copied(),
        )));
        let limiter = Arc::new(RateLimiter::new(config.rate_limit_qps));
        let metrics = Arc::new(MetricsTracker::new());
        let logs = LogPipeline::spawn();
        let runtime_config = Arc::new(ArcSwap::from_pointee(RuntimeConfig::from(&config)));
        let diag_ips_vec: Vec<IpAddr> = selected_lan_ip.into_iter().collect();
        let diag_ips = Arc::new(ArcSwap::from_pointee(diag_ips_vec));
        let hostname = detect_hostname();
        let diag_ctx = Arc::new(
            DiagContext::new(diag_info(
                &config,
                selected_lan_ip,
                config.diag_http_port,
                &hostname,
            ))
            .with_access(runtime_config.clone())
            .with_metrics(metrics.clone()),
        );
        let resolver_domains = load_resolver_domains(&paths.config_dir);

        Arc::new(Self {
            paths,
            config: RwLock::new(config),
            engine: new_shared_engine(compiled.snapshot),
            diagnostics: RwLock::new(compiled.diagnostics),
            upstream,
            limiter,
            metrics,
            logs,
            runtime_config,
            diag_ips,
            diag_ctx,
            interfaces: RwLock::new(interfaces),
            selected_lan_ip: RwLock::new(selected_lan_ip),
            dhcp: RwLock::new(dhcp),
            resolver_domains: RwLock::new(resolver_domains),
            hostname,
            gui_connected: AtomicBool::new(false),
            gui_last_heartbeat_ms: AtomicU64::new(0),
            heartbeat_timeout_ms: AtomicU64::new(default_heartbeat_timeout_ms()),
            dns_backend: RwLock::new(backend),
            global_takeover_active: AtomicBool::new(global_takeover_active),
            dns_recovery_notice: RwLock::new(dns_recovery_notice),
            subscription_inflight: Mutex::new(HashSet::new()),
            service: Mutex::new(ServiceSlot {
                dns: None,
                diag: None,
                status: ServiceStatus::Stopped,
            }),
            interface_fingerprint: Mutex::new(fingerprint),
            lifecycle: tokio::sync::Mutex::new(()),
            rebind_retries: AtomicU32::new(0),
            gui_managed: AtomicBool::new(false),
            shutdown: Notify::new(),
        })
    }

    /// Replace the DNS backend (used by tests to avoid touching real system DNS).
    /// 替换 DNS 后端（测试用于避免修改真实系统 DNS）。
    pub fn set_dns_backend(&self, backend: Box<dyn DnsBackend>) {
        if let Ok(mut slot) = self.dns_backend.write() {
            *slot = backend;
        }
    }

    /// Mark this core as started by the GUI, which may then ask it to exit.
    /// 标记核心由 GUI 拉起，允许 GUI 请求其退出。
    pub fn set_gui_managed(&self, managed: bool) {
        self.gui_managed.store(managed, Ordering::Relaxed);
    }

    pub fn request_shutdown(&self) -> Result<(), String> {
        if !self.gui_managed.load(Ordering::Relaxed) {
            return Err("该核心不由界面管理，不会随界面退出".to_string());
        }
        self.shutdown.notify_one();
        Ok(())
    }

    /// Resolves once the GUI asked a GUI-managed core to exit. / GUI 请求退出时完成。
    pub async fn shutdown_requested(&self) {
        self.shutdown.notified().await;
    }

    /// Override the GUI heartbeat timeout for tests. / 覆盖 GUI 心跳超时（测试用）。
    pub fn set_heartbeat_timeout_ms(&self, timeout_ms: u64) {
        self.heartbeat_timeout_ms
            .store(timeout_ms.max(1), Ordering::Relaxed);
    }

    /// Build a DNS runtime view sharing this state's components. / 构造共享组件视图的 DNS 运行时。
    pub fn dns_runtime(&self) -> DnsRuntime {
        DnsRuntime {
            engine: self.engine.clone(),
            upstream: self.upstream.clone(),
            limiter: self.limiter.clone(),
            metrics: self.metrics.clone(),
            logs: self.logs.clone(),
            runtime_config: self.runtime_config.clone(),
            diag_ips: self.diag_ips.clone(),
        }
    }

    /// Full state snapshot for IPC. / 供 IPC 使用的完整状态快照。
    pub fn snapshot(&self) -> StateSnapshot {
        let config = self.config.read().map(|c| c.clone()).unwrap_or_default();
        let service = self
            .service
            .lock()
            .map(|slot| slot.status.clone())
            .unwrap_or(ServiceStatus::Stopped);
        let diag_port = match &service {
            ServiceStatus::Running { diag_port, .. } => *diag_port,
            _ => config.diag_http_port,
        };
        let dropped = self.logs.dropped();
        StateSnapshot {
            core_version: env!("CARGO_PKG_VERSION").to_string(),
            ipc_version: hostdns_common::IPC_VERSION.to_string(),
            metrics: self.metrics.snapshot(now_ms(), dropped),
            devices: self.metrics.devices(),
            probes: self.metrics.probes(),
            team_environments: config.team_environments(),
            interfaces: self
                .interfaces
                .read()
                .map(|i| i.clone())
                .unwrap_or_default(),
            selected_lan_ip: *self.selected_lan_ip.read().unwrap_or_else(|e| e.into_inner()),
            diag_port,
            dropped_logs: dropped,
            diagnostics: self
                .diagnostics
                .read()
                .map(|d| d.clone())
                .unwrap_or_default(),
            resolver_domains: self
                .resolver_domains
                .read()
                .map(|d| d.clone())
                .unwrap_or_default(),
            dhcp_dns: netif::usable_nameservers(
                &self.dhcp.read().map(|d| d.clone()).unwrap_or_default(),
            ),
            hostname: self.hostname.clone(),
            config,
            service,
            global_takeover_active: self.global_takeover_active.load(Ordering::Relaxed),
            dns_recovery_notice: self
                .dns_recovery_notice
                .read()
                .map(|n| n.clone())
                .unwrap_or(None),
        }
    }

    pub fn broadcast_state(&self) {
        let _ = self.logs.events_sender().send(CoreEvent::State {
            state: Box::new(self.snapshot()),
        });
    }

    pub fn publish_metrics(&self) {
        let dropped = self.logs.dropped();
        let metrics = self.metrics.snapshot(now_ms(), dropped);
        let devices = self.metrics.devices();
        let _ = self.logs.events_sender().send(CoreEvent::Metrics {
            metrics,
            devices,
            dropped_logs: dropped,
            probes: self.metrics.probes(),
        });
    }

    fn collect_local_ips(&self) -> HashSet<IpAddr> {
        let interfaces = self
            .interfaces
            .read()
            .map(|i| i.clone())
            .unwrap_or_default();
        let mut set = netif::local_ip_set(&interfaces);
        set.insert(IpAddr::V4(Ipv4Addr::LOCALHOST));
        set.insert(IpAddr::V6(Ipv6Addr::LOCALHOST));
        if let Ok(selected) = self.selected_lan_ip.read() {
            if let Some(ip) = *selected {
                set.insert(ip);
            }
        }
        set
    }

    fn refresh_upstream_settings(&self, config: &AppConfig) {
        let dhcp_dns = netif::usable_nameservers(
            &self.dhcp.read().map(|d| d.clone()).unwrap_or_default(),
        );
        let settings = ResolverSettings::from_config(config, &dhcp_dns, self.collect_local_ips());
        self.upstream.update(settings);
    }

    fn update_diag_state(&self, diag_port: Option<u16>) {
        let config = self
            .config
            .read()
            .map(|c| c.clone())
            .unwrap_or_default();
        let selected = *self.selected_lan_ip.read().unwrap_or_else(|e| e.into_inner());
        let running_port = self.service.lock().ok().and_then(|slot| match slot.status {
            ServiceStatus::Running { diag_port, .. } => Some(diag_port),
            _ => None,
        });
        let port = diag_port
            .or(running_port)
            .unwrap_or(config.diag_http_port);
        self.diag_ctx
            .update(diag_info(&config, selected, port, &self.hostname));
        let diag_ips: Vec<IpAddr> = selected.into_iter().collect();
        self.diag_ips.store(Arc::new(diag_ips));
    }

    fn recompile_rules(&self, config: &AppConfig) {
        let compiled = compile_rules(config);
        self.engine.store(compiled.snapshot);
        if let Ok(mut diag) = self.diagnostics.write() {
            *diag = compiled.diagnostics;
        }
        self.runtime_config
            .store(Arc::new(RuntimeConfig::from(config)));
        self.update_diag_state(None);
    }

    /// Save a new configuration, hot-swap the rule snapshot and rebind when needed.
    /// 保存新配置，热替换规则快照并在需要时重新绑定监听。
    ///
    /// Time: O(T + R) for rule compile plus optional rebind. / 规则编译 O(T + R) 及可选重绑定。
    pub async fn apply_config(self: &Arc<Self>, mut new_config: AppConfig) -> Result<StateSnapshot, String> {
        let _lifecycle = self.lifecycle.lock().await;
        let old = self
            .config
            .read()
            .map(|c| c.clone())
            .map_err(|_| "读取配置失败".to_string())?;
        merge_subscription_runtime(&old, &mut new_config);
        new_config.sanitize();
        let rebind = old.needs_rebind(&new_config);
        let diag_port_changed = old.diag_http_port != new_config.diag_http_port;
        let was_active = {
            let slot = self.service.lock().map_err(|_| "服务状态锁异常".to_string())?;
            matches!(
                slot.status,
                ServiceStatus::Running { .. } | ServiceStatus::Error { .. }
            )
        };

        // Leaving port 53 / loopback mode makes global takeover unsafe.
        // 离开 53 端口或回环模式会使全局接管不再安全。
        if self.global_takeover_active.load(Ordering::Relaxed)
            && (new_config.dns_port != TAKEOVER_DNS_PORT || !new_config.bind_loopback)
        {
            self.restore_takeover_now(Some("配置变更已恢复系统 DNS。".to_string()))?;
        }

        save_config_file(&self.paths.config_file, &new_config)
            .map_err(|e| format!("保存配置失败: {e}"))?;

        if old.preferred_lan_ip != new_config.preferred_lan_ip {
            let interfaces = self
                .interfaces
                .read()
                .map(|i| i.clone())
                .unwrap_or_default();
            let selected = netif::select_lan_ip(new_config.preferred_lan_ip, &interfaces);
            if let Ok(mut slot) = self.selected_lan_ip.write() {
                *slot = selected;
            }
        }
        if let Ok(mut cfg) = self.config.write() {
            *cfg = new_config.clone();
        }
        self.recompile_rules(&new_config);
        self.limiter.set_rate(new_config.rate_limit_qps);
        self.refresh_upstream_settings(&new_config);

        if was_active && (rebind || diag_port_changed) {
            self.rebind().await;
        } else {
            self.broadcast_state();
        }
        Ok(self.snapshot())
    }

    /// Start DNS + diagnostic HTTP listeners. / 启动 DNS 与诊断 HTTP 监听。
    pub async fn start_service(self: &Arc<Self>) -> Result<(), StartError> {
        let _lifecycle = self.lifecycle.lock().await;
        self.start_service_locked().await
    }

    /// Restart listeners, scheduling retries when the new bind fails.
    /// 重启监听；若绑定失败则安排后续自动重试。
    async fn rebind(self: &Arc<Self>) {
        self.restore_takeover_on_stop();
        let (dns, diag) = self.take_listeners();
        if let Some(dns) = dns {
            dns.stop_and_wait().await;
        }
        if let Some(diag) = diag {
            diag.stop_and_wait().await;
        }
        let retries = match self.start_service_locked().await {
            Ok(()) => 0,
            Err(err) => {
                tracing::warn!("重新绑定监听失败，将自动重试: {}", err.message);
                REBIND_RETRIES
            }
        };
        self.rebind_retries.store(retries, Ordering::Relaxed);
    }

    async fn retry_failed_rebind(self: &Arc<Self>) {
        let remaining = self.rebind_retries.load(Ordering::Relaxed);
        if remaining == 0 {
            return;
        }
        let next = match self.start_service_locked().await {
            Ok(()) => 0,
            Err(_) => remaining - 1,
        };
        self.rebind_retries.store(next, Ordering::Relaxed);
    }

    /// Caller must hold `lifecycle`. / 调用方必须持有 `lifecycle` 锁。
    async fn start_service_locked(self: &Arc<Self>) -> Result<(), StartError> {
        {
            let slot = self.service.lock().expect("service lock");
            if matches!(slot.status, ServiceStatus::Running { .. }) {
                return Ok(());
            }
        }
        // Refresh interfaces and selected IP before binding.
        let interfaces = netif::list_interfaces();
        let config = self.config.read().map(|c| c.clone()).unwrap_or_default();
        let selected = netif::select_lan_ip(config.preferred_lan_ip, &interfaces);
        if let Ok(mut fp) = self.interface_fingerprint.lock() {
            *fp = netif::interface_fingerprint(&interfaces);
        }
        if let Ok(mut list) = self.interfaces.write() {
            *list = interfaces;
        }
        if let Ok(mut slot) = self.selected_lan_ip.write() {
            *slot = selected;
        }
        self.refresh_upstream_settings(&config);
        self.update_diag_state(None);

        let bind_ips = resolve_bind_ips(&config, selected);
        let runtime = Arc::new(self.dns_runtime());
        let running = match start_dns_listeners(runtime, &bind_ips, config.dns_port).await {
            Ok(running) => running,
            Err(err) => {
                let status = ServiceStatus::Error {
                    message: err.message.clone(),
                    conflicts: err.conflicts.clone(),
                    permission_denied: err.permission_denied,
                };
                if let Ok(mut slot) = self.service.lock() {
                    slot.status = status;
                }
                self.sync_resolver_files();
                self.broadcast_state();
                return Err(err);
            }
        };

        let mut diag_bind_ips = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        diag_bind_ips.extend(selected.filter(|ip| !ip.is_loopback()));
        let diag = match start_diag_server(
            self.diag_ctx.clone(),
            &diag_bind_ips,
            config.diag_http_port,
        )
        .await
        {
            Ok(server) => Some(server),
            Err(err) => {
                tracing::warn!("{err}");
                None
            }
        };
        let diag_port = diag
            .as_ref()
            .map(|s| s.port)
            .unwrap_or(config.diag_http_port);
        self.update_diag_state(Some(diag_port));

        let status = ServiceStatus::Running {
            port: config.dns_port,
            bind_ips,
            diag_port,
        };
        if let Ok(mut slot) = self.service.lock() {
            slot.dns = Some(running);
            slot.diag = diag;
            slot.status = status;
        }
        self.sync_resolver_files();
        self.broadcast_state();
        Ok(())
    }

    pub fn stop_service(&self) {
        self.stop_service_internal();
        self.broadcast_state();
    }

    /// Stop the service without racing a concurrent start. / 停止服务，避免与并发启动竞争。
    pub async fn stop_service_serialized(&self) {
        let _lifecycle = self.lifecycle.lock().await;
        self.stop_service();
    }

    fn stop_service_internal(&self) {
        self.rebind_retries.store(0, Ordering::Relaxed);
        self.restore_takeover_on_stop();
        let (dns, diag) = self.take_listeners();
        if let Some(dns) = dns {
            dns.stop();
        }
        if let Some(diag) = diag {
            diag.stop();
        }
        self.sync_resolver_files();
    }

    fn restore_takeover_on_stop(&self) {
        if self.global_takeover_active.load(Ordering::Relaxed) {
            if let Err(err) =
                self.restore_takeover_now(Some("服务已停止，已恢复系统 DNS。".to_string()))
            {
                tracing::error!("停止服务时恢复系统 DNS 失败: {err}");
            }
        }
    }

    fn take_listeners(&self) -> (Option<RunningDnsService>, Option<DiagServer>) {
        let Ok(mut slot) = self.service.lock() else {
            return (None, None);
        };
        slot.status = ServiceStatus::Stopped;
        (slot.dns.take(), slot.diag.take())
    }

    /// Whether 127.0.0.1 currently answers DNS, which resolver files rely on.
    /// 127.0.0.1 当前是否提供 DNS（分域接管文件依赖于此）。
    fn loopback_dns_running(&self) -> bool {
        self.service.lock().is_ok_and(|slot| match &slot.status {
            ServiceStatus::Running { bind_ips, .. } => bind_ips.iter().any(|ip| ip.is_loopback()),
            _ => false,
        })
    }

    /// Keep `/etc/resolver` files only while the service can answer them, on the
    /// current port; otherwise those domains would stop resolving.
    /// 仅在服务可用时保留 `/etc/resolver` 文件并同步端口，否则相关域名会无法解析。
    fn sync_resolver_files(&self) {
        let domains = self
            .resolver_domains
            .read()
            .map(|d| d.clone())
            .unwrap_or_default();
        if domains.is_empty() {
            return;
        }
        let result = if self.loopback_dns_running() {
            let port = self.config.read().map(|c| c.dns_port).unwrap_or(53);
            resolver_macos::apply_resolver(&domains, port).map(|_| ())
        } else {
            resolver_macos::remove_resolver()
        };
        if let Err(err) = result {
            tracing::warn!("同步 /etc/resolver 失败: {err}");
            if let Ok(mut notice) = self.dns_recovery_notice.write() {
                notice.get_or_insert(format!("分域接管文件同步失败: {err}"));
            }
        }
    }

    fn store_resolver_domains(&self, domains: Vec<String>) -> Result<(), String> {
        let json = serde_json::to_string(&domains).map_err(|e| e.to_string())?;
        std::fs::write(resolver_domains_path(&self.paths.config_dir), json)
            .map_err(|e| format!("保存分域接管列表失败: {e}"))?;
        if let Ok(mut slot) = self.resolver_domains.write() {
            *slot = domains;
        }
        Ok(())
    }

    pub fn clear_logs(&self) {
        self.logs.clear();
    }

    pub fn set_log_stream(&self, enabled: bool) {
        self.logs.set_stream_enabled(enabled);
    }

    pub fn mark_heartbeat(&self) {
        self.gui_last_heartbeat_ms.store(now_ms(), Ordering::Relaxed);
        self.gui_connected.store(true, Ordering::Relaxed);
    }

    /// Enable controlled global DNS takeover (points the host NIC at 127.0.0.1).
    /// 启用受控全局 DNS 接管（将本机网卡 DNS 指向 127.0.0.1）。
    ///
    /// Time: O(1) platform commands. Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
    pub fn enable_global_takeover(&self) -> Result<(), String> {
        if self.global_takeover_active.load(Ordering::Relaxed) {
            return Ok(());
        }
        let config = self
            .config
            .read()
            .map(|c| c.clone())
            .map_err(|_| "读取配置失败".to_string())?;
        if config.dns_port != TAKEOVER_DNS_PORT {
            return Err("全局接管要求 DNS 端口为 53，请先在设置中修改端口".to_string());
        }
        if !config.bind_loopback {
            return Err("全局接管要求开启回环监听 (127.0.0.1)".to_string());
        }
        let running = self
            .service
            .lock()
            .map(|slot| matches!(slot.status, ServiceStatus::Running { .. }))
            .unwrap_or(false);
        if !running {
            return Err("请先启动 DNS 服务再启用全局接管".to_string());
        }
        self.activate_global_takeover()
    }

    fn activate_global_takeover(&self) -> Result<(), String> {
        let selected_ip = *self.selected_lan_ip.read().unwrap_or_else(|e| e.into_inner());
        let backend = self
            .dns_backend
            .read()
            .map_err(|_| "DNS 后端锁异常".to_string())?;
        let interfaces = backend.list_target_interfaces();
        let target = global_dns::select_target_interface(&interfaces, selected_ip)
            .ok_or_else(|| "未找到可接管的活跃网卡".to_string())?;
        let original_servers = backend
            .read_dns(&target.name)
            .map_err(|e| format!("读取当前系统 DNS 失败: {e}"))?;
        let original_raw = backend.read_raw(&target.name);
        let record = TakeoverRecord {
            interface: target.name.clone(),
            original_dhcp: original_servers.is_empty(),
            original_servers,
            original_raw,
            applied_at_ms: now_ms(),
        };
        let mut backup = self
            .dhcp
            .write()
            .map_err(|_| "备份状态锁异常".to_string())?;
        let previous_takeover = backup.takeover.replace(record);
        if let Err(err) = netif::save_backup(&self.paths.config_dir, &backup) {
            backup.takeover = previous_takeover;
            return Err(format!("保存 DNS 备份失败: {err}"));
        }
        if let Err(err) = backend.set_dns(&target.name, &[global_dns::LOOPBACK_DNS]) {
            backup.takeover = previous_takeover;
            let _ = netif::save_backup(&self.paths.config_dir, &backup);
            return Err(format!("设置系统 DNS 失败: {err}"));
        }
        drop(backup);
        drop(backend);
        self.global_takeover_active.store(true, Ordering::Relaxed);
        self.gui_last_heartbeat_ms.store(now_ms(), Ordering::Relaxed);
        if let Ok(mut notice) = self.dns_recovery_notice.write() {
            *notice = None;
        }
        self.broadcast_state();
        Ok(())
    }

    fn restore_takeover_now(&self, notice: Option<String>) -> Result<(), String> {
        let record = self
            .dhcp
            .read()
            .map(|backup| backup.takeover.clone())
            .map_err(|_| "备份状态锁异常".to_string())?;
        if let Some(record) = record {
            let restore_result = {
                let backend = self
                    .dns_backend
                    .read()
                    .map_err(|_| "DNS 后端锁异常".to_string())?;
                backend.restore(&record)
            };
            if let Err(err) = restore_result {
                if let Ok(mut slot) = self.dns_recovery_notice.write() {
                    *slot = Some(format!(
                        "自动恢复系统 DNS 失败: {err}，请点击“一键重置网络 DNS”重试"
                    ));
                }
                return Err(format!("恢复系统 DNS 失败: {err}"));
            }
            if let Ok(mut backup) = self.dhcp.write() {
                backup.takeover = None;
                let _ = netif::save_backup(&self.paths.config_dir, &backup);
            }
        }
        self.global_takeover_active.store(false, Ordering::Relaxed);
        if let Ok(mut slot) = self.dns_recovery_notice.write() {
            *slot = notice;
        }
        Ok(())
    }

    /// Disable global takeover and restore the original DNS. / 关闭全局接管并恢复原始 DNS。
    pub fn disable_global_takeover(&self) -> Result<(), String> {
        let result = self.restore_takeover_now(None);
        self.broadcast_state();
        result
    }

    /// Emergency one-click reset of all system DNS changes. / 一键重置全部系统 DNS 变更。
    pub fn reset_system_dns(&self) -> Result<(), String> {
        let mut errors = Vec::new();
        if self.global_takeover_active.load(Ordering::Relaxed)
            || self
                .dhcp
                .read()
                .map(|backup| backup.takeover.is_some())
                .unwrap_or(false)
        {
            if let Err(err) = self.restore_takeover_now(None) {
                errors.push(err);
            }
        }
        let has_resolvers = self
            .resolver_domains
            .read()
            .map(|domains| !domains.is_empty())
            .unwrap_or(false)
            || !resolver_macos::managed_domains().is_empty();
        if has_resolvers {
            if let Err(err) = self.remove_resolver() {
                errors.push(err);
            }
        }
        self.broadcast_state();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    pub fn acknowledge_recovery(&self) {
        if let Ok(mut notice) = self.dns_recovery_notice.write() {
            *notice = None;
        }
        self.broadcast_state();
    }

    /// Heartbeat watchdog: roll back global takeover when the GUI stops beating.
    /// 心跳看门狗：GUI 心跳超时时自动回滚全局接管。
    ///
    /// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
    pub fn check_takeover_heartbeat(&self) {
        if !self.global_takeover_active.load(Ordering::Relaxed) {
            return;
        }
        let last = self.gui_last_heartbeat_ms.load(Ordering::Relaxed);
        let timeout = self.heartbeat_timeout_ms.load(Ordering::Relaxed);
        let now = now_ms();
        let stale = last == 0 || now.saturating_sub(last) > timeout;
        if !stale {
            return;
        }
        tracing::warn!("GUI 心跳超时，自动回滚系统 DNS");
        if let Err(err) =
            self.restore_takeover_now(Some("GUI 心跳超时，已自动回滚系统 DNS。".to_string()))
        {
            tracing::error!("自动回滚系统 DNS 失败: {err}");
        }
        self.broadcast_state();
    }

    /// Fetch one subscription now, updating cached content, diff and diagnostics.
    /// 立即拉取单个订阅，更新缓存内容、Diff 与诊断信息。
    ///
    /// Time: O(B + L) for body B and lines L, plus one HTTP round trip.
    /// Space: O(B + L). / 时间复杂度 O(B + L)，空间复杂度 O(B + L)。
    pub async fn fetch_subscription_now(
        self: &Arc<Self>,
        id: &str,
    ) -> Result<StateSnapshot, String> {
        {
            let mut inflight = self
                .subscription_inflight
                .lock()
                .map_err(|_| "订阅状态锁异常".to_string())?;
            if !inflight.insert(id.to_string()) {
                return Err("订阅正在拉取中".to_string());
            }
        }
        struct InflightGuard<'a> {
            set: &'a Mutex<HashSet<String>>,
            id: String,
        }
        impl Drop for InflightGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut set) = self.set.lock() {
                    set.remove(&self.id);
                }
            }
        }
        let _guard = InflightGuard {
            set: &self.subscription_inflight,
            id: id.to_string(),
        };

        let (url, token, etag, timeout_ms) = {
            let cfg = self.config.read().map_err(|_| "读取配置失败".to_string())?;
            let sub = cfg
                .subscriptions
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| format!("订阅不存在: {id}"))?;
            (
                sub.url.clone(),
                sub.token.clone(),
                sub.etag.clone(),
                cfg.subscription_timeout_ms,
            )
        };
        let checked_at = now_ms();
        let result = subscription::fetch_subscription(
            &url,
            token.as_deref(),
            etag.as_deref(),
            timeout_ms,
        )
        .await;
        let mut fetch_error: Option<String> = None;
        // Taken only for the commit so a slow download never blocks other changes.
        // 仅在提交结果时加锁，慢速下载不会阻塞其他操作。
        let _lifecycle = self.lifecycle.lock().await;
        {
            let mut cfg = self
                .config
                .write()
                .map_err(|_| "配置锁异常".to_string())?;
            let Some(sub) = cfg.subscriptions.iter_mut().find(|s| s.id == id) else {
                return Err(format!("订阅不存在: {id}"));
            };
            if sub.url != url {
                return Err("订阅地址已变更，本次拉取结果已忽略".to_string());
            }
            sub.last_checked_ms = Some(checked_at);
            match result {
                Ok(outcome) => {
                    sub.last_error = None;
                    if let Some(new_content) = outcome.content {
                        let first_fetch = sub.last_success_ms.is_none()
                            || (sub.content.is_empty() && sub.pending_content.is_some());
                        sub.last_success_ms = Some(checked_at);
                        if let Some(etag) = outcome.etag {
                            sub.etag = Some(etag);
                        }
                        if new_content == sub.content {
                            // Upstream went back to the approved content. A diff without
                            // pending content comes from an older version and still needs review.
                            // 远端恢复为已确认内容。没有待确认正文的 Diff 来自旧版本，仍需用户审阅。
                            if sub.pending_content.take().is_some() {
                                sub.pending_diff = None;
                            }
                        } else if sub.pending_content.as_ref() != Some(&new_content) {
                            let diff = subscription::compute_diff(
                                &sub.content,
                                &new_content,
                                first_fetch,
                                checked_at,
                            );
                            if diff.added.is_empty() && diff.removed.is_empty() {
                                // Whitespace or ordering only: no new line to review, but keep
                                // the approved text so nothing changes unseen.
                                // 仅空白或顺序变化：没有新增行需审计，继续使用已确认内容。
                                sub.pending_diff = None;
                                sub.pending_content = None;
                            } else {
                                sub.last_changed_ms = Some(checked_at);
                                sub.pending_diff = Some(diff);
                                sub.pending_content = Some(new_content);
                            }
                        }
                    }
                }
                Err(err) => {
                    sub.last_error = Some(err.clone());
                    fetch_error = Some(err);
                }
            }
            let updated = cfg.clone();
            drop(cfg);
            save_config_file(&self.paths.config_file, &updated)
                .map_err(|e| format!("保存订阅结果失败: {e}"))?;
            self.recompile_rules(&updated);
        }
        self.broadcast_state();
        if let Some(err) = fetch_error {
            Err(err)
        } else {
            Ok(self.snapshot())
        }
    }

    /// Approve a reviewed subscription diff and activate its content.
    /// 确认已审阅的订阅 Diff，并使其内容生效。
    pub async fn acknowledge_subscription_diff(
        &self,
        id: &str,
        fetched_at_ms: Option<u64>,
    ) -> Result<StateSnapshot, String> {
        let _lifecycle = self.lifecycle.lock().await;
        let updated = self.commit_subscription_diff(id, fetched_at_ms)?;
        // The new content may bring other internal domains and forwarders.
        // 新内容可能带来不同的内网域名与转发规则。
        self.refresh_upstream_settings(&updated);
        save_config_file(&self.paths.config_file, &updated)
            .map_err(|e| format!("保存配置失败: {e}"))?;
        self.recompile_rules(&updated);
        self.broadcast_state();
        Ok(self.snapshot())
    }

    fn commit_subscription_diff(
        &self,
        id: &str,
        fetched_at_ms: Option<u64>,
    ) -> Result<AppConfig, String> {
        let mut cfg = self
            .config
            .write()
            .map_err(|_| "配置锁异常".to_string())?;
        let Some(sub) = cfg.subscriptions.iter_mut().find(|s| s.id == id) else {
            return Err(format!("订阅不存在: {id}"));
        };
        let current = sub.pending_diff.as_ref().map(|diff| diff.fetched_at_ms);
        if fetched_at_ms.is_some() && fetched_at_ms != current {
            return Err("订阅内容已再次更新，请重新审计后确认".to_string());
        }
        sub.pending_diff = None;
        // Absent for diffs recorded by older versions, whose content is already active.
        // 旧版本记录的 Diff 没有该字段，其内容早已生效。
        if let Some(content) = sub.pending_content.take() {
            sub.content = content;
        }
        // The active environment may be gone from the new content.
        // 当前环境可能已不在新内容中。
        cfg.sanitize();
        Ok(cfg.clone())
    }

    /// Fetch all enabled subscriptions whose refresh interval elapsed. / 拉取所有到期的启用订阅。
    pub async fn run_due_subscriptions(self: &Arc<Self>) {
        let now = now_ms();
        let due_ids: Vec<String> = self
            .config
            .read()
            .map(|cfg| {
                cfg.subscriptions
                    .iter()
                    .filter(|sub| subscription::is_due(sub, now))
                    .map(|sub| sub.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if due_ids.is_empty() {
            return;
        }
        let futures: Vec<_> = due_ids
            .into_iter()
            .map(|id| {
                let state = Arc::clone(self);
                async move {
                    if let Err(err) = state.fetch_subscription_now(&id).await {
                        tracing::debug!("订阅 {id} 自动拉取失败: {err}");
                    }
                }
            })
            .collect();
        futures_util::future::join_all(futures).await;
    }

    /// Read the system hosts file. / 读取系统 hosts 文件。
    pub fn read_system_hosts(&self) -> Result<String, String> {
        let path = if cfg!(target_os = "windows") {
            PathBuf::from(r"C:\Windows\System32\drivers\etc\hosts")
        } else {
            PathBuf::from("/etc/hosts")
        };
        std::fs::read_to_string(&path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))
    }

    /// Apply macOS `/etc/resolver` takeover for the configured DNS port.
    /// 按当前 DNS 端口应用 macOS `/etc/resolver` 分域接管。
    pub fn apply_resolver(&self, domains: &[String]) -> Result<Vec<String>, String> {
        if resolver_macos::SUPPORTED && !self.loopback_dns_running() {
            return Err("请先启动 DNS 服务并开启回环监听，再应用分域接管".to_string());
        }
        let port = self.config.read().map(|c| c.dns_port).unwrap_or(53);
        let applied = resolver_macos::apply_resolver(domains, port)?;
        self.store_resolver_domains(applied.clone())?;
        self.broadcast_state();
        Ok(applied)
    }

    pub fn remove_resolver(&self) -> Result<(), String> {
        resolver_macos::remove_resolver()?;
        self.store_resolver_domains(Vec::new())?;
        self.broadcast_state();
        Ok(())
    }

    /// Poll network interfaces and rebind when the active LAN IP changes.
    /// 轮询网卡并在活跃局域网 IP 变化时重新绑定。
    pub async fn refresh_network(self: &Arc<Self>) {
        let _lifecycle = self.lifecycle.lock().await;
        let interfaces = netif::list_interfaces();
        let fingerprint = netif::interface_fingerprint(&interfaces);
        let changed = match self.interface_fingerprint.lock() {
            Ok(mut stored) => {
                let changed = *stored != fingerprint;
                *stored = fingerprint;
                changed
            }
            Err(_) => return,
        };
        if !changed {
            self.retry_failed_rebind().await;
            return;
        }
        let config = self.config.read().map(|c| c.clone()).unwrap_or_default();
        let old_selected = *self.selected_lan_ip.read().unwrap_or_else(|e| e.into_inner());
        let new_selected = netif::select_lan_ip(config.preferred_lan_ip, &interfaces);
        if let Ok(mut list) = self.interfaces.write() {
            *list = interfaces;
        }
        if let Ok(mut slot) = self.selected_lan_ip.write() {
            *slot = new_selected;
        }
        let fresh_dhcp = netif::refresh_dhcp_snapshot(&self.paths.config_dir);
        if let Ok(mut dhcp) = self.dhcp.write() {
            *dhcp = fresh_dhcp;
        }
        self.refresh_upstream_settings(&config);
        self.update_diag_state(None);

        let is_running = self
            .service
            .lock()
            .map(|slot| matches!(slot.status, ServiceStatus::Running { .. }))
            .unwrap_or(false);
        let retry_pending = self.rebind_retries.load(Ordering::Relaxed) > 0;
        if (is_running && old_selected != new_selected) || retry_pending {
            self.rebind().await;
        } else {
            self.broadcast_state();
        }
    }

    /// Spawn background tasks and auto-start the service if configured.
    /// 启动后台任务，并按配置自动启动服务。
    pub async fn run_background(self: &Arc<Self>) {
        let metrics_state = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(METRICS_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                metrics_state.publish_metrics();
            }
        });
        let net_state = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(NETWORK_POLL_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                net_state.refresh_network().await;
            }
        });
        let watchdog_state = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(WATCHDOG_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                watchdog_state.check_takeover_heartbeat();
            }
        });
        let sub_state = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(WATCHDOG_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                sub_state.run_due_subscriptions().await;
            }
        });
        let auto_start = self.config.read().map(|c| c.auto_start).unwrap_or(true);
        if auto_start {
            if let Err(err) = self.start_service().await {
                tracing::warn!("DNS 服务自动启动失败: {}", err.message);
            }
        } else {
            // Clean up resolver files left behind by a crash. / 清理异常退出遗留的接管文件。
            self.sync_resolver_files();
            self.broadcast_state();
        }
    }
}

/// Spawn handle helper for tests that want to stop background tasks. / 后台任务句柄辅助。
pub type BackgroundHandle = JoinHandle<()>;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn load_defaults_and_apply_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf(), None);
        let state = AppState::load_with_overrides(
            paths,
            LoadOverrides {
                dns_port: Some(15353),
                diag_port: Some(15380),
                auto_start: Some(false),
            },
        );
        let snap = state.snapshot();
        assert_eq!(snap.config.dns_port, 15353);
        assert_eq!(snap.config.diag_http_port, 15380);
        assert!(!snap.config.auto_start);
        assert_eq!(snap.service, ServiceStatus::Stopped);
        assert_eq!(snap.core_version, env!("CARGO_PKG_VERSION"));
        // Backup file was persisted during load.
        assert!(dir.path().join("dns_backup.json").exists());
    }

    #[tokio::test]
    async fn corrupt_config_is_preserved_before_defaults_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf(), None);
        let broken = "{\"groups\": [ my precious rules";
        std::fs::write(&paths.config_file, broken).unwrap();
        let state = AppState::load_with_overrides(
            paths.clone(),
            LoadOverrides {
                auto_start: Some(false),
                ..LoadOverrides::default()
            },
        );
        let snap = state.snapshot();
        assert!(snap.dns_recovery_notice.unwrap().contains("corrupt-"));
        state.apply_config(snap.config).await.unwrap();

        assert!(load_config(&paths.config_file).is_some());
        let preserved: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt-"))
            .collect();
        assert_eq!(preserved.len(), 1);
        assert_eq!(std::fs::read_to_string(preserved[0].path()).unwrap(), broken);
    }

    #[test]
    fn missing_config_uses_defaults_without_notice() {
        let dir = tempfile::tempdir().unwrap();
        let (config, notice) = load_config_or_preserve(&dir.path().join("config.json"));
        assert_eq!(config, AppConfig::default());
        assert!(notice.is_none());
    }

    #[tokio::test]
    async fn apply_config_updates_snapshot_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf(), None);
        let state = AppState::load_with_overrides(
            paths.clone(),
            LoadOverrides {
                auto_start: Some(false),
                ..LoadOverrides::default()
            },
        );
        let mut cfg = state.snapshot().config;
        cfg.groups.push(hostdns_common::RuleGroup {
            id: "g1".into(),
            name: "通用".into(),
            kind: GroupKind::General,
            enabled: true,
            content: "10.0.0.1 api.dev.com\n".into(),
        });
        cfg.active_general_groups = vec!["g1".into()];
        cfg.ttl_seconds = 5;
        let snap = state.apply_config(cfg).await.unwrap();
        assert_eq!(snap.config.ttl_seconds, 5);
        assert!(state.engine.load().lookup("api.dev.com").is_some());
        let reloaded = load_config(&paths.config_file).unwrap();
        assert_eq!(reloaded.ttl_seconds, 5);
    }

    #[tokio::test]
    async fn global_takeover_rolls_back_on_stale_heartbeat_and_dirty_startup() {
        use crate::global_dns::tests::FakeBackend;

        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf(), None);
        let fake = FakeBackend::new(vec!["10.0.0.2".parse().unwrap()]);
        let state = AppState::load_with_backend(
            paths.clone(),
            LoadOverrides {
                auto_start: Some(false),
                ..LoadOverrides::default()
            },
            Box::new(fake.clone()),
        );
        let mut cfg = state.snapshot().config;
        cfg.dns_port = 53;
        cfg.bind_loopback = true;
        cfg.auto_start = false;
        state.apply_config(cfg).await.unwrap();

        // Public API requires a running service; simulate activation directly.
        // 公共 API 要求服务运行中；测试直接激活。
        assert!(state.enable_global_takeover().is_err());
        state.activate_global_takeover().unwrap();
        assert_eq!(fake.current(), vec![global_dns::LOOPBACK_DNS]);
        let snap = state.snapshot();
        assert!(snap.global_takeover_active);
        assert!(snap.dns_recovery_notice.is_none());
        let backup = netif::load_backup(dir.path()).unwrap();
        let record = backup.takeover.expect("takeover persisted");
        assert_eq!(record.interface, "fake0");
        assert_eq!(record.original_servers, vec!["10.0.0.2".parse::<IpAddr>().unwrap()]);

        // Fresh heartbeat keeps takeover alive. / 新鲜心跳保持接管。
        state.mark_heartbeat();
        state.set_heartbeat_timeout_ms(100);
        state.check_takeover_heartbeat();
        assert!(state.snapshot().global_takeover_active);

        // Stale heartbeat triggers automatic rollback. / 心跳超时自动回滚。
        state
            .gui_last_heartbeat_ms
            .store(now_ms().saturating_sub(1_000), Ordering::Relaxed);
        state.check_takeover_heartbeat();
        assert!(!state.snapshot().global_takeover_active);
        assert_eq!(fake.current(), vec!["10.0.0.2".parse::<IpAddr>().unwrap()]);
        assert!(netif::load_backup(dir.path()).unwrap().takeover.is_none());
        assert!(state
            .snapshot()
            .dns_recovery_notice
            .unwrap()
            .contains("自动回滚"));

        // Dirty state left on disk: startup auto-restores DNS. / 启动时自动修复脏状态。
        fake.set_dns("fake0", &[global_dns::LOOPBACK_DNS]).unwrap();
        let mut dirty = netif::load_backup(dir.path()).unwrap();
        dirty.takeover = Some(TakeoverRecord {
            interface: "fake0".into(),
            original_servers: vec!["10.0.0.2".parse().unwrap()],
            original_dhcp: false,
            original_raw: String::new(),
            applied_at_ms: 1,
        });
        netif::save_backup(dir.path(), &dirty).unwrap();
        let recovered = AppState::load_with_backend(
            paths.clone(),
            LoadOverrides {
                auto_start: Some(false),
                ..LoadOverrides::default()
            },
            Box::new(fake.clone()),
        );
        assert_eq!(fake.current(), vec!["10.0.0.2".parse::<IpAddr>().unwrap()]);
        assert!(!recovered.snapshot().global_takeover_active);
        assert!(netif::load_backup(dir.path()).unwrap().takeover.is_none());
        assert!(recovered
            .snapshot()
            .dns_recovery_notice
            .unwrap()
            .contains("自动恢复"));
        recovered.acknowledge_recovery();
        assert!(recovered.snapshot().dns_recovery_notice.is_none());

        // Failed auto-restore surfaces notice and emergency reset fixes it.
        // 自动恢复失败时给出提示，一键重置可修复。
        fake.set_dns("fake0", &[global_dns::LOOPBACK_DNS]).unwrap();
        let mut dirty = netif::load_backup(dir.path()).unwrap();
        dirty.takeover = Some(TakeoverRecord {
            interface: "fake0".into(),
            original_servers: vec!["10.0.0.2".parse().unwrap()],
            original_dhcp: false,
            original_raw: String::new(),
            applied_at_ms: 1,
        });
        netif::save_backup(dir.path(), &dirty).unwrap();
        fake.set_fail_restore(true);
        let broken = AppState::load_with_backend(
            paths,
            LoadOverrides {
                auto_start: Some(false),
                ..LoadOverrides::default()
            },
            Box::new(fake.clone()),
        );
        assert!(broken.snapshot().global_takeover_active);
        assert!(broken
            .snapshot()
            .dns_recovery_notice
            .unwrap()
            .contains("一键重置"));
        assert!(broken.reset_system_dns().is_err());
        fake.set_fail_restore(false);
        broken.reset_system_dns().unwrap();
        assert!(!broken.snapshot().global_takeover_active);
        assert_eq!(fake.current(), vec!["10.0.0.2".parse::<IpAddr>().unwrap()]);
        assert!(netif::load_backup(&broken.paths.config_dir)
            .unwrap()
            .takeover
            .is_none());
    }

    #[tokio::test]
    async fn only_gui_managed_core_accepts_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::load_with_overrides(
            AppPaths::new(dir.path().to_path_buf(), None),
            LoadOverrides {
                auto_start: Some(false),
                ..LoadOverrides::default()
            },
        );
        assert!(state.request_shutdown().is_err());
        state.set_gui_managed(true);
        state.request_shutdown().unwrap();
        tokio::time::timeout(Duration::from_secs(1), state.shutdown_requested())
            .await
            .unwrap();
    }

    async fn spawn_subscription_server(
        body: Arc<Mutex<String>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let body = body.lock().unwrap().clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (format!("http://{addr}/hosts"), handle)
    }

    #[tokio::test]
    async fn subscription_fetch_updates_rules_and_requires_diff_ack() {
        let _guard = crate::test_env_lock();
        std::env::set_var("HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS", "1");
        let body = Arc::new(Mutex::new(
            "10.20.0.1 sub.test.com\n10.20.0.2 *.sub.test.com\n".to_string(),
        ));
        let (url, server) = spawn_subscription_server(Arc::clone(&body)).await;
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf(), None);
        let state = AppState::load_with_overrides(
            paths,
            LoadOverrides {
                auto_start: Some(false),
                ..LoadOverrides::default()
            },
        );
        let mut cfg = state.snapshot().config;
        cfg.subscriptions.push(hostdns_common::RemoteSubscription {
            id: "s1".into(),
            name: "团队配置".into(),
            url: url.clone(),
            token: None,
            enabled: true,
            interval_secs: 60,
            content: String::new(),
            etag: None,
            last_checked_ms: None,
            last_success_ms: None,
            last_error: None,
            last_changed_ms: None,
            pending_diff: None,
            pending_content: None,
        });
        state.apply_config(cfg).await.unwrap();
        // Before fetch, subscription rules are absent. / 拉取前无订阅规则。
        assert!(state.engine.load().lookup("sub.test.com").is_none());

        let snap = state.fetch_subscription_now("s1").await.unwrap();
        let sub = snap
            .config
            .subscriptions
            .iter()
            .find(|s| s.id == "s1")
            .unwrap();
        // Nothing takes effect until the diff is approved. / 确认前不生效。
        assert!(sub.content.is_empty());
        assert!(sub.last_error.is_none());
        assert!(sub.last_success_ms.is_some());
        let diff = sub.pending_diff.as_ref().expect("first fetch diff");
        assert!(diff.first_fetch);
        assert_eq!(diff.added.len(), 2);
        assert!(diff.removed.is_empty());
        assert!(state.engine.load().lookup("sub.test.com").is_none());
        let reviewed = diff.fetched_at_ms;
        assert!(state
            .acknowledge_subscription_diff("s1", Some(reviewed + 1))
            .await
            .is_err());
        let snap = state
            .acknowledge_subscription_diff("s1", Some(reviewed))
            .await
            .unwrap();
        assert!(snap.config.subscriptions[0].pending_diff.is_none());
        assert!(snap.config.subscriptions[0].pending_content.is_none());
        assert_eq!(
            state.engine.load().lookup("sub.test.com").unwrap().ips.to_vec(),
            vec!["10.20.0.1".parse::<IpAddr>().unwrap()]
        );

        // Changed content yields added/removed diff. / 内容变更生成增删 Diff。
        *body.lock().unwrap() =
            "10.20.0.1 sub.test.com\n10.20.0.9 new.sub.test.com\n".to_string();
        let snap = state.fetch_subscription_now("s1").await.unwrap();
        let sub = snap
            .config
            .subscriptions
            .iter()
            .find(|s| s.id == "s1")
            .unwrap();
        let diff = sub.pending_diff.as_ref().expect("change diff");
        assert!(!diff.first_fetch);
        assert_eq!(diff.added, vec!["10.20.0.9 new.sub.test.com"]);
        assert_eq!(diff.removed, vec!["10.20.0.2 *.sub.test.com"]);
        // The approved wildcard still answers. / 已确认的泛域名规则仍然有效。
        assert_eq!(
            state
                .engine
                .load()
                .lookup("new.sub.test.com")
                .unwrap()
                .ips
                .to_vec(),
            vec!["10.20.0.2".parse::<IpAddr>().unwrap()]
        );
        state.acknowledge_subscription_diff("s1", None).await.unwrap();
        assert_eq!(
            state
                .engine
                .load()
                .lookup("new.sub.test.com")
                .unwrap()
                .ips
                .to_vec(),
            vec!["10.20.0.9".parse::<IpAddr>().unwrap()]
        );

        *body.lock().unwrap() = "10.20.0.1 sub.test.com\n".to_string();
        state.fetch_subscription_now("s1").await.unwrap();

        // Saving stale GUI config must preserve core-managed runtime fields.
        // 保存过期 GUI 配置必须保留核心托管的运行态字段。
        let mut stale = state.snapshot().config;
        stale.strip_subscription_payload();
        stale.subscriptions[0].last_success_ms = None;
        state.apply_config(stale).await.unwrap();
        let sub = state.snapshot().config.subscriptions[0].clone();
        assert!(sub.content.contains("new.sub.test.com"));
        assert!(sub.pending_diff.is_some());
        assert_eq!(sub.pending_content.as_deref(), Some("10.20.0.1 sub.test.com\n"));
        assert!(sub.last_success_ms.is_some());

        // HTTP failure records last_error and returns an error. / HTTP 失败记录错误。
        let mut bad = state.snapshot().config;
        bad.subscriptions[0].url = "http://127.0.0.1:1/hosts".into();
        state.apply_config(bad).await.unwrap();
        let err = state.fetch_subscription_now("s1").await.unwrap_err();
        assert!(!err.is_empty());
        assert!(state.snapshot().config.subscriptions[0].last_error.is_some());

        server.abort();
        std::env::remove_var("HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS");
    }
}
