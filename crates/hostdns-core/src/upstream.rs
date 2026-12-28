//! Layered upstream forwarding with split DNS, loop prevention and circuit limits.
//! 分层上游转发：支持 Split DNS、防环路黑名单、超时与并发熔断。

use arc_swap::ArcSwap;
use futures_util::stream::{FuturesUnordered, StreamExt};
use hickory_proto::op::{Message, MessageType, ResponseCode};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::Semaphore;
use tokio::time::timeout_at;

use crate::acl::canonical_ip;
use hostdns_common::AppConfig;

/// Suffixes reserved for private use, plus reverse lookups of private addresses.
/// Public resolvers cannot answer them; asking would only reveal internal names.
/// 私有用途后缀与私有地址的反向查询；公共 DNS 无法解析，查询只会暴露内部名称。
const PRIVATE_SUFFIXES: [&str; 13] = [
    "internal",
    "local",
    "lan",
    "corp",
    "home",
    "intranet",
    "private",
    "localdomain",
    "test",
    "home.arpa",
    "10.in-addr.arpa",
    "168.192.in-addr.arpa",
    "254.169.in-addr.arpa",
];

fn has_suffix(domain: &str, suffix: &str) -> bool {
    domain
        .strip_suffix(suffix)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// Whether a name must stay away from public DNS. / 域名是否不允许发往公共 DNS。
fn is_internal_name(domain: &str, internal: &[String]) -> bool {
    if domain.is_empty() {
        return false;
    }
    !domain.contains('.')
        || PRIVATE_SUFFIXES.iter().any(|suffix| has_suffix(domain, suffix))
        || (16..32).any(|octet| has_suffix(domain, &format!("{octet}.172.in-addr.arpa")))
        || internal.iter().any(|suffix| has_suffix(domain, suffix))
}

/// Normalize a suffix for conditional forwarder matching. / 规范化条件转发后缀。
pub fn normalize_suffix(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let lower = lower.strip_prefix("*.").unwrap_or(&lower);
    lower.trim_matches('.').to_string()
}

/// Immutable forwarding plan derived from config and the DHCP snapshot.
/// 由配置与 DHCP 快照派生的不可变转发计划。
#[derive(Debug, Clone, Default)]
pub struct UpstreamPlan {
    pub primary: Vec<IpAddr>,
    pub fallback: Vec<IpAddr>,
    pub conditional: HashMap<String, Vec<IpAddr>>,
    /// Suffixes never sent to `fallback`. / 不发往 `fallback` 的后缀。
    pub internal: Vec<String>,
    pub race: bool,
    pub timeout_ms: u64,
}

impl UpstreamPlan {
    pub fn from_config(config: &AppConfig, dhcp_dns: &[IpAddr]) -> Self {
        let primary = if config.upstreams.is_empty() {
            dhcp_dns.to_vec()
        } else {
            config.upstreams.clone()
        };
        let mut conditional: HashMap<String, Vec<IpAddr>> = HashMap::new();
        let (internal, forwarders) = config.effective_dns_routing();
        for forwarder in &forwarders {
            let suffix = normalize_suffix(&forwarder.suffix);
            if suffix.is_empty() || forwarder.upstreams.is_empty() {
                continue;
            }
            // The user's own forwarders come first and win. / 个人设置在前且优先。
            conditional
                .entry(suffix)
                .or_insert_with(|| forwarder.upstreams.clone());
        }
        Self {
            primary,
            fallback: config.public_fallback.clone(),
            conditional,
            internal,
            race: config.race_upstreams,
            timeout_ms: config.upstream_timeout_ms.max(1),
        }
    }
}

/// Runtime resolver settings swapped atomically. / 原子切换的解析器运行时设置。
#[derive(Debug, Clone)]
pub struct ResolverSettings {
    pub plan: UpstreamPlan,
    /// All local interface IPs + bound listener IPs, used for loop prevention.
    /// 本机全部网卡 IP 与监听 IP，用于防环路。
    pub local_ips: HashSet<IpAddr>,
    pub max_inflight: usize,
}

impl ResolverSettings {
    pub fn from_config(
        config: &AppConfig,
        dhcp_dns: &[IpAddr],
        local_ips: impl IntoIterator<Item = IpAddr>,
    ) -> Self {
        Self {
            plan: UpstreamPlan::from_config(config, dhcp_dns),
            local_ips: local_ips
                .into_iter()
                .map(canonical_ip)
                .collect::<HashSet<_>>(),
            max_inflight: config.max_inflight_upstreams.max(1),
        }
    }
}

/// Loop-prevention blacklist: loopback, unspecified and every local interface IP.
/// 防环路黑名单：回环、未指定地址以及本机全部网卡 IP。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn is_blacklisted(ip: IpAddr, local_ips: &HashSet<IpAddr>) -> bool {
    let canonical = canonical_ip(ip);
    match canonical {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified() || local_ips.contains(&canonical),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || local_ips.contains(&canonical)
                || v6
                    .to_ipv4_mapped()
                    .map(|v4| v4.is_loopback() || v4.is_unspecified() || local_ips.contains(&IpAddr::V4(v4)))
                    .unwrap_or(false)
        }
    }
}

