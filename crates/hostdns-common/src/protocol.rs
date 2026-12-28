//! Newline-delimited JSON protocol over the local secure IPC channel.
//! 本地安全 IPC 通道上的按行 JSON 协议。

use crate::log::{ClientProbe, DeviceInfo, LogBatch, LogRecord, MetricsSnapshot, StateSnapshot};
use crate::model::AppConfig;
use serde::{Deserialize, Serialize};

/// IPC protocol version. / IPC 协议版本。
pub const IPC_VERSION: &str = "2";

/// Requests sent from GUI to core. / GUI 发往核心的请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum IpcRequest {
    Hello { version: String, pid: u32 },
    Heartbeat { ts_ms: u64 },
    GetState,
    GetLogs,
    SaveConfig { config: AppConfig },
    StartService,
    StopService,
    ClearLogs,
    SetLogStream { enabled: bool },
    ReadSystemHosts,
    ApplyResolver { domains: Vec<String> },
    RemoveResolver,
    /// Fetch one remote subscription immediately. / 立即拉取指定远程订阅。
    FetchSubscription { id: String },
    /// Acknowledge and clear the pending diff audit for a subscription.
    /// 确认并清除订阅的待审计 Diff。
    ///
    /// `fetched_at_ms` names the diff the user reviewed, so newer content fetched
    /// in the meantime cannot be approved unseen.
    /// `fetched_at_ms` 指明用户审阅的 Diff，避免误确认期间新拉取的内容。
    AcknowledgeSubscriptionDiff {
        id: String,
        #[serde(default)]
        fetched_at_ms: Option<u64>,
    },
    /// Point local system DNS at 127.0.0.1 (requires port 53 + loopback).
    /// 将本机系统 DNS 指向 127.0.0.1（要求端口 53 且绑定回环）。
    EnableGlobalTakeover,
    /// Restore original system DNS. / 恢复原始系统 DNS。
    DisableGlobalTakeover,
    /// Emergency reset: restore from persisted backup even if flag is stale.
    /// 一键重置：即使状态标记异常也从持久化备份恢复系统 DNS。
    ResetSystemDns,
    /// Clear the dirty-state recovery notice. / 清除脏状态恢复提示。
    AcknowledgeRecovery,
    /// Stop a core that was started by the GUI; refused by the system service.
    /// 停止由 GUI 拉起的核心；系统服务会拒绝该请求。
    Shutdown,
}

/// Responses sent from core to GUI. / 核心发往 GUI 的响应。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum IpcResponse {
    Ok,
    State { state: Box<StateSnapshot> },
    Logs { records: Vec<LogRecord> },
    Text { content: String },
    Error { message: String },
}

/// Envelope for all IPC frames. / 所有 IPC 帧的统一信封。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IpcMessage {
    Request { id: u64, request: IpcRequest },
    Response { id: u64, response: IpcResponse },
    Event { event: CoreEvent },
}

/// Events pushed from core to subscribed GUI clients. / 核心推送给订阅客户端的异步事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CoreEvent {
    LogBatch(LogBatch),
    State { state: Box<StateSnapshot> },
    Metrics {
        metrics: MetricsSnapshot,
        devices: Vec<DeviceInfo>,
        #[serde(alias = "dropped_logs")]
        dropped_logs: u64,
        #[serde(default)]
        probes: Vec<ClientProbe>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let msg = IpcMessage::Request {
            id: 7,
            request: IpcRequest::SaveConfig {
                config: AppConfig::default(),
            },
        };
        let text = serde_json::to_string(&msg).unwrap();
        assert!(text.contains("\"kind\":\"request\""));
        assert!(text.contains("\"type\":\"saveConfig\""));
        let back: IpcMessage = serde_json::from_str(&text).unwrap();
        match back {
            IpcMessage::Request { id, request } => {
                assert_eq!(id, 7);
                assert!(matches!(request, IpcRequest::SaveConfig { .. }));
            }
            _ => panic!("unexpected variant"),
        }
    }

    #[test]
    fn core_event_metrics_uses_camel_case_fields() {
        let event = CoreEvent::Metrics {
            metrics: MetricsSnapshot::default(),
            devices: vec![],
            dropped_logs: 3,
            probes: vec![],
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"type\":\"metrics\""));
        assert!(json.contains("\"droppedLogs\":3"));
        assert!(!json.contains("\"dropped_logs\""));
        let back: CoreEvent = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, CoreEvent::Metrics { dropped_logs: 3, .. }));

        // Legacy snake_case payload must deserialize via serde alias.
        // 旧版下划线负载必须通过 serde alias 兼容反序列化。
        let legacy_json = json.replace("\"droppedLogs\":3", "\"dropped_logs\":3");
        let legacy: CoreEvent = serde_json::from_str(&legacy_json).unwrap();
        assert!(matches!(legacy, CoreEvent::Metrics { dropped_logs: 3, .. }));
    }
}
