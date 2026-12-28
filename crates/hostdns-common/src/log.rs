//! Log records, metrics and device models for the observability pipeline.
//! 可观测性管道使用的日志记录、指标与设备模型。

use crate::model::NetInterface;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// Ring buffer capacity for DNS logs. / DNS 日志环形缓冲容量。
pub const LOG_RING_CAPACITY: usize = 10_000;
/// Bounded log channel capacity. / 日志有界通道容量。
pub const LOG_CHANNEL_CAPACITY: usize = 4096;
/// Micro-batch flush interval (milliseconds). / 微批刷新间隔（毫秒）。
pub const LOG_FLUSH_INTERVAL_MS: u64 = 50;
/// Micro-batch max size. / 微批最大条数。
pub const LOG_BATCH_SIZE: usize = 50;
/// A device is considered active if seen within this window. / 活跃设备判定窗口。
pub const DEVICE_ACTIVE_WINDOW_MS: u64 = 5 * 60 * 1000;

/// How a query was handled. / 请求处理方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogAction {
    /// Answered from local rules. / 命中本地规则。
    Rule,
    /// Forwarded to an upstream resolver. / 转发上游解析。
    Upstream,
    /// Rejected by ACL or rate limit. / 被 ACL 或限流拦截。
    Blocked,
    /// Upstream or processing error. / 上游或处理错误。
    Error,
}

/// One DNS request log entry. / 单条 DNS 请求日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogRecord {
    pub id: u64,
    pub ts_ms: u64,
    pub source: IpAddr,
    /// `UDP` or `TCP`. / 传输协议。
    pub protocol: String,
    pub domain: String,
    pub qtype: String,
    pub action: LogAction,
    pub hit: bool,
    /// Winning rule group name, if any. / 命中的规则分组名。
    pub group: Option<String>,
    /// Human readable detail, e.g. rule pattern or upstream IP. / 可读详情。
    pub detail: String,
    /// Resolved values, e.g. IPs or rcode text. / 解析结果。
    pub result: Vec<String>,
    pub rcode: String,
    pub elapsed_us: u64,
}

/// A micro-batch of log records pushed to the GUI. / 推送给 GUI 的日志微批。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogBatch {
    pub records: Vec<LogRecord>,
    /// Cumulative count of records dropped due to a full channel. / 通道满导致的累计丢弃数。
    pub dropped: u64,
}

/// Aggregated metrics snapshot. / 聚合指标快照。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSnapshot {
    pub qps: f64,
    pub total_queries: u64,
    pub hits: u64,
    pub hit_rate: f64,
    pub blocked: u64,
    pub upstream_queries: u64,
    pub dropped_logs: u64,
    pub active_devices: usize,
}

/// Information about one seen client device. / 已见客户端设备信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub ip: IpAddr,
    pub query_count: u64,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub last_domain: Option<String>,
}

/// How far a device got while connecting, as seen from this computer.
/// 从本机看到的设备接入进度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientProbe {
    pub ip: IpAddr,
    /// Last time it opened the check page. / 最近打开诊断页的时间。
    pub page_ms: Option<u64>,
    /// Last time it reached the check page through this DNS. / 最近通过本机 DNS 访问诊断页的时间。
    pub dns_ok_ms: Option<u64>,
    /// Last time access control rejected it. / 最近被访问控制拒绝的时间。
    pub blocked_ms: Option<u64>,
}

/// Full state snapshot sent to the GUI. / 发送给 GUI 的完整状态快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateSnapshot {
    pub core_version: String,
    /// Protocol version; empty for cores older than this field.
    /// 协议版本；早于该字段的核心为空。
    #[serde(default)]
    pub ipc_version: String,
    pub config: crate::model::AppConfig,
    pub service: crate::model::ServiceStatus,
    pub metrics: MetricsSnapshot,
    pub devices: Vec<DeviceInfo>,
    #[serde(default)]
    pub probes: Vec<ClientProbe>,
    /// Environments delivered by enabled subscriptions. / 已启用订阅下发的环境。
    #[serde(default)]
    pub team_environments: Vec<crate::team::TeamEnvironment>,
    pub interfaces: Vec<NetInterface>,
    pub selected_lan_ip: Option<IpAddr>,
    pub diag_port: u16,
    pub dropped_logs: u64,
    pub diagnostics: Vec<crate::model::GroupDiagnostics>,
    pub resolver_domains: Vec<String>,
    pub dhcp_dns: Vec<IpAddr>,
    pub hostname: String,
    /// Whether the global system DNS takeover is active. / 全局本机 DNS 接管是否激活。
    pub global_takeover_active: bool,
    /// Dirty-state recovery notice shown once at startup / after heartbeat rollback.
    /// 启动自检或心跳回滚后展示一次的恢复提示。
    pub dns_recovery_notice: Option<String>,
}