/// Filter and deduplicate upstreams through the loop-prevention blacklist.
/// 通过防环路黑名单过滤并去重上游列表。
///
/// Time: O(U) Space: O(U). / 时间复杂度 O(U)，空间复杂度 O(U)。
pub fn filter_upstreams(candidates: &[IpAddr], local_ips: &HashSet<IpAddr>) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::with_capacity(candidates.len());
    for ip in candidates {
        let canonical = canonical_ip(*ip);
        if is_blacklisted(canonical, local_ips) {
            continue;
        }
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    out
}

/// Forwarding failure. / 上游转发失败。
#[derive(Debug, Clone, thiserror::Error)]
pub enum ForwardError {
    #[error("没有可用的上游 DNS（均被防环路黑名单过滤）")]
    NoUpstreams,
    #[error("内网域名不会发往公共 DNS，而当前没有可用的公司 DNS")]
    InternalOnly,
    #[error("全部上游解析失败: {0}")]
    AllFailed(String),
}

/// Successful forwarded response and the upstream that served it.
/// 成功转发的响应及其上游地址。
#[derive(Debug, Clone)]
pub struct ForwardOutcome {
    pub response: Message,
    pub upstream: SocketAddr,
}

/// Choose candidate upstreams (with port 53) for a query name.
/// 为查询名选择候选上游（端口 53）。
///
/// Time: O(L + C) Space: O(C). / 时间复杂度 O(L + C)，空间复杂度 O(C)。
pub fn plan_candidates(
    domain: &str,
    settings: &ResolverSettings,
) -> Result<(Vec<SocketAddr>, bool), ForwardError> {
    let normalized = domain.trim_end_matches('.').to_ascii_lowercase();
    let plan = &settings.plan;
    if !plan.conditional.is_empty() && !normalized.is_empty() {
        let labels: Vec<&str> = normalized.split('.').collect();
        let mut best: Option<&Vec<IpAddr>> = None;
        let mut suffix = String::new();
        for label in labels.iter().rev() {
            if suffix.is_empty() {
                suffix.push_str(label);
            } else {
                let next = format!("{label}.{suffix}");
                suffix = next;
            }
            if let Some(upstreams) = plan.conditional.get(&suffix) {
                best = Some(upstreams);
            }
        }
        if let Some(upstreams) = best {
            let filtered = filter_upstreams(upstreams, &settings.local_ips);
            if filtered.is_empty() {
                return Err(ForwardError::NoUpstreams);
            }
            let addrs = filtered
                .into_iter()
                .map(|ip| SocketAddr::new(ip, 53))
                .collect();
            return Ok((addrs, plan.race));
        }
    }
    let mut chain: Vec<IpAddr> = Vec::new();
    let internal = is_internal_name(&normalized, &plan.internal);
    let fallback: &[IpAddr] = if internal { &[] } else { &plan.fallback };
    for ip in plan.primary.iter().chain(fallback) {
        let canonical = canonical_ip(*ip);
        if is_blacklisted(canonical, &settings.local_ips) {
            continue;
        }
        if !chain.contains(&canonical) {
            chain.push(canonical);
        }
    }
    if chain.is_empty() {
        return Err(if internal && !plan.fallback.is_empty() {
            ForwardError::InternalOnly
        } else {
            ForwardError::NoUpstreams
        });
    }
    let addrs = chain
        .into_iter()
        .map(|ip| SocketAddr::new(ip, 53))
        .collect();
    Ok((addrs, plan.race))
}

