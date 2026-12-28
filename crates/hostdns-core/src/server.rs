//! DNS server runtime: per-interface binding, UDP/TCP handling and port conflict diagnosis.
//! DNS 服务运行时：按网卡精准绑定、UDP/TCP 处理与端口冲突诊断。

use arc_swap::ArcSwap;
use hickory_proto::op::{Message, MessageType, OpCode, Query, ResponseCode};
use hickory_proto::rr::rdata::CNAME;
use hickory_proto::rr::{Name, RData, Record, RecordType};
use hostdns_common::{AppConfig, LogAction, LogRecord, PortConflict, MAX_CNAME_DEPTH};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

use crate::acl::{canonical_ip, is_source_allowed, RateLimiter};
use crate::engine::{IpList, RuleMatch, SharedRuleEngine};
use crate::matrix::{
    answer_from_rule, answer_from_rule_with_name, base_response, build_error,
    encode_for_transport, RuleAnswer,
};
use crate::observability::{now_ms, LogPipeline, MetricsTracker};
use crate::upstream::UpstreamResolver;

/// Built-in diagnostic domains (`.internal` primary, `.test` fallback).
/// 内置诊断域名（`.internal` 为主，`.test` 备用）。
pub const DIAG_DOMAINS: [&str; 2] = ["check.hostdns.internal", "check.hostdns.test"];

/// Whether `name` (lowercase, no trailing dot) is a check domain or below one. The
/// check page uses random subdomains to get past lookups cached by the phone.
/// 是否为诊断域名或其子域名（小写、无末尾点）；诊断页用随机子域名绕过手机的解析缓存。
pub fn is_diag_domain(name: &str) -> bool {
    DIAG_DOMAINS.iter().any(|domain| {
        name.strip_suffix(domain)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

/// In a rule, a loopback address means this computer. Sent unchanged to another
/// device it would point that device at itself, so use this computer's LAN address.
/// Returns whether anything was replaced.
/// 规则中的回环地址指本机；原样发给其他设备会让它访问自己，因此换成本机局域网地址。
/// 同时返回是否发生替换。
fn ips_for_source(
    ips: &IpList,
    domain: &str,
    source: IpAddr,
    host_ips: &[IpAddr],
) -> (IpList, bool) {
    let is_localhost = domain == "localhost" || domain.ends_with(".localhost");
    if canonical_ip(source).is_loopback()
        || is_localhost
        || host_ips.is_empty()
        || !ips.iter().any(|ip| ip.is_loopback())
    {
        return (ips.clone(), false);
    }
    let mut out = IpList::new();
    for ip in ips {
        // Without an address of the same family the answer becomes NODATA.
        // 没有同类型的本机地址时返回 NODATA。
        let replacement = if ip.is_loopback() {
            host_ips.iter().find(|host| host.is_ipv4() == ip.is_ipv4())
        } else {
            Some(ip)
        };
        if let Some(ip) = replacement {
            if !out.contains(ip) {
                out.push(*ip);
            }
        }
    }
    (out, true)
}

const LOOPBACK_NOTE: &str = "（回环地址已换成本机局域网地址）";

/// TCP idle timeout per connection. / TCP 连接空闲超时。
const TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Runtime settings that can change without rebinding listeners.
/// 无需重新绑定监听即可生效的运行时设置。
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub ttl_seconds: u32,
    pub acl_enabled: bool,
    pub paired_only: bool,
    pub paired_devices: Vec<IpAddr>,
}

impl From<&AppConfig> for RuntimeConfig {
    fn from(config: &AppConfig) -> Self {
        Self {
            ttl_seconds: config.ttl_seconds,
            acl_enabled: config.acl_enabled,
            paired_only: config.paired_only,
            paired_devices: config.paired_devices.clone(),
        }
    }
}

/// Shared DNS request handling runtime. / 共享的 DNS 请求处理运行时。
pub struct DnsRuntime {
    pub engine: SharedRuleEngine,
    pub upstream: Arc<UpstreamResolver>,
    pub limiter: Arc<RateLimiter>,
    pub metrics: Arc<MetricsTracker>,
    pub logs: Arc<LogPipeline>,
    pub runtime_config: Arc<ArcSwap<RuntimeConfig>>,
    /// Host IPs returned for `check.hostdns.internal`. / 诊断域名返回的宿主 IP。
    pub diag_ips: Arc<ArcSwap<Vec<IpAddr>>>,
}

/// Compute the listener IPs: selected LAN IP + optional loopback (never 0.0.0.0).
/// 计算监听 IP：选定局域网 IP + 可选回环地址（绝不绑定 0.0.0.0）。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn resolve_bind_ips(
    config: &AppConfig,
    selected_lan_ip: Option<IpAddr>,
) -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = Vec::with_capacity(2);
    if let Some(lan) = selected_lan_ip {
        ips.push(lan);
    }
    if config.bind_loopback || ips.is_empty() {
        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        if !ips.contains(&loopback) {
            ips.push(loopback);
        }
    }
    ips
}

