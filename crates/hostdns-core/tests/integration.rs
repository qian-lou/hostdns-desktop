//! End-to-end integration tests: real UDP/TCP DNS queries, diagnostic HTTP,
//! secure IPC and port conflict diagnosis.
//! 端到端集成测试：真实 UDP/TCP DNS 查询、诊断 HTTP、安全 IPC 与端口冲突诊断。

use hickory_proto::op::{Message, MessageType, Query, ResponseCode};
use hickory_proto::rr::{Name, RData, RecordType};
use hostdns_common::{
    AppConfig, CoreEvent, DeviceEnvBinding, GroupKind, IpcMessage, IpcRequest, IpcResponse,
    LogAction, RuleGroup, ServiceStatus,
};
use hostdns_core::{ipc::start_ipc_server, AppPaths, AppState, LoadOverrides};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

fn free_port() -> u16 {
    for _ in 0..64 {
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp.local_addr().unwrap().port();
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("无法分配空闲端口");
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn test_config(dns_port: u16, diag_port: u16) -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.dns_port = dns_port;
    cfg.diag_http_port = diag_port;
    cfg.auto_start = false;
    // 127.0.0.1 is on the loop-prevention blacklist, so passthrough fails fast
    // with SERVFAIL instead of touching the network.
    // 127.0.0.1 位于防环路黑名单，因此透传会快速返回 SERVFAIL 而不访问外网。
    cfg.upstreams = vec![ip("127.0.0.1")];
    cfg.public_fallback = vec![];
    cfg.groups = vec![
        RuleGroup {
            id: "env".into(),
            name: "开发环境".into(),
            kind: GroupKind::Environment,
            enabled: true,
            content: "\
10.0.0.1 api.dev.com
10.0.0.2 *.dev.com
fd00::1 v6.dev.com
10.0.0.3 dual.dev.com
fd00::3 dual.dev.com
"
            .into(),
        },
        RuleGroup {
            id: "g1".into(),
            name: "通用规则".into(),
            kind: GroupKind::General,
            enabled: true,
            content: "10.9.9.9 api.dev.com\n10.8.8.8 exact.dev.com\n".into(),
        },
    ];
    cfg.active_env_group = Some("env".into());
    cfg.active_general_groups = vec!["g1".into()];
    cfg
}

async fn start_test_state() -> (Arc<AppState>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let dns_port = free_port();
    let diag_port = free_port();
    let paths = AppPaths::new(dir.path().to_path_buf(), Some(dir.path().join("core.sock")));
    let state = AppState::load_with_overrides(
        paths,
        LoadOverrides {
            auto_start: Some(false),
            ..LoadOverrides::default()
        },
    );
    state.apply_config(test_config(dns_port, diag_port)).await.unwrap();
    state.start_service().await.unwrap();
    (state, dir)
}

async fn udp_query(port: u16, domain: &str, qtype: RecordType) -> Message {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.connect(("127.0.0.1", port)).await.unwrap();
    let mut req = Message::new();
    req.set_id(0x1357);
    req.set_recursion_desired(true);
    req.add_query(Query::query(
        Name::from_ascii(format!("{domain}.")).unwrap(),
        qtype,
    ));
    let bytes = req.to_vec().unwrap();
    socket.send(&bytes).await.unwrap();
    let mut buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(3), socket.recv(&mut buf))
        .await
        .expect("DNS UDP 响应超时")
        .unwrap();
    let resp = Message::from_vec(&buf[..n]).unwrap();
    assert_eq!(resp.message_type(), MessageType::Response);
    assert_eq!(resp.id(), 0x1357);
    resp
}

async fn tcp_query(port: u16, domain: &str, qtype: RecordType) -> Message {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut req = Message::new();
    req.set_id(0x2468);
    req.add_query(Query::query(
        Name::from_ascii(format!("{domain}.")).unwrap(),
        qtype,
    ));
    let bytes = req.to_vec().unwrap();
    stream
        .write_all(&(bytes.len() as u16).to_be_bytes())
        .await
        .unwrap();
    stream.write_all(&bytes).await.unwrap();
    let mut len_buf = [0u8; 2];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut len_buf))
        .await
        .expect("TCP 响应超时")
        .unwrap();
    let mut body = vec![0u8; usize::from(u16::from_be_bytes(len_buf))];
    stream.read_exact(&mut body).await.unwrap();
    Message::from_vec(&body).unwrap()
}