/// Consecutive unreachable results before an upstream is considered down.
/// 连续多少次不可达后判定上游故障。
const FAILURE_THRESHOLD: u32 = 2;
/// How long a failed upstream is tried last. / 故障上游被排到最后尝试的时长。
const FAILURE_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Debug, Default, Clone, Copy)]
struct UpstreamHealth {
    failures: u32,
    down_until: Option<Instant>,
}

/// Failure of one upstream query. / 单个上游查询失败。
#[derive(Debug)]
struct QueryError {
    message: String,
    /// False for local causes such as in-flight saturation. / 本地原因（如并发已满）为 false。
    unreachable: bool,
}

/// Async upstream resolver with bounded in-flight requests. / 带并发上限的异步上游解析器。
pub struct UpstreamResolver {
    settings: ArcSwap<ResolverSettings>,
    semaphore: ArcSwap<Semaphore>,
    health: Mutex<HashMap<SocketAddr, UpstreamHealth>>,
}

impl UpstreamResolver {
    pub fn new(settings: ResolverSettings) -> Self {
        let permits = settings.max_inflight.max(1);
        Self {
            settings: ArcSwap::from_pointee(settings),
            semaphore: ArcSwap::from_pointee(Semaphore::new(permits)),
            health: Mutex::new(HashMap::new()),
        }
    }

    /// Try upstreams that recently failed last, keeping the configured order otherwise.
    /// They are never skipped, so resolution still works when all of them are down.
    /// 近期故障的上游排到最后，其余保持配置顺序；不会跳过任何上游。
    fn order_by_health(&self, mut candidates: Vec<SocketAddr>) -> Vec<SocketAddr> {
        if let Ok(health) = self.health.lock() {
            let now = Instant::now();
            candidates.sort_by_key(|upstream| {
                health
                    .get(upstream)
                    .and_then(|state| state.down_until)
                    .is_some_and(|until| until > now)
            });
        }
        candidates
    }

    fn record_health(&self, upstream: SocketAddr, reachable: bool) {
        let Ok(mut health) = self.health.lock() else {
            return;
        };
        if reachable {
            health.remove(&upstream);
            return;
        }
        let state = health.entry(upstream).or_default();
        state.failures += 1;
        if state.failures >= FAILURE_THRESHOLD {
            state.down_until = Some(Instant::now() + FAILURE_COOLDOWN);
        }
    }

    pub fn update(&self, settings: ResolverSettings) {
        let permits = settings.max_inflight.max(1);
        // Keep the semaphore when unchanged so in-flight requests stay counted.
        // 上限未变时保留信号量，使在途请求仍被计数。
        if self.settings.load().max_inflight.max(1) != permits {
            self.semaphore.store(Arc::new(Semaphore::new(permits)));
        }
        self.settings.store(Arc::new(settings));
        // Network or upstream settings may have changed: judge every upstream afresh.
        // 网络或上游设置可能已变化，重新评估所有上游。
        if let Ok(mut health) = self.health.lock() {
            health.clear();
        }
    }