/// Answer one DNS request. Returns encoded response bytes, or `None` to drop.
/// 处理单个 DNS 请求，返回编码后的响应字节；`None` 表示丢弃。
///
/// Time: O(L) for rule lookups, plus at most one upstream round trip.
/// Space: O(packet size). / 规则匹配 O(L)，其余为报文大小与至多一次上游往返。
pub async fn handle_query(
    runtime: &DnsRuntime,
    raw: &[u8],
    source: IpAddr,
    protocol: &str,
    is_tcp: bool,
) -> Option<Vec<u8>> {
    let started = Instant::now();
    let ts_ms = now_ms();
    let req = Message::from_vec(raw).ok()?;
    if req.message_type() != MessageType::Query || req.op_code() != OpCode::Query {
        return None;
    }
    let Some(query) = req.queries().first().cloned() else {
        let resp = build_error(&req, ResponseCode::FormErr);
        return encode_for_transport(&req, &resp, is_tcp).ok();
    };
    let qname = query
        .name()
        .to_ascii()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let qtype = query.query_type();
    let qtype_str = qtype.to_string();
    let cfg = runtime.runtime_config.load_full();
    let elapsed_us = || started.elapsed().as_micros() as u64;

    // 1. Source ACL: drop silently. / 来源 ACL：静默丢弃。
    if !is_source_allowed(source, cfg.acl_enabled, cfg.paired_only, &cfg.paired_devices) {
        runtime.metrics.note_blocked(source, ts_ms);
        runtime
            .metrics
            .record(source, &qname, ts_ms, false, false, true);
        runtime.logs.try_log(LogRecord {
            id: runtime.logs.next_id(),
            ts_ms,
            source,
            protocol: protocol.to_string(),
            domain: qname,
            qtype: qtype_str,
            action: LogAction::Blocked,
            hit: false,
            group: None,
            detail: "来源 IP 未通过 ACL".to_string(),
            result: Vec::new(),
            rcode: "DROP".to_string(),
            elapsed_us: elapsed_us(),
        });
        return None;
    }

    // 2. Per-source token bucket rate limit: reply REFUSED. / 单源限流：返回 REFUSED。
    if !runtime.limiter.try_acquire(source) {
        runtime
            .metrics
            .record(source, &qname, ts_ms, false, false, true);
        let resp = build_error(&req, ResponseCode::Refused);
        let bytes = encode_for_transport(&req, &resp, is_tcp).ok();
        runtime.logs.try_log(LogRecord {
            id: runtime.logs.next_id(),
            ts_ms,
            source,
            protocol: protocol.to_string(),
            domain: qname,
            qtype: qtype_str,
            action: LogAction::Blocked,
            hit: false,
            group: None,
            detail: "超出单源限流".to_string(),
            result: Vec::new(),
            rcode: "REFUSED".to_string(),
            elapsed_us: elapsed_us(),
        });
        return bytes;
    }

    // 3. Local answer: built-in diagnostic domain first, then rule snapshot.
    //    本地应答：先处理内置诊断域名，再查规则快照。
    let mut hit = false;
    let mut upstream_used = false;
    let mut action = LogAction::Rule;
    let mut group: Option<String> = None;
    let mut detail = String::new();
    let mut result: Vec<String> = Vec::new();
    let mut response: Option<Message> = None;

    if is_diag_domain(&qname) {
        let ips: Vec<IpAddr> = if canonical_ip(source).is_loopback() {
            vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
        } else {
            let host_ips = runtime.diag_ips.load_full();
            if host_ips.is_empty() {
                vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
            } else {
                host_ips.as_ref().clone()
            }
        };
        match answer_from_rule(&req, &ips, cfg.ttl_seconds) {
            RuleAnswer::Response(resp) => {
                hit = true;
                group = Some("内置诊断".to_string());
                detail = qname.clone();
                result = extract_answer_values(&resp);
                if result.is_empty() {
                    result.push("NODATA".to_string());
                }
                response = Some(*resp);
            }
            RuleAnswer::Passthrough => {}
        }
    } else {
        match try_local_resolution(runtime, &req, &qname, cfg.ttl_seconds, source).await {
            LocalAttempt::NotMatched => {}
            LocalAttempt::Passthrough { detail: passthrough_detail } => {
                detail = passthrough_detail;
            }
            LocalAttempt::Answered {
                response: local_response,
                hit: local_hit,
                group: local_group,
                detail: local_detail,
                upstream_used: local_upstream,
            } => {
                hit = local_hit;
                group = local_group;
                detail = local_detail;
                upstream_used = local_upstream;
                action = LogAction::Rule;
                result = extract_answer_values(&local_response);
                if result.is_empty() {
                    result.push("NODATA".to_string());
                }
                response = Some(local_response);
            }
            LocalAttempt::Failed {
                response: failed_response,
                message,
            } => {
                action = LogAction::Error;
                detail = message;
                response = Some(failed_response);
            }
        }
    }

    // 4. Upstream forwarding when no local response was produced.
    //    无本地应答时转发上游。
    if response.is_none() {
        match runtime.upstream.resolve(&req).await {
            Ok(outcome) => {
                let mut forwarded = outcome.response;
                forwarded.set_id(req.id());
                forwarded.set_message_type(MessageType::Response);
                action = LogAction::Upstream;
                upstream_used = true;
                if detail.is_empty() {
                    detail = format!("上游 {}", outcome.upstream.ip());
                } else {
                    detail = format!("{} → 上游 {}", detail, outcome.upstream.ip());
                }
                result = extract_answer_values(&forwarded);
                response = Some(forwarded);
            }
            Err(err) => {
                action = LogAction::Error;
                detail = err.to_string();
                response = Some(build_error(&req, ResponseCode::ServFail));
            }
        }
    }

    let response = response?;
    let rcode = response.response_code().to_string();
    let bytes = encode_for_transport(&req, &response, is_tcp).ok()?;

    // 5. Metrics + non-blocking log emit. / 指标统计与非阻塞日志写入。
    runtime
        .metrics
        .record(source, &qname, ts_ms, hit, upstream_used, false);
    runtime.logs.try_log(LogRecord {
        id: runtime.logs.next_id(),
        ts_ms,
        source,
        protocol: protocol.to_string(),
        domain: qname,
        qtype: qtype_str,
        action,
        hit,
        group,
        detail,
        result,
        rcode,
        elapsed_us: elapsed_us(),
    });
    Some(bytes)
}

