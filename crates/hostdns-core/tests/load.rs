//! High-concurrency load test (dnsperf-style) for the local DNS engine.
//! 本地 DNS 引擎高并发压测（dnsperf 风格）。

use hickory_proto::op::{Message, Query, ResponseCode};
use hickory_proto::rr::{Name, RecordType};
use hostdns_common::{AppConfig, GroupKind, RuleGroup};
use hostdns_core::{AppPaths, AppState, LoadOverrides};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WORKERS: usize = 8;
const DURATION: Duration = Duration::from_secs(2);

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

fn build_query(domain: &str, id: u16) -> Vec<u8> {
    let mut req = Message::new();
    req.set_id(id);
    req.set_recursion_desired(true);
    req.add_query(Query::query(
        Name::from_ascii(format!("{domain}.")).unwrap(),
        RecordType::A,
    ));
    req.to_vec().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "performance test: run with --ignored --nocapture"]
async fn high_qps_sustains_5000_qps_with_bounded_logs() {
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
    let mut cfg = AppConfig::default();
    cfg.dns_port = dns_port;
    cfg.diag_http_port = diag_port;
    cfg.auto_start = false;
    // 127.0.0.1 is blacklisted so passthrough fails fast with SERVFAIL.
    // 127.0.0.1 位于黑名单，透传快速返回 SERVFAIL，避免压测触网。
    cfg.upstreams = vec!["127.0.0.1".parse().unwrap()];
    cfg.public_fallback = vec![];
    cfg.rate_limit_qps = 100_000;
    cfg.groups = vec![RuleGroup {
        id: "env".into(),
        name: "压测环境".into(),
        kind: GroupKind::Environment,
        enabled: true,
        content: "10.0.0.1 api.dev.com\n10.0.0.2 *.dev.com\n".into(),
    }];
    cfg.active_env_group = Some("env".into());
    state.apply_config(cfg).await.unwrap();
    state.start_service().await.unwrap();

    let hit_pkt = Arc::new(build_query("api.dev.com", 0x1111));
    let wildcard_pkt = Arc::new(build_query("foo.dev.com", 0x2222));
    let pass_pkt = Arc::new(build_query("miss.example.com", 0x3333));

    let start = Instant::now();
    let mut handles = Vec::with_capacity(WORKERS);
    for worker in 0..WORKERS {
        let hit = Arc::clone(&hit_pkt);
        let wildcard = Arc::clone(&wildcard_pkt);
        let pass = Arc::clone(&pass_pkt);
        handles.push(tokio::spawn(async move {
            let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            socket.connect(("127.0.0.1", dns_port)).await.unwrap();
            let mut buf = [0u8; 512];
            let mut sent = 0u64;
            let mut ok = 0u64;
            let mut failures = 0u64;
            let deadline = Instant::now() + DURATION;
            let mut seq = worker as u64 * 1_000_000;
            while Instant::now() < deadline {
                seq += 1;
                let pkt = if seq % 10 == 0 {
                    &*pass
                } else if seq % 2 == 0 {
                    &*hit
                } else {
                    &*wildcard
                };
                socket.send(pkt).await.unwrap();
                sent += 1;
                match tokio::time::timeout(Duration::from_millis(500), socket.recv(&mut buf)).await
                {
                    Ok(Ok(n)) => match Message::from_vec(&buf[..n]) {
                        Ok(resp) => {
                            let rcode = resp.response_code();
                            if rcode == ResponseCode::NoError || rcode == ResponseCode::ServFail {
                                ok += 1;
                            } else {
                                failures += 1;
                            }
                        }
                        Err(_) => failures += 1,
                    },
                    _ => failures += 1,
                }
            }
            (sent, ok, failures)
        }));
    }
    let mut sent = 0u64;
    let mut ok = 0u64;
    let mut failures = 0u64;
    for handle in handles {
        let (s, o, f) = handle.await.unwrap();
        sent += s;
        ok += o;
        failures += f;
    }
    let elapsed = start.elapsed();
    let qps = sent as f64 / elapsed.as_secs_f64();
    eprintln!(
        "load test: sent={sent} ok={ok} failures={failures} elapsed={:.2}s qps={:.0}",
        elapsed.as_secs_f64(),
        qps
    );
    assert_eq!(failures, 0, "all queries must receive valid responses");
    assert_eq!(ok, sent);
    assert!(qps >= 5000.0, "expected >= 5000 QPS, got {qps:.0}");

    // Logs stay bounded and dropped counts are consistent. / 日志有界且丢包计数一致。
    let recent = state.logs.recent();
    assert!(recent.len() <= 10_000);
    let snapshot = state.snapshot();
    assert_eq!(snapshot.dropped_logs, state.logs.dropped());
    let metrics = state.metrics.snapshot(
        hostdns_core::observability::now_ms(),
        state.logs.dropped(),
    );
    assert_eq!(metrics.total_queries, sent);
    assert!(metrics.hits > sent / 2, "expected mostly rule hits");
    assert!(metrics.blocked <= 1, "no queries should be blocked");
    state.stop_service();
}