    pub fn settings(&self) -> Arc<ResolverSettings> {
        self.settings.load_full()
    }

    /// Resolve a query through the configured plan. / 按配置计划转发查询。
    pub async fn resolve(&self, req: &Message) -> Result<ForwardOutcome, ForwardError> {
        let settings = self.settings.load_full();
        let domain = req
            .queries()
            .first()
            .map(|q| q.name().to_ascii())
            .unwrap_or_default();
        let (candidates, race) = plan_candidates(&domain, &settings)?;
        let timeout_ms = settings.plan.timeout_ms;
        self.resolve_candidates(req, candidates, race, timeout_ms)
            .await
    }

    /// Query explicit candidate endpoints (used by tests and conditional paths).
    /// 查询显式候选端点（供测试与条件转发路径使用）。
    pub async fn resolve_candidates(
        &self,
        req: &Message,
        candidates: Vec<SocketAddr>,
        race: bool,
        timeout_ms: u64,
    ) -> Result<ForwardOutcome, ForwardError> {
        if candidates.is_empty() {
            return Err(ForwardError::NoUpstreams);
        }
        let semaphore = self.semaphore.load_full();
        let timeout_dur = Duration::from_millis(timeout_ms.max(1));
        if race && candidates.len() > 1 {
            self.race(req, candidates, timeout_dur, semaphore).await
        } else {
            self.ladder(req, candidates, timeout_dur, semaphore).await
        }
    }

    async fn ladder(
        &self,
        req: &Message,
        candidates: Vec<SocketAddr>,
        timeout_dur: Duration,
        semaphore: Arc<Semaphore>,
    ) -> Result<ForwardOutcome, ForwardError> {
        let mut errors: Vec<String> = Vec::new();
        for upstream in self.order_by_health(candidates) {
            match query_one(upstream, req, timeout_dur, semaphore.clone()).await {
                Ok(response) => {
                    self.record_health(upstream, true);
                    let rcode = response.response_code();
                    if rcode == ResponseCode::ServFail || rcode == ResponseCode::Refused {
                        errors.push(format!("{upstream} 返回 {rcode}"));
                        continue;
                    }
                    return Ok(ForwardOutcome { response, upstream });
                }
                Err(err) => {
                    if err.unreachable {
                        self.record_health(upstream, false);
                    }
                    errors.push(format!("{upstream}: {}", err.message));
                }
            }
        }
        Err(ForwardError::AllFailed(errors.join("; ")))
    }

    async fn race(
        &self,
        req: &Message,
        candidates: Vec<SocketAddr>,
        timeout_dur: Duration,
        semaphore: Arc<Semaphore>,
    ) -> Result<ForwardOutcome, ForwardError> {
        let mut pending = FuturesUnordered::new();
        for upstream in candidates {
            let req = req.clone();
            let semaphore = semaphore.clone();
            pending.push(async move {
                let result = query_one(upstream, &req, timeout_dur, semaphore).await;
                (upstream, result)
            });
        }
        let mut first_nxdomain: Option<ForwardOutcome> = None;
        let mut all_nxdomain = true;
        let mut errors: Vec<String> = Vec::new();
        while let Some((upstream, result)) = pending.next().await {
            match result {
                Ok(response) => {
                    let rcode = response.response_code();
                    if rcode == ResponseCode::ServFail || rcode == ResponseCode::Refused {
                        errors.push(format!("{upstream} 返回 {rcode}"));
                        all_nxdomain = false;
                    } else if rcode == ResponseCode::NXDomain {
                        if first_nxdomain.is_none() {
                            first_nxdomain = Some(ForwardOutcome { response, upstream });
                        }
                    } else {
                        return Ok(ForwardOutcome { response, upstream });
                    }
                }
                Err(err) => {
                    errors.push(format!("{upstream}: {}", err.message));
                    all_nxdomain = false;
                }
            }
        }
        if all_nxdomain {
            if let Some(outcome) = first_nxdomain {
                return Ok(outcome);
            }
        }
        Err(ForwardError::AllFailed(errors.join("; ")))
    }
}

