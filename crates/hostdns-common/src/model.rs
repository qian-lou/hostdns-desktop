//! Shared domain models and configuration between the privileged core and the GUI.
//! 特权核心与桌面 GUI 共享的数据模型与配置定义。

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// Upper bound for the configurable rule TTL (seconds). / 规则 TTL 上限（秒）。
pub const MAX_TTL_SECONDS: u32 = 60;
/// Upper bound for the per-source token bucket rate (QPS). / 单源令牌桶速率上限。
pub const MAX_RATE_LIMIT_QPS: u32 = 100_000;
/// Default diagnostic HTTP port. / 诊断 HTTP 默认端口。
pub const DEFAULT_DIAG_HTTP_PORT: u16 = 5380;
/// Default upstream timeout (milliseconds). / 上游超时默认值（毫秒）。
pub const DEFAULT_UPSTREAM_TIMEOUT_MS: u64 = 2_000;
/// Default max in-flight upstream requests. / 默认最大在途上游请求数。
pub const DEFAULT_MAX_INFLIGHT_UPSTREAMS: usize = 1024;
/// Default per-source rate limit (QPS). / 默认单源限流（QPS）。
pub const DEFAULT_RATE_LIMIT_QPS: u32 = 200;
/// Default TTL for rule hits (seconds). / 命中规则的默认 TTL（秒）。
pub const DEFAULT_TTL_SECONDS: u32 = 1;
/// Maximum accepted remote subscription body size (2 MiB). / 远程订阅响应体大小上限（2 MiB）。
pub const MAX_SUBSCRIPTION_BYTES: usize = 2 * 1024 * 1024;
/// Maximum length of one IPC frame (16 MiB), shared by the core and the GUI.
/// 单个 IPC 帧的最大长度（16 MiB），核心与 GUI 共用。
pub const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Default remote subscription request timeout (milliseconds). / 远程订阅请求默认超时（毫秒）。
pub const DEFAULT_SUBSCRIPTION_TIMEOUT_MS: u64 = 10_000;
/// Default remote subscription refresh interval (seconds). / 远程订阅默认刷新间隔（秒）。
pub const DEFAULT_SUBSCRIPTION_INTERVAL_SECS: u64 = 300;
/// Minimum remote subscription refresh interval (seconds). / 远程订阅最小刷新间隔（秒）。
pub const MIN_SUBSCRIPTION_INTERVAL_SECS: u64 = 5;
/// Maximum remote subscription refresh interval (seconds). / 远程订阅最大刷新间隔（秒）。
pub const MAX_SUBSCRIPTION_INTERVAL_SECS: u64 = 86_400;
/// Maximum CNAME recursion depth. / CNAME 最大递归深度。
pub const MAX_CNAME_DEPTH: usize = 8;

fn default_true() -> bool {
    true
}

fn default_dns_port() -> u16 {
    53
}

fn default_diag_http_port() -> u16 {
    DEFAULT_DIAG_HTTP_PORT
}

fn default_ttl_seconds() -> u32 {
    DEFAULT_TTL_SECONDS
}

fn default_upstream_timeout_ms() -> u64 {
    DEFAULT_UPSTREAM_TIMEOUT_MS
}

fn default_max_inflight_upstreams() -> usize {
    DEFAULT_MAX_INFLIGHT_UPSTREAMS
}

fn default_rate_limit_qps() -> u32 {
    DEFAULT_RATE_LIMIT_QPS
}

fn default_public_fallback() -> Vec<IpAddr> {
    vec![
        "223.5.5.5".parse().expect("valid ip"),
        "119.29.29.29".parse().expect("valid ip"),
    ]
}

fn default_subscription_timeout_ms() -> u64 {
    DEFAULT_SUBSCRIPTION_TIMEOUT_MS
}

fn default_subscription_interval_secs() -> u64 {
    DEFAULT_SUBSCRIPTION_INTERVAL_SECS
}

/// Line-level audit diff produced when a subscription is fetched.
/// 远程订阅拉取后生成的行级审计 Diff。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionDiff {
    /// True when this was the first successful fetch. / 是否为首次成功拉取。
    pub first_fetch: bool,
    /// Lines present in the new content but not the old. / 新增行。
    pub added: Vec<String>,
    /// Lines present in the old content but not the new. / 删除行。
    pub removed: Vec<String>,
    pub fetched_at_ms: u64,
}