enum LocalAttempt {
    NotMatched,
    Passthrough {
        detail: String,
    },
    Answered {
        response: Message,
        hit: bool,
        group: Option<String>,
        detail: String,
        upstream_used: bool,
    },
    Failed {
        response: Message,
        message: String,
    },
}

/// Resolve a query against local rules, following CNAME chains with a hard
/// recursion depth limit and cycle detection.
/// 使用本地规则解析查询；CNAME 链带最大递归深度与循环引用保护。
///
/// Time: O((L + R) * D) with D <= 8 hops, plus at most one upstream round trip.
/// Space: O(D * packet size). / 时间复杂度 O((L + R) * D)，D ≤ 8，至多一次上游往返。
async fn try_local_resolution(
    runtime: &DnsRuntime,
    req: &Message,
    qname: &str,
    ttl: u32,
    source: IpAddr,
) -> LocalAttempt {
    let snapshot = runtime.engine.load();
    let Some(first) = snapshot.lookup_for_source(qname, Some(source)) else {
        return LocalAttempt::NotMatched;
    };

    // Non-CNAME rule: apply the RRType matrix directly. / 非 CNAME 规则：直接应用矩阵。
    let Some(first_target) = first.cname.clone() else {
        let (ips, replaced) = ips_for_source(&first.ips, qname, source, &runtime.diag_ips.load());
        let note = if replaced { LOOPBACK_NOTE } else { "" };
        return match answer_from_rule(req, &ips, ttl) {
            RuleAnswer::Response(resp) => LocalAttempt::Answered {
                response: *resp,
                hit: true,
                group: Some(first.meta.group_name.clone()),
                detail: format!("{}{note}", first.meta.pattern.display()),
                upstream_used: false,
            },
            RuleAnswer::Passthrough => LocalAttempt::Passthrough {
                detail: format!("规则 {} 透传", first.meta.pattern.display()),
            },
        };
    };

    let qtype = req
        .queries()
        .first()
        .map(|query| query.query_type())
        .unwrap_or(RecordType::A);
    let first_group = first.meta.group_name.clone();
    let first_pattern = first.meta.pattern.display();

    // CNAME query returns only the first CNAME record. / CNAME 查询仅返回首条 CNAME。
    if qtype == RecordType::CNAME {
        let Some(target_name) = name_from_domain(&first_target) else {
            return LocalAttempt::Failed {
                response: build_error(req, ResponseCode::ServFail),
                message: format!("CNAME 目标域名无效: {first_target}"),
            };
        };
        let mut resp = base_response(req, ResponseCode::NoError, true);
        let owner = req
            .queries()
            .first()
            .map(|query| query.name().clone())
            .unwrap_or_else(Name::root);
        resp.add_answer(Record::from_rdata(
            owner,
            ttl,
            RData::CNAME(CNAME(target_name)),
        ));
        return LocalAttempt::Answered {
            response: resp,
            hit: true,
            group: Some(first_group),
            detail: format!("{first_pattern} → CNAME {first_target}"),
            upstream_used: false,
        };
    }

    let mut chain_records: Vec<Record> = Vec::new();
    let mut current_name = req
        .queries()
        .first()
        .map(|query| query.name().clone())
        .unwrap_or_else(Name::root);
    let mut current_domain = qname.to_string();
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(current_domain.clone());
    let mut depth = 0usize;

    loop {
        let matched: Option<RuleMatch> = snapshot.lookup_for_source(&current_domain, Some(source));
        match matched {
            Some(RuleMatch {
                cname: Some(next_target),
                meta,
                ..
            }) => {
                if depth >= MAX_CNAME_DEPTH {
                    return LocalAttempt::Failed {
                        response: build_error(req, ResponseCode::ServFail),
                        message: format!(
                            "CNAME 递归深度超过 {MAX_CNAME_DEPTH} 层: {} → {next_target}",
                            meta.pattern.display()
                        ),
                    };
                }
                if !visited.insert(next_target.to_string()) {
                    return LocalAttempt::Failed {
                        response: build_error(req, ResponseCode::ServFail),
                        message: format!("检测到 CNAME 循环引用: {current_domain} → {next_target}"),
                    };
                }
                let Some(target_name) = name_from_domain(&next_target) else {
                    return LocalAttempt::Failed {
                        response: build_error(req, ResponseCode::ServFail),
                        message: format!("CNAME 目标域名无效: {next_target}"),
                    };
                };
                chain_records.push(Record::from_rdata(
                    current_name.clone(),
                    ttl,
                    RData::CNAME(CNAME(target_name.clone())),
                ));
                current_name = target_name;
                current_domain = next_target.to_string();
                depth += 1;
            }
            Some(RuleMatch {
                cname: None,
                ips,
                meta,
                ..
            }) => {
                let (ips, replaced) =
                    ips_for_source(&ips, &current_domain, source, &runtime.diag_ips.load());
                let note = if replaced { LOOPBACK_NOTE } else { "" };
                match answer_from_rule_with_name(req, &current_name, &ips, ttl) {
                    RuleAnswer::Response(resp) => {
                        let mut out = *resp;
                        let existing = out.take_answers();
                        for record in &chain_records {
                            out.add_answer(record.clone());
                        }
                        for record in existing {
                            out.add_answer(record);
                        }
                        return LocalAttempt::Answered {
                            response: out,
                            hit: true,
                            group: Some(first_group),
                            detail: format!(
                                "{first_pattern} → CNAME 链({depth}) → {}{note}",
                                meta.pattern.display()
                            ),
                            upstream_used: false,
                        };
                    }
                    RuleAnswer::Passthrough => {
                        // Target rule matched but qtype passes through (e.g. TXT).
                        // 目标命中但该类型需透传（如 TXT）。
                        return forward_cname_target(
                            runtime,
                            req,
                            &current_name,
                            qtype,
                            &chain_records,
                            first_group,
                            format!("{first_pattern} → CNAME 链({depth})"),
                        )
                        .await;
                    }
                }
            }
            None => {
                // CNAME target has no local rule: resolve it upstream.
                // CNAME 目标无本地规则：向上游解析。
                return forward_cname_target(
                    runtime,
                    req,
                    &current_name,
                    qtype,
                    &chain_records,
                    first_group,
                    format!("{first_pattern} → CNAME 链({depth})"),
                )
                .await;
            }
        }
    }
}