fn answer_ips(resp: &Message) -> Vec<IpAddr> {
    resp.answers()
        .iter()
        .filter_map(|record| match record.data() {
            Some(RData::A(a)) => Some(IpAddr::V4(a.0)),
            Some(RData::AAAA(aaaa)) => Some(IpAddr::V6(aaaa.0)),
            _ => None,
        })
        .collect()
}

fn has_negative_soa(resp: &Message) -> bool {
    resp.name_servers().iter().any(|record| {
        record.ttl() == 1
            && matches!(record.data(), Some(RData::SOA(soa)) if soa.minimum() == 1)
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dns_engine_end_to_end_matrix() {
    let (state, _dir) = start_test_state().await;
    let snap = state.snapshot();
    let ServiceStatus::Running { port, bind_ips, diag_port } = snap.service.clone() else {
        panic!("service should be running, got {:?}", snap.service);
    };
    assert!(bind_ips.contains(&ip("127.0.0.1")));
    assert!(!bind_ips.iter().any(|addr| addr.is_unspecified()));
    assert!(diag_port >= snap.config.diag_http_port);

    // 1. Exact env rule wins over general group conflict. / 环境分组精确规则胜出。
    let resp = udp_query(port, "api.dev.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::NoError);
    assert_eq!(answer_ips(&resp), vec![ip("10.0.0.1")]);
    assert_eq!(resp.answers()[0].ttl(), 1);

    // 2. Wildcard match. / 泛域名匹配。
    let resp = udp_query(port, "foo.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.0.2")]);

    // 3. Exact match in a lower-priority group beats wildcard. / 精确匹配优先于泛域名。
    let resp = udp_query(port, "exact.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.8.8.8")]);

    // 4. Wildcard does not match root domain: no rule -> passthrough -> SERVFAIL
    //    because the only upstream is blacklisted.
    //    泛域名不匹配根域：无规则命中，上游被黑名单过滤后返回 SERVFAIL。
    let resp = udp_query(port, "dev.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::ServFail);

    // 5. IPv6-only rule: AAAA answered, A returns NODATA with SOA TTL=1.
    let resp = udp_query(port, "v6.dev.com", RecordType::AAAA).await;
    assert_eq!(answer_ips(&resp), vec![ip("fd00::1")]);
    let resp = udp_query(port, "v6.dev.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::NoError);
    assert!(resp.answers().is_empty());
    assert!(has_negative_soa(&resp));

    // 6. Dual-stack: A and AAAA each return their family. / 双栈分别返回对应族。
    let resp = udp_query(port, "dual.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.0.3")]);
    let resp = udp_query(port, "dual.dev.com", RecordType::AAAA).await;
    assert_eq!(answer_ips(&resp), vec![ip("fd00::3")]);

    // 7. HTTPS(65) / SVCB(64) intercepted with NODATA. / 拦截 HTTPS/SVCB。
    for qtype in [RecordType::HTTPS, RecordType::SVCB] {
        let resp = udp_query(port, "api.dev.com", qtype).await;
        assert_eq!(resp.response_code(), ResponseCode::NoError);
        assert!(resp.answers().is_empty());
        assert!(has_negative_soa(&resp));
    }

    // 8. TXT passes through to upstream (blacklisted -> SERVFAIL proves passthrough).
    let resp = udp_query(port, "api.dev.com", RecordType::TXT).await;
    assert_eq!(resp.response_code(), ResponseCode::ServFail);

    // 9. TCP transport returns the same answer. / TCP 返回相同结果。
    let resp = tcp_query(port, "api.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.0.1")]);

    // 10. Built-in diagnostic domain resolves to loopback for local clients.
    let resp = udp_query(port, "check.hostdns.internal", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("127.0.0.1")]);
    let resp = udp_query(port, "check.hostdns.internal", RecordType::HTTPS).await;
    assert!(resp.answers().is_empty());
    assert!(has_negative_soa(&resp));

    // 11. Configurable TTL hot-applies without rebind. / TTL 热更新无需重绑定。
    let mut cfg = state.snapshot().config;
    cfg.ttl_seconds = 30;
    let snap = state.apply_config(cfg).await.unwrap();
    assert!(matches!(snap.service, ServiceStatus::Running { .. }));
    let resp = udp_query(port, "api.dev.com", RecordType::A).await;
    assert_eq!(resp.answers()[0].ttl(), 30);

    // 12. Logs and metrics are populated after micro-batch flush. / 日志与指标已汇总。
    tokio::time::sleep(Duration::from_millis(150)).await;
    let logs = state.logs.recent();
    assert!(logs.len() >= 10, "expected logs, got {}", logs.len());
    let api_hit = logs
        .iter()
        .find(|r| r.domain == "api.dev.com" && r.qtype == "A" && r.action == LogAction::Rule)
        .expect("rule hit log");
    assert!(api_hit.hit);
    assert_eq!(api_hit.group.as_deref(), Some("开发环境"));
    assert_eq!(api_hit.detail, "api.dev.com");
    assert_eq!(api_hit.result, vec!["10.0.0.1".to_string()]);
    assert_eq!(api_hit.protocol, "UDP");
    assert!(api_hit.elapsed_us < 1_000_000);
    let metrics = state.metrics.snapshot(hostdns_core::observability::now_ms(), state.logs.dropped());
    assert!(metrics.hits >= 8);
    assert!(metrics.total_queries >= 15);
    assert!(metrics.active_devices >= 1);
    assert_eq!(state.metrics.devices()[0].ip, ip("127.0.0.1"));

    // 13. Diagnostics include the conflict in the general group. / 诊断包含冲突信息。
    let diag = snap.diagnostics.iter().find(|d| d.group_id == "g1").unwrap();
    assert_eq!(diag.conflicts.len(), 1);
    assert_eq!(diag.conflicts[0].pattern, "api.dev.com");
    assert_eq!(diag.conflicts[0].overridden_by, "开发环境");

    state.stop_service();
    assert_eq!(state.snapshot().service, ServiceStatus::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acl_and_rate_limit_protect_hot_path() {
    let (state, _dir) = start_test_state().await;
    let snap = state.snapshot();
    let ServiceStatus::Running { port, .. } = snap.service else {
        panic!("not running");
    };

    // Direct hot-path call with a public source is dropped by ACL.
    let runtime = state.dns_runtime();
    let mut req = Message::new();
    req.set_id(1);
    req.add_query(Query::query(
        Name::from_ascii("api.dev.com.").unwrap(),
        RecordType::A,
    ));
    let raw = req.to_vec().unwrap();
    let blocked = hostdns_core::server::handle_query(&runtime, &raw, ip("8.8.8.8"), "UDP", false).await;
    assert!(blocked.is_none());

    // Paired-only mode allows only paired devices + loopback.
    let mut cfg = state.snapshot().config;
    cfg.paired_only = true;
    cfg.paired_devices = vec![ip("192.168.1.50")];
    state.apply_config(cfg).await.unwrap();
    let runtime = state.dns_runtime();
    assert!(
        hostdns_core::server::handle_query(&runtime, &raw, ip("192.168.1.51"), "UDP", false)
            .await
            .is_none()
    );
    assert!(
        hostdns_core::server::handle_query(&runtime, &raw, ip("192.168.1.50"), "UDP", false)
            .await
            .is_some()
    );

    // Rate limit: burst 2 -> later queries get REFUSED.
    let mut cfg = state.snapshot().config;
    cfg.rate_limit_qps = 2;
    state.apply_config(cfg).await.unwrap();
    let mut refused = 0;
    for _ in 0..6 {
        let resp = udp_query(port, "api.dev.com", RecordType::A).await;
        if resp.response_code() == ResponseCode::Refused {
            refused += 1;
        }
    }
    assert!(refused >= 1, "expected REFUSED under rate limit");
    state.stop_service();
}

async fn http_get(port: u16, path: &str, host: &str) -> (String, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let text = String::from_utf8_lossy(&response).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (head.to_string(), body.to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnostic_http_serves_status_and_page() {
    let (state, _dir) = start_test_state().await;
    let snap = state.snapshot();
    let diag_port = snap.diag_port;
    assert!(diag_port >= 5380 || diag_port == snap.config.diag_http_port);

    let (head, body) = http_get(
        diag_port,
        "/api/status",
        &format!("check.hostdns.internal:{diag_port}"),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 200"), "head: {head}");
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["sourceIp"], "127.0.0.1");
    assert_eq!(json["activeEnvGroup"], "开发环境");
    assert_eq!(json["activeGeneralGroups"][0], "通用规则");
    assert_eq!(json["diagPort"], diag_port);
    assert_eq!(json["warnings"].as_array().unwrap().len(), 0);

    // Wrong Host header triggers a bypass warning. / 非诊断 Host 触发绕过提示。
    let (_, body) = http_get(diag_port, "/api/status", "192.168.1.10:5380").await;
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(json["warnings"][0]
        .as_str()
        .unwrap()
        .contains("不是诊断域名"));

    let (head, body) = http_get(
        diag_port,
        "/",
        &format!("check.hostdns.internal:{diag_port}"),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 200"));
    assert!(body.contains("HostDNS 连接诊断"));
    assert!(body.contains("开发环境"));
    assert!(body.contains("127.0.0.1"));
    assert!(body.contains("私人 DNS"));
    assert!(body.contains("data-state=\"ok\""));
    // Opened by address, the page waits for the DNS change. / 用 IP 打开时等待修改 DNS。
    let (_, body) = http_get(diag_port, "/", "192.168.1.10:5380").await;
    assert!(body.contains("data-state=\"wait\""));
    let (head, _) = http_get(diag_port, "/api/ping", "p1.check.hostdns.internal").await;
    assert!(head.starts_with("HTTP/1.1 204"));

    // HTTP diag port conflict auto-increments. / 诊断端口冲突自动递增。
    let occupied = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();
    let ctx = Arc::new(hostdns_core::diag::DiagContext::new(
        hostdns_core::diag::DiagInfo::default(),
    ));
    let server = hostdns_core::diag::start_diag_server(ctx, &[ip("127.0.0.1")], occupied_port)
        .await
        .unwrap();
    assert_ne!(server.port, occupied_port);
    assert!(server.port > occupied_port);
    server.stop();
    drop(occupied);

    state.stop_service();
}

struct IpcClient {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    next_id: u64,
    events: Vec<CoreEvent>,
}

impl IpcClient {
    async fn connect(path: &Path) -> Self {
        let stream = tokio::net::UnixStream::connect(path).await.unwrap();
        let (read_half, write_half) = stream.into_split();
        Self {
            reader: BufReader::new(read_half),
            writer: write_half,
            next_id: 1,
            events: Vec::new(),
        }
    }

    async fn read_message(&mut self) -> IpcMessage {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(3), self.reader.read_line(&mut line))
            .await
            .expect("IPC 读取超时")
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn request(&mut self, request: IpcRequest) -> IpcResponse {
        let id = self.next_id;
        self.next_id += 1;
        let frame = IpcMessage::Request { id, request };
        let line = serde_json::to_string(&frame).unwrap();
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.write_all(b"\n").await.unwrap();
        self.writer.flush().await.unwrap();
        loop {
            match self.read_message().await {
                IpcMessage::Response { id: got, response } if got == id => return response,
                IpcMessage::Event { event } => self.events.push(event),
                IpcMessage::Response { id: 0, response } => return response,
                other => panic!("unexpected IPC frame: {other:?}"),
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ipc_protocol_state_logs_and_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let dns_port = free_port();
    let diag_port = free_port();
    let socket = dir.path().join("core.sock");
    let paths = AppPaths::new(dir.path().to_path_buf(), Some(socket.clone()));
    let state = AppState::load_with_overrides(
        paths,
        LoadOverrides {
            auto_start: Some(false),
            ..LoadOverrides::default()
        },
    );
    state.apply_config(test_config(dns_port, diag_port)).await.unwrap();
    let server = start_ipc_server(state.clone(), socket.clone()).await.unwrap();

    // Socket permissions are 0600. / 套接字权限为 0600。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    // A second core instance on the same socket is rejected. / 拒绝第二个实例。
    let duplicate = start_ipc_server(state.clone(), socket.clone()).await;
    assert!(duplicate.is_err());

    let mut client = IpcClient::connect(&socket).await;
    let resp = client
        .request(IpcRequest::Hello {
            version: "1".into(),
            pid: std::process::id(),
        })
        .await;
    assert!(matches!(resp, IpcResponse::Ok));

    let resp = client
        .request(IpcRequest::Heartbeat {
            ts_ms: hostdns_core::observability::now_ms(),
        })
        .await;
    assert!(matches!(resp, IpcResponse::Ok));
    assert!(state.gui_connected.load(std::sync::atomic::Ordering::Relaxed));

    let resp = client.request(IpcRequest::GetState).await;
    let IpcResponse::State { state: snap } = resp else {
        panic!("expected state, got {resp:?}");
    };
    assert_eq!(snap.config.dns_port, dns_port);
    assert_eq!(snap.service, ServiceStatus::Stopped);

    // Start service via IPC, then send a DNS query. / 通过 IPC 启动服务并查询。
    let resp = client.request(IpcRequest::StartService).await;
    let IpcResponse::State { state: snap } = resp else {
        panic!("expected state after start");
    };
    assert!(matches!(snap.service, ServiceStatus::Running { .. }));

    let dns_resp = udp_query(dns_port, "api.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&dns_resp), vec![ip("10.0.0.1")]);

    // Wait for the micro-batched LogBatch event over IPC. / 等待 IPC 日志微批事件。
    let mut got_batch = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        let msg = tokio::time::timeout(
            Duration::from_millis(300),
            client.read_message(),
        )
        .await;
        if let Ok(IpcMessage::Event {
            event: CoreEvent::LogBatch(batch),
        }) = msg
        {
            if batch.records.iter().any(|r| r.domain == "api.dev.com") {
                got_batch = true;
                break;
            }
        }
    }
    assert!(got_batch, "expected LogBatch event over IPC");

    // Pause log stream -> no new LogBatch events for a query. / 暂停日志推送。
    let resp = client
        .request(IpcRequest::SetLogStream { enabled: false })
        .await;
    assert!(matches!(resp, IpcResponse::Ok));
    let _ = udp_query(dns_port, "foo.dev.com", RecordType::A).await;
    let paused_event = tokio::time::timeout(Duration::from_millis(200), client.read_message()).await;
    if let Ok(IpcMessage::Event { event: CoreEvent::LogBatch(batch) }) = paused_event {
        // Only an already-in-flight batch could arrive; it must not contain the new query.
        assert!(!batch.records.iter().any(|r| r.domain == "foo.dev.com"));
    }
    let resp = client
        .request(IpcRequest::SetLogStream { enabled: true })
        .await;
    assert!(matches!(resp, IpcResponse::Ok));

    let resp = client.request(IpcRequest::GetLogs).await;
    let IpcResponse::Logs { records } = resp else {
        panic!("expected logs");
    };
    assert!(records.iter().any(|r| r.domain == "api.dev.com"));
    let resp = client.request(IpcRequest::ClearLogs).await;
    assert!(matches!(resp, IpcResponse::Ok));
    let resp = client.request(IpcRequest::GetLogs).await;
    let IpcResponse::Logs { records } = resp else {
        panic!("expected logs");
    };
    assert!(records.is_empty());

    // SaveConfig through IPC hot-reloads rules. / 通过 IPC 保存配置热重载规则。
    let mut cfg = state.snapshot().config;
    cfg.ttl_seconds = 9;
    let resp = client
        .request(IpcRequest::SaveConfig { config: cfg })
        .await;
    let IpcResponse::State { state: snap } = resp else {
        panic!("expected state after save");
    };
    assert_eq!(snap.config.ttl_seconds, 9);
    let dns_resp = udp_query(dns_port, "api.dev.com", RecordType::A).await;
    assert_eq!(dns_resp.answers()[0].ttl(), 9);

    // ReadSystemHosts returns the system hosts file. / 读取系统 hosts。
    let resp = client.request(IpcRequest::ReadSystemHosts).await;
    match resp {
        IpcResponse::Text { content } => assert!(!content.is_empty() || cfg!(windows)),
        other => panic!("unexpected hosts response: {other:?}"),
    }

    // Stop service via IPC. / 通过 IPC 停止服务。
    let resp = client.request(IpcRequest::StopService).await;
    let IpcResponse::State { state: snap } = resp else {
        panic!("expected state after stop");
    };
    assert_eq!(snap.service, ServiceStatus::Stopped);

    server.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cname_chains_respect_depth_and_detect_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let dns_port = free_port();
    let diag_port = free_port();
    let paths = AppPaths::new(dir.path().to_path_buf(), Some(dir.path().join("core.sock")));
    let state = AppState::load_with_overrides(
        paths,
        LoadOverrides {
            auto_start: Some(false),
            ..LoadOverrides::default()
        },
    );
    let mut cfg = test_config(dns_port, diag_port);
    let mut content = String::from(
        "\
a.test.com CNAME b.prod.com
b.prod.com CNAME c.prod.com
10.5.5.5 c.prod.com
loop1.test.com CNAME loop2.test.com
loop2.test.com CNAME loop1.test.com
dangling.test.com CNAME missing.prod.com
",
    );
    // 8-hop chain (allowed) ends at d9. / 8 层链（允许）。
    for i in 1..=8 {
        content.push_str(&format!("d{i}.test.com CNAME d{}.test.com\n", i + 1));
    }
    content.push_str("10.9.9.9 d9.test.com\n");
    // 9-hop chain (exceeds depth limit). / 9 层链（超过深度限制）。
    for i in 1..=9 {
        content.push_str(&format!("e{i}.test.com CNAME e{}.test.com\n", i + 1));
    }
    content.push_str("10.9.9.9 e10.test.com\n");
    cfg.groups = vec![RuleGroup {
        id: "env".into(),
        name: "CNAME".into(),
        kind: GroupKind::Environment,
        enabled: true,
        content,
    }];
    cfg.active_env_group = Some("env".into());
    cfg.active_general_groups = vec![];
    state.apply_config(cfg).await.unwrap();
    state.start_service().await.unwrap();
    let ServiceStatus::Running { port, .. } = state.snapshot().service else {
        panic!("service should be running");
    };

    // 1. Two-hop CNAME chain resolves to target IP with CNAME records prepended.
    //    两跳 CNAME 链解析到目标 IP 并前置 CNAME 记录。
    let resp = udp_query(port, "a.test.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::NoError);
    let cnames: Vec<String> = resp
        .answers()
        .iter()
        .filter_map(|record| match record.data() {
            Some(RData::CNAME(cname)) => Some(cname.0.to_ascii()),
            _ => None,
        })
        .collect();
    assert_eq!(cnames, vec!["b.prod.com.", "c.prod.com."]);
    assert_eq!(answer_ips(&resp), vec![ip("10.5.5.5")]);

    // 2. AAAA on IPv4-only chain target returns NODATA + chain records.
    //    IPv4-only 链目标的 AAAA 返回 NODATA 并附带 CNAME 链。
    let resp = udp_query(port, "a.test.com", RecordType::AAAA).await;
    assert_eq!(resp.response_code(), ResponseCode::NoError);
    assert!(answer_ips(&resp).is_empty());
    assert!(has_negative_soa(&resp));
    assert!(resp
        .answers()
        .iter()
        .any(|r| matches!(r.data(), Some(RData::CNAME(_)))));

    // 3. Explicit CNAME query returns only the first CNAME record. / CNAME 查询仅返回首条。
    let resp = udp_query(port, "a.test.com", RecordType::CNAME).await;
    assert_eq!(resp.answers().len(), 1);
    match resp.answers()[0].data() {
        Some(RData::CNAME(cname)) => assert_eq!(cname.0.to_ascii(), "b.prod.com."),
        other => panic!("expected CNAME record, got {other:?}"),
    }

    // 4. CNAME cycle returns SERVFAIL. / 循环引用返回 SERVFAIL。
    let resp = udp_query(port, "loop1.test.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::ServFail);

    // 5. Depth 8 is allowed, depth 9 is rejected. / 8 层允许，9 层拒绝。
    let resp = udp_query(port, "d1.test.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::NoError);
    assert_eq!(answer_ips(&resp), vec![ip("10.9.9.9")]);
    assert_eq!(
        resp.answers()
            .iter()
            .filter(|r| matches!(r.data(), Some(RData::CNAME(_))))
            .count(),
        8
    );
    let resp = udp_query(port, "e1.test.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::ServFail);

    // 6. Dangling CNAME target fails upstream (blacklisted -> SERVFAIL). / 悬空目标透传失败。
    let resp = udp_query(port, "dangling.test.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::ServFail);

    // 7. Logs record CNAME chain hits and cycle errors. / 日志记录 CNAME 命中与循环错误。
    tokio::time::sleep(Duration::from_millis(150)).await;
    let logs = state.logs.recent();
    assert!(logs.iter().any(|r| {
        r.domain == "loop1.test.com"
            && r.action == LogAction::Error
            && r.detail.contains("循环")
    }));
    assert!(logs
        .iter()
        .any(|r| r.domain == "a.test.com" && r.action == LogAction::Rule && r.hit));

    state.stop_service();
}

async fn query_from(
    runtime: &hostdns_core::server::DnsRuntime,
    source: &str,
    domain: &str,
    qtype: RecordType,
) -> Message {
    let mut req = Message::new();
    req.set_id(0x4321);
    req.set_recursion_desired(true);
    req.add_query(Query::query(
        Name::from_ascii(format!("{domain}.")).unwrap(),
        qtype,
    ));
    let raw = req.to_vec().unwrap();
    let response = hostdns_core::server::handle_query(runtime, &raw, ip(source), "UDP", false)
        .await
        .expect("query must be answered");
    Message::from_vec(&response).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_env_isolation_routes_by_source_ip() {
    let dir = tempfile::tempdir().unwrap();
    let dns_port = free_port();
    let diag_port = free_port();
    let paths = AppPaths::new(dir.path().to_path_buf(), Some(dir.path().join("core.sock")));
    let state = AppState::load_with_overrides(
        paths,
        LoadOverrides {
            auto_start: Some(false),
            ..LoadOverrides::default()
        },
    );
    let mut cfg = test_config(dns_port, diag_port);
    cfg.groups = vec![
        RuleGroup {
            id: "env-dev".into(),
            name: "开发环境".into(),
            kind: GroupKind::Environment,
            enabled: true,
            content: "10.0.0.1 api.dev.com\n10.0.0.2 *.dev.com\n".into(),
        },
        RuleGroup {
            id: "env-pre".into(),
            name: "预发环境".into(),
            kind: GroupKind::Environment,
            enabled: true,
            content: "10.0.2.1 api.dev.com\npre.prod.com CNAME target.prod.com\n10.0.2.9 target.prod.com\n".into(),
        },
        RuleGroup {
            id: "gen".into(),
            name: "通用".into(),
            kind: GroupKind::General,
            enabled: true,
            content: "10.8.8.8 exact.dev.com\n".into(),
        },
    ];
    cfg.active_env_group = Some("env-dev".into());
    cfg.active_general_groups = vec!["gen".into()];
    cfg.device_env_bindings = vec![DeviceEnvBinding {
        ip: "192.168.1.50".parse().unwrap(),
        env_group_id: "env-pre".into(),
    }];
    state.apply_config(cfg).await.unwrap();
    state.start_service().await.unwrap();
    let runtime = state.dns_runtime();

    // Unbound device uses the global dev environment. / 未绑定设备使用全局开发环境。
    let resp = query_from(&runtime, "192.168.1.51", "api.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.0.1")]);
    // Bound device sees the pre environment. / 绑定设备使用预发环境。
    let resp = query_from(&runtime, "192.168.1.50", "api.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.2.1")]);
    // Dev wildcard must not leak into the bound device's environment.
    // 开发环境的泛域名不会泄漏到绑定设备环境。
    let resp = query_from(&runtime, "192.168.1.50", "foo.dev.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::ServFail);
    // General rules still stack for bound devices. / 绑定设备仍叠加通用规则。
    let resp = query_from(&runtime, "192.168.1.50", "exact.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.8.8.8")]);
    // CNAME chain resolves inside the bound environment. / 绑定环境内 CNAME 链正常解析。
    let resp = query_from(&runtime, "192.168.1.50", "pre.prod.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::NoError);
    assert_eq!(answer_ips(&resp), vec![ip("10.0.2.9")]);
    assert!(resp
        .answers()
        .iter()
        .any(|record| matches!(record.data(), Some(RData::CNAME(_)))));
    // Global device does not see pre-env rules. / 全局设备看不到预发环境规则。
    let resp = query_from(&runtime, "192.168.1.51", "pre.prod.com", RecordType::A).await;
    assert_eq!(resp.response_code(), ResponseCode::ServFail);

    // Local loopback UDP query uses the global environment. / 本机回环查询使用全局环境。
    let resp = udp_query(dns_port, "api.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.0.1")]);

    // Logs attribute the winning group per source IP. / 日志按来源 IP 记录命中分组。
    tokio::time::sleep(Duration::from_millis(150)).await;
    let logs = state.logs.recent();
    assert!(logs.iter().any(|r| {
        r.domain == "api.dev.com"
            && r.source == ip("192.168.1.50")
            && r.group.as_deref() == Some("预发环境")
            && r.result == vec!["10.0.2.1".to_string()]
    }));
    assert!(logs.iter().any(|r| {
        r.domain == "api.dev.com"
            && r.source == ip("192.168.1.51")
            && r.group.as_deref() == Some("开发环境")
    }));

    // Hot-updating bindings takes effect without rebind. / 绑定热更新无需重绑定。
    let mut updated = state.snapshot().config;
    updated.device_env_bindings.push(DeviceEnvBinding {
        ip: "192.168.1.51".parse().unwrap(),
        env_group_id: "env-pre".into(),
    });
    let snap = state.apply_config(updated).await.unwrap();
    assert!(matches!(snap.service, ServiceStatus::Running { .. }));
    let runtime = state.dns_runtime();
    let resp = query_from(&runtime, "192.168.1.51", "api.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.2.1")]);

    // Clearing bindings restores the global environment. / 清空绑定恢复全局环境。
    let mut cleared = state.snapshot().config;
    cleared.device_env_bindings.clear();
    state.apply_config(cleared).await.unwrap();
    let runtime = state.dns_runtime();
    let resp = query_from(&runtime, "192.168.1.50", "api.dev.com", RecordType::A).await;
    assert_eq!(answer_ips(&resp), vec![ip("10.0.0.1")]);

    state.stop_service();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn port_conflict_is_diagnosed_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let paths = AppPaths::new(dir.path().to_path_buf(), None);
    let state = AppState::load_with_overrides(
        paths,
        LoadOverrides {
            auto_start: Some(false),
            ..LoadOverrides::default()
        },
    );
    let mut cfg = test_config(port, free_port());
    cfg.auto_start = false;
    state.apply_config(cfg).await.unwrap();

    // Occupy the loopback UDP port so binding fails with AddrInUse.
    // 占用回环 UDP 端口使绑定失败。
    let blocker = std::net::UdpSocket::bind(("127.0.0.1", port)).unwrap();
    let err = state.start_service().await.unwrap_err();
    assert!(!err.permission_denied);
    assert!(!err.conflicts.is_empty());
    let snap = state.snapshot();
    match snap.service {
        ServiceStatus::Error { message, conflicts, permission_denied } => {
            assert!(message.contains(&port.to_string()), "message: {message}");
            assert!(!conflicts.is_empty());
            assert!(!permission_denied);
        }
        other => panic!("expected error status, got {other:?}"),
    }

    drop(blocker);
    state.start_service().await.unwrap();
    assert!(matches!(state.snapshot().service, ServiceStatus::Running { .. }));
    state.stop_service();
}

#[cfg(unix)]
#[tokio::test]
async fn sigterm_shuts_the_daemon_down_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("core.sock");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_hostdns-core"))
        .arg("--config-dir")
        .arg(dir.path())
        .arg("--socket")
        .arg(&socket)
        .arg("--no-autostart")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(socket.exists(), "daemon did not start");

    // SAFETY: signals only the child process spawned above.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let mut status = None;
    for _ in 0..100 {
        status = child.try_wait().unwrap();
        if status.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    // Default SIGTERM handling would report a signal death, not success.
    // 默认的 SIGTERM 行为会表现为被信号杀死，而非正常退出。
    assert!(status.expect("daemon ignored SIGTERM").success());
    assert!(!socket.exists());
}