/// A read-only remote hosts subscription (HTTPS only). / 只读远程 hosts 订阅（仅 HTTPS）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubscription {
    pub id: String,
    pub name: String,
    pub url: String,
    /// Access token sent as `Authorization: Bearer`, for private repositories.
    /// 访问令牌，以 `Authorization: Bearer` 发送，用于私有仓库。
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_subscription_interval_secs")]
    pub interval_secs: u64,
    /// Content the user has approved; the only content that takes part in resolution.
    /// 用户已确认的内容，只有它参与解析。
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_checked_ms: Option<u64>,
    #[serde(default)]
    pub last_success_ms: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_changed_ms: Option<u64>,
    /// Unacknowledged diff awaiting user audit. / 待用户审计确认的 Diff。
    #[serde(default)]
    pub pending_diff: Option<SubscriptionDiff>,
    /// Fetched content that becomes active once `pending_diff` is acknowledged.
    /// 已拉取、待确认 `pending_diff` 后才生效的内容。
    #[serde(default)]
    pub pending_content: Option<String>,
}

/// Group category: environment groups are mutually exclusive, general groups stack.
/// 分组类型：环境分组互斥单选，通用分组叠加多选。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GroupKind {
    Environment,
    General,
}

/// A hosts rule group edited by the user. / 用户编辑的 hosts 规则分组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleGroup {
    pub id: String,
    pub name: String,
    pub kind: GroupKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub content: String,
}

/// Conditional (split) DNS forwarder keyed by domain suffix.
/// 按域名后缀分流的条件转发规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConditionalForwarder {
    pub suffix: String,
    pub upstreams: Vec<IpAddr>,
}

/// Per-device environment binding: isolates a client IP to one environment group.
/// 按设备 IP 隔离环境：将特定客户端 IP 绑定到指定环境分组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEnvBinding {
    pub ip: IpAddr,
    pub env_group_id: String,
}

/// Persistent application configuration. / 持久化应用配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    pub dns_port: u16,
    pub bind_loopback: bool,
    /// Preferred LAN interface IP to bind; `None` means auto-detect outbound IP.
    /// 绑定的首选局域网网卡 IP；为空表示自动探测默认出口 IP。
    pub preferred_lan_ip: Option<IpAddr>,
    pub ttl_seconds: u32,
    pub upstream_timeout_ms: u64,
    pub max_inflight_upstreams: usize,
    pub race_upstreams: bool,
    /// Primary upstreams; empty means use the DHCP snapshot.
    /// 主上游；为空时使用 DHCP 快照中的 DNS。
    pub upstreams: Vec<IpAddr>,
    /// Fallback public upstreams after primary failures. / 主上游失败后的公共降级上游。
    pub public_fallback: Vec<IpAddr>,
    pub conditional_forwarders: Vec<ConditionalForwarder>,
    /// Domain suffixes that must never be sent to the public fallback.
    /// 绝不发往公共 DNS 的域名后缀。
    pub internal_domains: Vec<String>,
    pub acl_enabled: bool,
    pub paired_only: bool,
    pub paired_devices: Vec<IpAddr>,
    pub rate_limit_qps: u32,
    pub diag_http_port: u16,
    pub auto_start: bool,
    #[serde(default = "default_subscription_timeout_ms")]
    pub subscription_timeout_ms: u64,
    #[serde(default)]
    pub subscriptions: Vec<RemoteSubscription>,
    pub active_env_group: Option<String>,
    pub active_general_groups: Vec<String>,
    /// Per-device environment overrides for parallel testing. / 按设备 IP 隔离的环境绑定。
    #[serde(default)]
    pub device_env_bindings: Vec<DeviceEnvBinding>,
    pub groups: Vec<RuleGroup>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            dns_port: default_dns_port(),
            bind_loopback: true,
            preferred_lan_ip: None,
            ttl_seconds: default_ttl_seconds(),
            upstream_timeout_ms: default_upstream_timeout_ms(),
            max_inflight_upstreams: default_max_inflight_upstreams(),
            race_upstreams: false,
            upstreams: Vec::new(),
            public_fallback: default_public_fallback(),
            conditional_forwarders: Vec::new(),
            internal_domains: Vec::new(),
            acl_enabled: true,
            paired_only: false,
            paired_devices: Vec::new(),
            rate_limit_qps: default_rate_limit_qps(),
            diag_http_port: default_diag_http_port(),
            auto_start: true,
            subscription_timeout_ms: default_subscription_timeout_ms(),
            subscriptions: Vec::new(),
            active_env_group: None,
            active_general_groups: Vec::new(),
            device_env_bindings: Vec::new(),
            groups: Vec::new(),
        }
    }
}