/// Forward a CNAME chain target to upstream and prepend the CNAME records.
/// 将 CNAME 链目标转发上游，并在应答前附加 CNAME 记录。
async fn forward_cname_target(
    runtime: &DnsRuntime,
    req: &Message,
    target_name: &Name,
    qtype: RecordType,
    chain_records: &[Record],
    first_group: String,
    chain_detail: String,
) -> LocalAttempt {
    let mut target_req = req.clone();
    target_req.queries_mut().clear();
    target_req.add_query(Query::query(target_name.clone(), qtype));
    match runtime.upstream.resolve(&target_req).await {
        Ok(outcome) => {
            let mut out = base_response(req, outcome.response.response_code(), false);
            for record in chain_records {
                out.add_answer(record.clone());
            }
            for record in outcome.response.answers() {
                out.add_answer(record.clone());
            }
            for record in outcome.response.name_servers() {
                out.add_name_server(record.clone());
            }
            LocalAttempt::Answered {
                response: out,
                hit: true,
                group: Some(first_group),
                detail: format!("{chain_detail} → 上游 {}", outcome.upstream.ip()),
                upstream_used: true,
            }
        }
        Err(err) => LocalAttempt::Failed {
            response: build_error(req, ResponseCode::ServFail),
            message: format!("CNAME 目标 {target_name} 解析失败: {err}"),
        },
    }
}