/// Send a single query to one upstream over UDP, retrying over TCP when truncated.
/// 向单个上游发送 UDP 查询，响应被截断时回退 TCP 重试。
///
/// Time: O(1) network round trips, bounded by `timeout_dur`. / 受超时约束的固定轮次网络往返。
async fn query_one(
    upstream: SocketAddr,
    req: &Message,
    timeout_dur: Duration,
    semaphore: Arc<Semaphore>,
) -> Result<Message, QueryError> {
    let local_error = |message: String| QueryError {
        message,
        unreachable: false,
    };
    let mut query = req.clone();
    query.set_id(rand::random::<u16>());
    query.set_message_type(MessageType::Query);
    query.set_truncated(false);
    let bytes = query
        .to_vec()
        .map_err(|e| local_error(format!("编码查询失败: {e}")))?;
    let query_id = query.id();

    let deadline = tokio::time::Instant::now() + timeout_dur;
    let _permit = match timeout_at(deadline, semaphore.acquire()).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(_)) => return Err(local_error("上游并发信号量已关闭".to_string())),
        Err(_) => return Err(local_error("等待上游并发名额超时".to_string())),
    };
    let work = async {
        let response = query_udp(upstream, &bytes, query_id).await?;
        if response.truncated() {
            query_tcp(upstream, &bytes, query_id).await
        } else {
            Ok(response)
        }
    };
    let result = match timeout_at(deadline, work).await {
        Ok(result) => result,
        Err(_) => Err(format!("请求超时 ({}ms)", timeout_dur.as_millis())),
    };
    result.map_err(|message| QueryError {
        message,
        unreachable: true,
    })
}

async fn query_udp(upstream: SocketAddr, bytes: &[u8], query_id: u16) -> Result<Message, String> {
    let bind_addr = if upstream.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind_addr)
        .await
        .map_err(|e| format!("绑定临时 UDP 套接字失败: {e}"))?;
    socket
        .connect(upstream)
        .await
        .map_err(|e| format!("连接上游失败: {e}"))?;
    socket
        .send(bytes)
        .await
        .map_err(|e| format!("发送查询失败: {e}"))?;
    let mut buf = vec![0u8; 4096];
    loop {
        let n = socket
            .recv(&mut buf)
            .await
            .map_err(|e| format!("接收响应失败: {e}"))?;
        let msg = Message::from_vec(&buf[..n]).map_err(|e| format!("解析上游响应失败: {e}"))?;
        if msg.id() == query_id && msg.message_type() == MessageType::Response {
            return Ok(msg);
        }
    }
}