impl AppConfig {
    /// Clamp numeric fields into their safe ranges. / 将数值字段收敛到安全范围。
    ///
    /// Returns `true` when any field was modified. / 若发生修改返回 `true`。
    pub fn sanitize(&mut self) -> bool {
        let mut changed = false;
        let ttl = self.ttl_seconds.min(MAX_TTL_SECONDS);
        if ttl != self.ttl_seconds {
            self.ttl_seconds = ttl;
            changed = true;
        }
        if self.max_inflight_upstreams == 0 {
            self.max_inflight_upstreams = DEFAULT_MAX_INFLIGHT_UPSTREAMS;
            changed = true;
        }
        if self.upstream_timeout_ms == 0 {
            self.upstream_timeout_ms = DEFAULT_UPSTREAM_TIMEOUT_MS;
            changed = true;
        }
        if self.rate_limit_qps > MAX_RATE_LIMIT_QPS {
            self.rate_limit_qps = MAX_RATE_LIMIT_QPS;
            changed = true;
        }
        let sub_timeout = self.subscription_timeout_ms.clamp(100, 60_000);
        if sub_timeout != self.subscription_timeout_ms {
            self.subscription_timeout_ms = sub_timeout;
            changed = true;
        }
        for subscription in &mut self.subscriptions {
            let interval = subscription
                .interval_secs
                .clamp(MIN_SUBSCRIPTION_INTERVAL_SECS, MAX_SUBSCRIPTION_INTERVAL_SECS);
            if interval != subscription.interval_secs {
                subscription.interval_secs = interval;
                changed = true;
            }
        }
        // The user's own environments plus those delivered by the team.
        // 个人环境与团队下发的环境。
        let environments: std::collections::HashSet<String> = self
            .groups
            .iter()
            .filter(|g| g.kind == GroupKind::Environment)
            .map(|g| g.id.clone())
            .chain(self.team_environments().into_iter().map(|env| env.id))
            .collect();
        if self
            .active_env_group
            .as_ref()
            .is_some_and(|active| !environments.contains(active))
        {
            self.active_env_group = None;
            changed = true;
        }
        let before = self.active_general_groups.len();
        self.active_general_groups
            .retain(|id| self.groups.iter().any(|g| g.id == *id && g.kind == GroupKind::General));
        let mut seen_general = std::collections::HashSet::new();
        self.active_general_groups
            .retain(|id| seen_general.insert(id.clone()));
        if self.active_general_groups.len() != before {
            changed = true;
        }
        // Drop bindings referencing missing/non-environment groups and dedupe by IP.
        // 丢弃指向不存在或非环境分组的绑定，并按 IP 去重。
        // Time: O(B) Space: O(B) / 时间复杂度 O(B)，空间复杂度 O(B)
        let mut seen_ips: std::collections::HashSet<IpAddr> =
            std::collections::HashSet::with_capacity(self.device_env_bindings.len());
        let before_bindings = self.device_env_bindings.len();
        self.device_env_bindings.retain(|binding| {
            environments.contains(&binding.env_group_id) && seen_ips.insert(binding.ip)
        });
        if self.device_env_bindings.len() != before_bindings {
            changed = true;
        }
        changed
    }

    /// Drop subscription payloads owned by the core before sending a config to it;
    /// the core restores them from its own copy when saving.
    /// 向核心发送配置前去除由核心托管的订阅正文，核心保存时会从自身副本恢复。
    pub fn strip_subscription_payload(&mut self) {
        for subscription in &mut self.subscriptions {
            subscription.content = String::new();
            subscription.pending_content = None;
            subscription.pending_diff = None;
        }
    }

    /// Whether two configs require rebinding the DNS listeners.
    /// 两份配置是否需要重新绑定 DNS 监听。
    pub fn needs_rebind(&self, other: &Self) -> bool {
        self.dns_port != other.dns_port
            || self.bind_loopback != other.bind_loopback
            || self.preferred_lan_ip != other.preferred_lan_ip
    }
}