fn name_from_domain(domain: &str) -> Option<Name> {
    Name::from_ascii(format!("{domain}.")).ok()
}

fn extract_answer_values(resp: &Message) -> Vec<String> {
    resp.answers()
        .iter()
        .filter_map(|record| record.data().map(|data| match data {
            RData::A(a) => a.0.to_string(),
            RData::AAAA(aaaa) => aaaa.0.to_string(),
            RData::CNAME(cname) => format!("CNAME {}", cname.0),
            other => other.to_string(),
        }))
        .take(8)
        .collect()
}

/// Pause after a receive error so a persistent failure cannot spin the CPU.
/// 接收出错后的短暂停顿，避免持续故障时空转占满 CPU。
const RECEIVE_ERROR_DELAY: Duration = Duration::from_millis(20);

async fn run_udp(runtime: Arc<DnsRuntime>, socket: Arc<UdpSocket>) {
    let mut buf = vec![0u8; 4096];
    loop {
        let (n, peer) = match socket.recv_from(&mut buf).await {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!("UDP 接收失败: {err}");
                tokio::time::sleep(RECEIVE_ERROR_DELAY).await;
                continue;
            }
        };
        let raw = buf[..n].to_vec();
        let runtime = runtime.clone();
        // A weak handle keeps slow in-flight queries from holding the port after stop.
        // 使用弱引用，避免停止后未完成的慢查询继续占用端口。
        let socket = Arc::downgrade(&socket);
        tokio::spawn(async move {
            if let Some(response) =
                handle_query(&runtime, &raw, peer.ip(), "UDP", false).await
            {
                if let Some(socket) = socket.upgrade() {
                    let _ = socket.send_to(&response, peer).await;
                }
            }
        });
    }
}