async fn query_tcp(upstream: SocketAddr, bytes: &[u8], query_id: u16) -> Result<Message, String> {
    let mut stream = TcpStream::connect(upstream)
        .await
        .map_err(|e| format!("TCP 连接上游失败: {e}"))?;
    let len = u16::try_from(bytes.len()).map_err(|_| "查询报文过长".to_string())?;
    let mut framed = Vec::with_capacity(bytes.len() + 2);
    framed.extend_from_slice(&len.to_be_bytes());
    framed.extend_from_slice(bytes);
    stream
        .write_all(&framed)
        .await
        .map_err(|e| format!("TCP 发送查询失败: {e}"))?;
    let mut len_buf = [0u8; 2];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| format!("TCP 读取响应长度失败: {e}"))?;
    let resp_len = usize::from(u16::from_be_bytes(len_buf));
    let mut resp_buf = vec![0u8; resp_len];
    stream
        .read_exact(&mut resp_buf)
        .await
        .map_err(|e| format!("TCP 读取响应失败: {e}"))?;
    let msg = Message::from_vec(&resp_buf).map_err(|e| format!("解析 TCP 响应失败: {e}"))?;
    if msg.id() != query_id {
        return Err("TCP 响应 ID 不匹配".to_string());
    }
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hickory_proto::op::Query;
    use hickory_proto::rr::rdata::A;
    use hickory_proto::rr::{Name, RData, Record, RecordType};

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn test_request(domain: &str) -> Message {
        let mut req = Message::new();
        req.set_id(0x4242);
        req.add_query(Query::query(
            Name::from_ascii(format!("{domain}.")).unwrap(),
            RecordType::A,
        ));
        req
    }

    /// Mock upstream: replies with the configured rcode and A record 1.2.3.4.
    /// 模拟上游：按配置的 rcode 应答，并附带 A 记录 1.2.3.4。
    async fn spawn_mock_upstream(rcode: ResponseCode, delay_ms: u64) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf).await else {
                    break;
                };
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                let Ok(req) = Message::from_vec(&buf[..n]) else {
                    continue;
                };
                let mut resp = crate::matrix::base_response(&req, rcode, false);
                if rcode == ResponseCode::NoError {
                    if let Some(q) = req.queries().first() {
                        resp.add_answer(Record::from_rdata(
                            q.name().clone(),
                            60,
                            RData::A(A("1.2.3.4".parse().unwrap())),
                        ));
                    }
                }
                if let Ok(bytes) = resp.to_vec() {
                    let _ = socket.send_to(&bytes, peer).await;
                }
            }
        });
        addr
    }

    fn settings_with(plan: UpstreamPlan, local_ips: Vec<IpAddr>) -> ResolverSettings {
        ResolverSettings {
            plan,
            local_ips: local_ips.into_iter().map(canonical_ip).collect(),
            max_inflight: 1024,
        }
    }

    #[test]
    fn blacklist_blocks_loopback_unspecified_and_local_ips() {
        let local: HashSet<IpAddr> = [ip("192.168.1.10"), ip("10.0.0.5")].into_iter().collect();
        assert!(is_blacklisted(ip("127.0.0.1"), &local));
        assert!(is_blacklisted(ip("127.8.8.8"), &local));
        assert!(is_blacklisted(ip("::1"), &local));
        assert!(is_blacklisted(ip("0.0.0.0"), &local));
        assert!(is_blacklisted(ip("192.168.1.10"), &local));
        assert!(is_blacklisted(ip("10.0.0.5"), &local));
        assert!(!is_blacklisted(ip("223.5.5.5"), &local));
        assert!(!is_blacklisted(ip("10.0.0.2"), &local));
    }

    #[test]
    fn filter_upstreams_dedupes_and_drops_blacklisted() {
        let local: HashSet<IpAddr> = [ip("192.168.1.10")].into_iter().collect();
        let candidates = vec![
            ip("127.0.0.1"),
            ip("192.168.1.10"),
            ip("10.0.0.2"),
            ip("10.0.0.2"),
            ip("223.5.5.5"),
        ];
        assert_eq!(
            filter_upstreams(&candidates, &local),
            vec![ip("10.0.0.2"), ip("223.5.5.5")]
        );
    }

    #[test]
    fn conditional_forwarder_uses_longest_suffix() {
        let mut plan = UpstreamPlan {
            primary: vec![ip("10.0.0.2")],
            fallback: vec![ip("223.5.5.5")],
            ..UpstreamPlan::default()
        };
        plan.conditional
            .insert("corp.internal".into(), vec![ip("10.0.0.9")]);
        plan.conditional
            .insert("dev.corp.internal".into(), vec![ip("10.0.0.10")]);
        let settings = settings_with(plan, vec![ip("192.168.1.10")]);

        let (cands, _) = plan_candidates("api.corp.internal", &settings).unwrap();
        assert_eq!(cands, vec![SocketAddr::new(ip("10.0.0.9"), 53)]);
        let (cands, _) = plan_candidates("api.dev.corp.internal", &settings).unwrap();
        assert_eq!(cands, vec![SocketAddr::new(ip("10.0.0.10"), 53)]);
        // Root suffix itself also matches.
        let (cands, _) = plan_candidates("corp.internal", &settings).unwrap();
        assert_eq!(cands, vec![SocketAddr::new(ip("10.0.0.9"), 53)]);
        // Non-matching domain uses primary + fallback ladder.
        let (cands, _) = plan_candidates("example.com", &settings).unwrap();
        assert_eq!(
            cands,
            vec![
                SocketAddr::new(ip("10.0.0.2"), 53),
                SocketAddr::new(ip("223.5.5.5"), 53)
            ]
        );
        // Suffix must align on label boundary.
        let (cands, _) = plan_candidates("evilcorp.internal", &settings).unwrap();
        assert_eq!(cands[0], SocketAddr::new(ip("10.0.0.2"), 53));
    }

    #[test]
    fn internal_names_never_reach_public_dns() {
        let company = SocketAddr::new(ip("10.0.0.2"), 53);
        let plan = UpstreamPlan {
            primary: vec![ip("10.0.0.2")],
            fallback: vec![ip("223.5.5.5")],
            internal: vec!["corp.example.com".into()],
            ..UpstreamPlan::default()
        };
        let settings = settings_with(plan, vec![]);
        for name in [
            "wiki",
            "git.internal",
            "a.corp.example.com.",
            "corp.example.com",
            "5.1.10.in-addr.arpa",
            "5.1.20.172.in-addr.arpa",
        ] {
            let (cands, _) = plan_candidates(name, &settings).unwrap();
            assert_eq!(cands, vec![company], "{name}");
        }
        for name in ["example.com", "evilcorp.example.com", "8.8.8.8.in-addr.arpa"] {
            assert_eq!(plan_candidates(name, &settings).unwrap().0.len(), 2, "{name}");
        }

        let offline = UpstreamPlan {
            fallback: vec![ip("223.5.5.5")],
            ..UpstreamPlan::default()
        };
        assert!(matches!(
            plan_candidates("git.internal", &settings_with(offline, vec![])),
            Err(ForwardError::InternalOnly)
        ));
    }

    #[test]
    fn personal_forwarder_wins_over_the_team() {
        let config: AppConfig = serde_json::from_value(serde_json::json!({
            "conditionalForwarders": [{"suffix": "corp.com", "upstreams": ["10.0.0.9"]}],
            "subscriptions": [{
                "id": "s1", "name": "团队", "url": "https://example.com/hosts",
                "content": "#! forward corp.com 10.0.0.1\n#! forward dev.com 10.0.0.2\n#! internal in.com\n",
            }],
        }))
        .unwrap();
        let plan = UpstreamPlan::from_config(&config, &[]);
        assert_eq!(plan.conditional["corp.com"], vec![ip("10.0.0.9")]);
        assert_eq!(plan.conditional["dev.com"], vec![ip("10.0.0.2")]);
        assert_eq!(plan.internal, vec!["in.com"]);
    }

    #[test]
    fn conditional_forwarder_all_blacklisted_returns_no_upstreams() {
        let mut plan = UpstreamPlan::default();
        plan.conditional
            .insert("corp.internal".into(), vec![ip("127.0.0.1")]);
        let settings = settings_with(plan, vec![]);
        assert!(matches!(
            plan_candidates("a.corp.internal", &settings),
            Err(ForwardError::NoUpstreams)
        ));
    }

    #[tokio::test]
    async fn ladder_falls_back_on_servfail_and_timeout() {
        let bad = spawn_mock_upstream(ResponseCode::ServFail, 0).await;
        let slow = spawn_mock_upstream(ResponseCode::NoError, 500).await;
        let good = spawn_mock_upstream(ResponseCode::NoError, 0).await;
        let resolver = UpstreamResolver::new(settings_with(UpstreamPlan::default(), vec![]));
        let req = test_request("api.dev.com");
        let outcome = resolver
            .resolve_candidates(&req, vec![bad, slow, good], false, 150)
            .await
            .unwrap();
        assert_eq!(outcome.upstream, good);
        assert_eq!(outcome.response.response_code(), ResponseCode::NoError);
        assert_eq!(outcome.response.answers().len(), 1);
    }

    #[tokio::test]
    async fn unreachable_upstream_is_tried_last_until_settings_change() {
        let dead = spawn_mock_upstream(ResponseCode::NoError, 5_000).await;
        let good = spawn_mock_upstream(ResponseCode::NoError, 0).await;
        let resolver = UpstreamResolver::new(settings_with(UpstreamPlan::default(), vec![]));
        let req = test_request("api.dev.com");
        let order = vec![dead, good];
        assert_eq!(resolver.order_by_health(order.clone()), order);
        for _ in 0..FAILURE_THRESHOLD {
            resolver
                .resolve_candidates(&req, order.clone(), false, 80)
                .await
                .unwrap();
        }
        assert_eq!(resolver.order_by_health(order.clone()), vec![good, dead]);
        resolver.update(settings_with(UpstreamPlan::default(), vec![]));
        assert_eq!(resolver.order_by_health(order.clone()), order);
    }

    #[tokio::test]
    async fn race_filters_servfail_and_returns_first_good() {
        let servfail = spawn_mock_upstream(ResponseCode::ServFail, 0).await;
        let slow_good = spawn_mock_upstream(ResponseCode::NoError, 200).await;
        let good = spawn_mock_upstream(ResponseCode::NoError, 10).await;
        let resolver = UpstreamResolver::new(settings_with(UpstreamPlan::default(), vec![]));
        let req = test_request("api.dev.com");
        let outcome = resolver
            .resolve_candidates(&req, vec![servfail, slow_good, good], true, 1000)
            .await
            .unwrap();
        assert_eq!(outcome.upstream, good);
        assert_eq!(outcome.response.response_code(), ResponseCode::NoError);
    }

    #[tokio::test]
    async fn race_returns_nxdomain_only_when_all_are_nxdomain() {
        let nx1 = spawn_mock_upstream(ResponseCode::NXDomain, 0).await;
        let nx2 = spawn_mock_upstream(ResponseCode::NXDomain, 5).await;
        let resolver = UpstreamResolver::new(settings_with(UpstreamPlan::default(), vec![]));
        let req = test_request("missing.dev.com");
        let outcome = resolver
            .resolve_candidates(&req, vec![nx1, nx2], true, 1000)
            .await
            .unwrap();
        assert_eq!(outcome.response.response_code(), ResponseCode::NXDomain);

        // NXDOMAIN + SERVFAIL is not "all NXDOMAIN".
        let nx3 = spawn_mock_upstream(ResponseCode::NXDomain, 0).await;
        let sf = spawn_mock_upstream(ResponseCode::ServFail, 0).await;
        let err = resolver
            .resolve_candidates(&req, vec![nx3, sf], true, 1000)
            .await;
        assert!(err.is_err());
    }

    #[tokio::test]
    async fn semaphore_bounds_inflight_requests() {
        let slow = spawn_mock_upstream(ResponseCode::NoError, 80).await;
        let mut settings = settings_with(UpstreamPlan::default(), vec![]);
        settings.max_inflight = 1;
        let resolver = Arc::new(UpstreamResolver::new(settings));
        let req = test_request("api.dev.com");
        // With a 60ms timeout and 80ms upstream latency, serialized requests fail.
        let results = futures_util::future::join_all((0..2).map(|_| {
            let resolver = resolver.clone();
            let req = req.clone();
            async move { resolver.resolve_candidates(&req, vec![slow], false, 60).await }
        }))
        .await;
        assert!(results.iter().all(|r| r.is_err()));
    }
}