/// A single fault-tolerant parse error tied to a source line. / 绑定到源码行的容错解析错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleLineError {
    /// 1-based line number. / 从 1 开始的行号。
    pub line: usize,
    pub message: String,
    pub raw: String,
}

/// A rule overridden by a higher-priority active group. / 被更高优先级激活分组覆盖的规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictInfo {
    pub group_id: String,
    pub line: usize,
    /// Normalized pattern, e.g. `api.dev.com` or `*.dev.com`. / 规范化后的模式。
    pub pattern: String,
    pub overridden_by_group_id: String,
    pub overridden_by: String,
}

/// Domains a wildcard rule does not cover because another active group defines
/// them exactly; an exact rule always beats a wildcard.
/// 泛域名规则未覆盖的域名：其他激活分组对它们有精确规则，而精确规则始终优先。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WildcardException {
    pub line: usize,
    pub pattern: String,
    /// The first few domains, sorted. / 排序后的前几个域名。
    pub domains: Vec<String>,
    pub total: usize,
    /// Groups holding the exact rules of the listed domains. / 所列域名的精确规则所在分组。
    pub group_name: String,
}

/// Diagnostics for one group, consumed by the editor for inline annotations.
/// 单个分组的诊断信息，供编辑器行内标注使用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupDiagnostics {
    pub group_id: String,
    pub errors: Vec<RuleLineError>,
    pub conflicts: Vec<ConflictInfo>,
    #[serde(default)]
    pub exceptions: Vec<WildcardException>,
}

/// Network interface summary shown in the UI. / 界面展示的网卡摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetInterface {
    pub name: String,
    pub ip: IpAddr,
    pub is_loopback: bool,
    /// True for a bindable LAN IPv4 address. / 可绑定的局域网 IPv4 地址。
    pub is_lan: bool,
}

/// Port conflict diagnosis result. / 端口占用冲突诊断结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortConflict {
    pub port: u16,
    pub protocol: String,
    pub pid: Option<u32>,
    pub process_name: Option<String>,
    pub command: Option<String>,
    pub message: String,
}

/// DNS listener state. / DNS 监听服务状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ServiceStatus {
    Stopped,
    Running {
        port: u16,
        #[serde(alias = "bind_ips")]
        bind_ips: Vec<IpAddr>,
        #[serde(alias = "diag_port")]
        diag_port: u16,
    },
    Error {
        message: String,
        conflicts: Vec<PortConflict>,
        #[serde(alias = "permission_denied")]
        permission_denied: bool,
    },
}