async fn run_tcp(runtime: Arc<DnsRuntime>, listener: TcpListener) {
    // Dropping the set on stop also closes established connections.
    // 停止时该集合被释放，已建立的连接随之关闭。
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let runtime = runtime.clone();
                    connections.spawn(async move {
                        handle_tcp_connection(runtime, stream, peer.ip()).await;
                    });
                }
                Err(err) => {
                    tracing::warn!("TCP 接收失败: {err}");
                    tokio::time::sleep(RECEIVE_ERROR_DELAY).await;
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn handle_tcp_connection(runtime: Arc<DnsRuntime>, stream: TcpStream, source: IpAddr) {
    let (mut reader, mut writer) = stream.into_split();
    loop {
        let mut len_buf = [0u8; 2];
        match timeout(TCP_IDLE_TIMEOUT, reader.read_exact(&mut len_buf)).await {
            Ok(Ok(_)) => {}
            _ => break,
        }
        let len = usize::from(u16::from_be_bytes(len_buf));
        if len == 0 {
            break;
        }
        let mut raw = vec![0u8; len];
        match timeout(TCP_IDLE_TIMEOUT, reader.read_exact(&mut raw)).await {
            Ok(Ok(_)) => {}
            _ => break,
        }
        if let Some(response) = handle_query(&runtime, &raw, source, "TCP", true).await {
            let Ok(resp_len) = u16::try_from(response.len()) else {
                break;
            };
            let write_result = timeout(TCP_IDLE_TIMEOUT, async {
                writer.write_all(&resp_len.to_be_bytes()).await?;
                writer.write_all(&response).await
            })
            .await;
            if !matches!(write_result, Ok(Ok(()))) {
                break;
            }
        }
    }
}

/// Running DNS listener handles. / 运行中的 DNS 监听句柄。
pub struct RunningDnsService {
    handles: Vec<JoinHandle<()>>,
    pub bind_ips: Vec<IpAddr>,
    pub port: u16,
}

impl RunningDnsService {
    pub fn stop(&self) {
        for handle in &self.handles {
            handle.abort();
        }
    }

    /// Stop and wait until the listeners are dropped so the port can be bound again.
    /// 停止并等待监听释放，使端口可以被重新绑定。
    pub async fn stop_and_wait(self) {
        self.stop();
        for handle in self.handles {
            let _ = handle.await;
        }
    }
}

/// Listener startup failure with conflict diagnosis. / 监听启动失败及冲突诊断。
#[derive(Debug, Clone)]
pub struct StartError {
    pub message: String,
    pub conflicts: Vec<PortConflict>,
    pub permission_denied: bool,
}

/// Attempts to bind a port that a stopping listener may still be releasing.
/// 端口可能仍在被停止中的监听释放时的绑定尝试次数。
const BIND_ATTEMPTS: u32 = 5;
const BIND_RETRY_DELAY: Duration = Duration::from_millis(30);

async fn bind_with_retry<T, F, Fut>(bind: F) -> std::io::Result<T>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<T>>,
{
    let mut attempt = 1;
    loop {
        match bind().await {
            Err(err)
                if err.kind() == std::io::ErrorKind::AddrInUse && attempt < BIND_ATTEMPTS =>
            {
                attempt += 1;
                tokio::time::sleep(BIND_RETRY_DELAY).await;
            }
            result => return result,
        }
    }
}

/// Bind UDP + TCP listeners on every target IP and spawn serving tasks.
/// 在每个目标 IP 上绑定 UDP + TCP 并启动服务任务。
///
/// Time: O(B) bind syscalls. Space: O(B). / 时间复杂度 O(B)，空间复杂度 O(B)。
pub async fn start_dns_listeners(
    runtime: Arc<DnsRuntime>,
    bind_ips: &[IpAddr],
    port: u16,
) -> Result<RunningDnsService, StartError> {
    let mut udp_sockets: Vec<UdpSocket> = Vec::with_capacity(bind_ips.len());
    let mut tcp_listeners: Vec<TcpListener> = Vec::with_capacity(bind_ips.len());
    for ip in bind_ips {
        let addr = SocketAddr::new(*ip, port);
        match bind_with_retry(|| UdpSocket::bind(addr)).await {
            Ok(socket) => udp_sockets.push(socket),
            Err(err) => return Err(bind_error(err, port, "UDP", *ip)),
        }
        match bind_with_retry(|| TcpListener::bind(addr)).await {
            Ok(listener) => tcp_listeners.push(listener),
            Err(err) => return Err(bind_error(err, port, "TCP", *ip)),
        }
    }
    let mut handles = Vec::with_capacity(udp_sockets.len() + tcp_listeners.len());
    for socket in udp_sockets {
        let runtime = runtime.clone();
        handles.push(tokio::spawn(run_udp(runtime, Arc::new(socket))));
    }
    for listener in tcp_listeners {
        let runtime = runtime.clone();
        handles.push(tokio::spawn(run_tcp(runtime, listener)));
    }
    Ok(RunningDnsService {
        handles,
        bind_ips: bind_ips.to_vec(),
        port,
    })
}

fn bind_error(err: std::io::Error, port: u16, protocol: &str, ip: IpAddr) -> StartError {
    let permission_denied = err.kind() == std::io::ErrorKind::PermissionDenied;
    if permission_denied {
        StartError {
            message: format!(
                "无权限绑定 {ip}:{port}（{protocol}）。端口 53 需要管理员权限，可在设置中改用高位端口（如 15353）。"
            ),
            conflicts: Vec::new(),
            permission_denied: true,
        }
    } else if err.kind() == std::io::ErrorKind::AddrInUse {
        let conflicts = diagnose_port_conflict(port, protocol);
        let summary = conflicts
            .first()
            .map(|c| c.message.clone())
            .unwrap_or_else(|| format!("{protocol} 端口 {port} 已被占用"));
        StartError {
            message: format!("绑定 {ip}:{port}（{protocol}）失败：{summary}"),
            conflicts,
            permission_denied: false,
        }
    } else {
        StartError {
            message: format!("绑定 {ip}:{port}（{protocol}）失败: {err}"),
            conflicts: Vec::new(),
            permission_denied: false,
        }
    }
}

/// Diagnose which processes occupy a port using OS tools. / 使用系统工具诊断端口占用进程。
///
/// Time: O(P log P) where P is process count. Space: O(P). / 时间复杂度 O(P log P)，空间复杂度 O(P)。
pub fn diagnose_port_conflict(port: u16, protocol: &str) -> Vec<PortConflict> {
    let owners = query_port_owners(port, protocol);
    let mut conflicts: Vec<PortConflict> = owners
        .into_iter()
        .map(|(pid, name)| PortConflict {
            port,
            protocol: protocol.to_string(),
            pid,
            process_name: name.clone(),
            command: name.clone(),
            message: format!(
                "{protocol} 端口 {port} 被 {} 占用",
                describe_owner(pid, name.as_deref())
            ),
        })
        .collect();
    if conflicts.is_empty() {
        conflicts.push(PortConflict {
            port,
            protocol: protocol.to_string(),
            pid: None,
            process_name: None,
            command: None,
            message: format!(
                "{protocol} 端口 {port} 已被占用（未能识别占用进程，请检查 systemd-resolved / Docker / Clash / 系统热点等）"
            ),
        });
    }
    conflicts
}

fn describe_owner(pid: Option<u32>, name: Option<&str>) -> String {
    match (name, pid) {
        (Some(name), Some(pid)) => format!("{name} (PID {pid})"),
        (None, Some(pid)) => format!("PID {pid}"),
        (Some(name), None) => name.to_string(),
        (None, None) => "未知进程".to_string(),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn query_port_owners(port: u16, protocol: &str) -> Vec<(Option<u32>, Option<String>)> {
    let proto = if protocol.eq_ignore_ascii_case("TCP") {
        "TCP"
    } else {
        "UDP"
    };
    let filter = format!("-i{proto}:{port}");
    let output = match std::process::Command::new("lsof")
        .args(["-nP", "-Fpc", &filter])
        .output()
    {
        Ok(out) => out,
        Err(_) => return Vec::new(),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut owners: Vec<(Option<u32>, Option<String>)> = Vec::new();
    let mut current_pid: Option<u32> = None;
    for line in text.lines() {
        if let Some(pid) = line.strip_prefix('p') {
            current_pid = pid.trim().parse::<u32>().ok();
        } else if let Some(cmd) = line.strip_prefix('c') {
            let name = cmd.trim().to_string();
            if !name.is_empty() {
                owners.push((current_pid, Some(name)));
            }
        }
    }
    owners.sort();
    owners.dedup();
    owners
}

#[cfg(target_os = "windows")]
fn query_port_owners(port: u16, protocol: &str) -> Vec<(Option<u32>, Option<String>)> {
    // GetExtendedUdpTable/GetExtendedTcpTable are wrapped by netstat for simplicity.
    // 为简化跨平台实现，这里通过 netstat -ano 解析占用 PID，再查询进程名。
    let proto_arg = if protocol.eq_ignore_ascii_case("TCP") {
        "TCP"
    } else {
        "UDP"
    };
    let output = match std::process::Command::new("netstat")
        .args(["-ano", "-p", proto_arg])
        .output()
    {
        Ok(out) => out,
        Err(_) => return Vec::new(),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let port_suffix = format!(":{port}");
    let mut owners: Vec<(Option<u32>, Option<String>)> = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let local = cols[1];
        if !local.ends_with(&port_suffix) {
            continue;
        }
        if let Ok(pid) = cols[cols.len() - 1].parse::<u32>() {
            if owners.iter().any(|(p, _)| *p == Some(pid)) {
                continue;
            }
            let name = std::process::Command::new("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
                .output()
                .ok()
                .and_then(|out| {
                    let s = String::from_utf8_lossy(&out.stdout).to_string();
                    s.split(',').next().map(|v| v.trim_matches('"').to_string())
                })
                .filter(|v| !v.is_empty() && !v.contains("INFO"));
            owners.push((Some(pid), name));
        }
    }
    owners
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn query_port_owners(_port: u16, _protocol: &str) -> Vec<(Option<u32>, Option<String>)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_ips_never_include_wildcard() {
        let cfg = AppConfig::default();
        let ips = resolve_bind_ips(&cfg, Some("192.168.1.10".parse().unwrap()));
        assert_eq!(
            ips,
            vec![
                "192.168.1.10".parse::<IpAddr>().unwrap(),
                "127.0.0.1".parse::<IpAddr>().unwrap()
            ]
        );
        assert!(!ips.iter().any(|ip| ip.is_unspecified()));
        let no_lan = resolve_bind_ips(&cfg, None);
        assert_eq!(no_lan, vec!["127.0.0.1".parse::<IpAddr>().unwrap()]);
        let mut cfg_no_loopback = AppConfig::default();
        cfg_no_loopback.bind_loopback = false;
        let ips = resolve_bind_ips(&cfg_no_loopback, Some("10.0.0.2".parse().unwrap()));
        assert_eq!(ips, vec!["10.0.0.2".parse::<IpAddr>().unwrap()]);
    }

    #[test]
    fn diag_domains_are_reserved() {
        assert!(is_diag_domain("check.hostdns.internal"));
        assert!(is_diag_domain("p1.check.hostdns.test"));
        assert!(!is_diag_domain("xcheck.hostdns.internal"));
        assert!(!is_diag_domain("hostdns.internal"));
        assert_eq!(DIAG_DOMAINS.len(), 2);
        assert!(DIAG_DOMAINS.contains(&"check.hostdns.internal"));
        assert!(DIAG_DOMAINS.contains(&"check.hostdns.test"));
    }

    #[test]
    fn loopback_rules_reach_this_computer_from_other_devices() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let host = [ip("192.168.1.10")];
        let phone = ip("192.168.1.50");
        let rule: IpList = [ip("127.0.0.1"), ip("::1"), ip("10.0.0.1")].into_iter().collect();
        let (ips, replaced) = ips_for_source(&rule, "api.dev.com", phone, &host);
        assert!(replaced);
        assert_eq!(ips.as_slice(), &[ip("192.168.1.10"), ip("10.0.0.1")]);
        // This computer keeps using loopback. / 本机继续使用回环地址。
        let (ips, replaced) = ips_for_source(&rule, "api.dev.com", ip("127.0.0.1"), &host);
        assert!(!replaced);
        assert_eq!(ips, rule);
        assert!(!ips_for_source(&rule, "localhost", phone, &host).1);
        assert!(!ips_for_source(&rule, "api.dev.com", phone, &[]).1);
    }
}