impl ServiceStatus {
    pub fn is_running(&self) -> bool {
        matches!(self, ServiceStatus::Running { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_matches_prd() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.dns_port, 53);
        assert_eq!(cfg.ttl_seconds, 1);
        assert_eq!(cfg.upstream_timeout_ms, 2000);
        assert_eq!(cfg.max_inflight_upstreams, 1024);
        assert_eq!(cfg.rate_limit_qps, 200);
        assert_eq!(cfg.diag_http_port, 5380);
        assert!(cfg.acl_enabled);
        assert!(cfg.bind_loopback);
        assert_eq!(cfg.public_fallback.len(), 2);
    }

    #[test]
    fn sanitize_clamps_ttl_and_cleans_active_ids() {
        let mut cfg = AppConfig {
            ttl_seconds: 999,
            active_env_group: Some("missing".into()),
            active_general_groups: vec!["g1".into(), "ghost".into(), "g1".into()],
            groups: vec![RuleGroup {
                id: "g1".into(),
                name: "通用".into(),
                kind: GroupKind::General,
                enabled: true,
                content: String::new(),
            }],
            ..AppConfig::default()
        };
        assert!(cfg.sanitize());
        assert_eq!(cfg.ttl_seconds, MAX_TTL_SECONDS);
        assert_eq!(cfg.active_env_group, None);
        assert_eq!(cfg.active_general_groups, vec!["g1".to_string()]);
    }

    #[test]
    fn sanitize_cleans_device_env_bindings() {
        let mut cfg = AppConfig {
            active_env_group: Some("env-dev".into()),
            groups: vec![
                RuleGroup {
                    id: "env-dev".into(),
                    name: "开发环境".into(),
                    kind: GroupKind::Environment,
                    enabled: true,
                    content: String::new(),
                },
                RuleGroup {
                    id: "env-pre".into(),
                    name: "预发环境".into(),
                    kind: GroupKind::Environment,
                    enabled: true,
                    content: String::new(),
                },
                RuleGroup {
                    id: "gen".into(),
                    name: "通用".into(),
                    kind: GroupKind::General,
                    enabled: true,
                    content: String::new(),
                },
            ],
            device_env_bindings: vec![
                DeviceEnvBinding {
                    ip: "192.168.1.50".parse().unwrap(),
                    env_group_id: "env-dev".into(),
                },
                DeviceEnvBinding {
                    ip: "192.168.1.50".parse().unwrap(),
                    env_group_id: "env-pre".into(),
                },
                DeviceEnvBinding {
                    ip: "192.168.1.51".parse().unwrap(),
                    env_group_id: "env-pre".into(),
                },
                DeviceEnvBinding {
                    ip: "192.168.1.52".parse().unwrap(),
                    env_group_id: "gen".into(),
                },
                DeviceEnvBinding {
                    ip: "192.168.1.53".parse().unwrap(),
                    env_group_id: "ghost".into(),
                },
            ],
            ..AppConfig::default()
        };
        assert!(cfg.sanitize());
        assert_eq!(cfg.device_env_bindings.len(), 2);
        assert_eq!(cfg.device_env_bindings[0].env_group_id, "env-dev");
        assert_eq!(cfg.device_env_bindings[1].ip, "192.168.1.51".parse::<IpAddr>().unwrap());
        assert_eq!(cfg.device_env_bindings[1].env_group_id, "env-pre");
    }

    #[test]
    fn sanitize_keeps_team_environments_while_they_exist() {
        let subscription: RemoteSubscription = serde_json::from_str(
            r##"{"id":"s1","name":"团队","url":"https://example.com/hosts",
                "content":"#! environment 开发\n10.0.0.1 a.com\n"}"##,
        )
        .unwrap();
        let id = crate::team_environment_id("s1", "开发");
        let mut cfg = AppConfig {
            active_env_group: Some(id.clone()),
            device_env_bindings: vec![DeviceEnvBinding {
                ip: "192.168.1.50".parse().unwrap(),
                env_group_id: id.clone(),
            }],
            subscriptions: vec![subscription],
            ..AppConfig::default()
        };
        assert!(!cfg.sanitize());
        assert_eq!(cfg.active_env_group, Some(id));
        cfg.subscriptions[0].enabled = false;
        assert!(cfg.sanitize());
        assert_eq!(cfg.active_env_group, None);
        assert!(cfg.device_env_bindings.is_empty());
    }

    #[test]
    fn config_roundtrip_uses_camel_case() {
        let cfg = AppConfig::default();
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"dnsPort\":53"));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn service_status_serializes_camel_case_fields() {
        // Running variant must serialize camelCase fields and round-trip cleanly.
        // Running 分支必须序列化为驼峰字段并可往返反序列化。
        let running = ServiceStatus::Running {
            port: 53,
            bind_ips: vec!["127.0.0.1".parse().unwrap()],
            diag_port: 5380,
        };
        let running_json = serde_json::to_string(&running).unwrap();
        assert!(running_json.contains("\"state\":\"running\""));
        assert!(running_json.contains("\"bindIps\""));
        assert!(running_json.contains("\"diagPort\""));
        assert!(!running_json.contains("\"bind_ips\""));
        assert!(!running_json.contains("\"diag_port\""));
        let running_back: ServiceStatus = serde_json::from_str(&running_json).unwrap();
        assert_eq!(running_back, running);

        // Error variant must serialize camelCase fields and round-trip cleanly.
        // Error 分支必须序列化为驼峰字段并可往返反序列化。
        let error = ServiceStatus::Error {
            message: "err".into(),
            conflicts: vec![],
            permission_denied: true,
        };
        let error_json = serde_json::to_string(&error).unwrap();
        assert!(error_json.contains("\"state\":\"error\""));
        assert!(error_json.contains("\"permissionDenied\":true"));
        assert!(!error_json.contains("\"permission_denied\""));
        let error_back: ServiceStatus = serde_json::from_str(&error_json).unwrap();
        assert_eq!(error_back, error);

        // Legacy snake_case JSON must deserialize via serde aliases.
        // 旧版下划线 JSON 必须通过 serde alias 兼容反序列化。
        let legacy_json =
            r#"{"state":"running","port":53,"bind_ips":["127.0.0.1"],"diag_port":5380}"#;
        let legacy: ServiceStatus = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy, running);
    }
}
