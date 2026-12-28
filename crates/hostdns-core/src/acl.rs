//! LAN source ACL and per-source token-bucket rate limiting.
//! 局域网来源 ACL 与单源 IP 令牌桶限流。

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Instant;

/// Canonicalize IPv4-mapped IPv6 addresses to IPv4. / 将 IPv4 映射的 IPv6 地址归一化为 IPv4。
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

/// Private/link-local address check (RFC 1918 + loopback + IPv6 ULA/link-local).
/// 私有/链路本地地址判断（RFC 1918 + 回环 + IPv6 ULA/链路本地）。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn is_private_or_loopback(ip: IpAddr) -> bool {
    match canonical_ip(ip) {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            let seg = v6.segments()[0];
            v6.is_loopback() || (seg & 0xfe00) == 0xfc00 || (seg & 0xffc0) == 0xfe80
        }
    }
}

/// Source IP ACL decision. Loopback is always allowed; with `paired_only`,
/// only loopback and paired devices are allowed.
/// 来源 IP ACL 判定：回环始终放行；开启白名单模式时仅放行回环与已配对设备。
///
/// Time: O(P) where P is paired device count. Space: O(1). / 时间复杂度 O(P)，空间复杂度 O(1)。
pub fn is_source_allowed(
    source: IpAddr,
    acl_enabled: bool,
    paired_only: bool,
    paired_devices: &[IpAddr],
) -> bool {
    if !acl_enabled {
        return true;
    }
    let source = canonical_ip(source);
    if source.is_loopback() {
        return true;
    }
    if paired_only {
        return paired_devices
            .iter()
            .any(|paired| canonical_ip(*paired) == source);
    }
    is_private_or_loopback(source)
}

#[derive(Debug, Clone)]
struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

/// Per-source token bucket limiter. Burst capacity equals one second of rate.
/// 单源令牌桶限流器，突发容量等于一秒速率。
#[derive(Debug)]
pub struct RateLimiter {
    inner: Mutex<RateLimiterInner>,
}

#[derive(Debug)]
struct RateLimiterInner {
    buckets: HashMap<IpAddr, TokenBucket>,
    qps: f64,
    last_cleanup: Instant,
}

impl RateLimiter {
    pub fn new(qps: u32) -> Self {
        Self {
            inner: Mutex::new(RateLimiterInner {
                buckets: HashMap::with_capacity(64),
                qps: f64::from(qps.max(1)),
                last_cleanup: Instant::now(),
            }),
        }
    }

    /// Update the allowed rate (QPS). / 更新限流速率（QPS）。
    pub fn set_rate(&self, qps: u32) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.qps = f64::from(qps.max(1));
        }
    }

    /// Try to consume one token for `source`. / 尝试为 `source` 消费一个令牌。
    ///
    /// Time: O(1) amortized (periodic O(B) cleanup). Space: O(B). / 均摊 O(1)，空间 O(B)。
    pub fn try_acquire(&self, source: IpAddr) -> bool {
        self.try_acquire_at(source, Instant::now())
    }

    /// Deterministic variant for tests. / 供测试使用的确定性版本。
    pub fn try_acquire_at(&self, source: IpAddr, now: Instant) -> bool {
        let source = canonical_ip(source);
        let Ok(mut inner) = self.inner.lock() else {
            return true;
        };
        let rate = inner.qps;
        let burst = rate.max(1.0);
        let bucket = inner
            .buckets
            .entry(source)
            .or_insert_with(|| TokenBucket {
                tokens: burst,
                last_refill: now,
            });
        let elapsed = now.saturating_duration_since(bucket.last_refill).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * rate).min(burst);
        bucket.last_refill = now;
        let allowed = if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        };
        // Periodic cleanup keeps memory bounded under source spoofing.
        // 周期性清理，防止伪造源地址导致内存增长。
        if now.saturating_duration_since(inner.last_cleanup).as_secs() >= 60 {
            inner.last_cleanup = now;
            let idle_cutoff = 60.0;
            inner.buckets.retain(|_, b| {
                now.saturating_duration_since(b.last_refill).as_secs_f64() < idle_cutoff
            });
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn acl_allows_loopback_and_rfc1918_only() {
        assert!(is_source_allowed(ip("127.0.0.1"), true, false, &[]));
        assert!(is_source_allowed(ip("::1"), true, false, &[]));
        assert!(is_source_allowed(ip("10.1.2.3"), true, false, &[]));
        assert!(is_source_allowed(ip("172.16.0.5"), true, false, &[]));
        assert!(is_source_allowed(ip("172.31.255.254"), true, false, &[]));
        assert!(is_source_allowed(ip("192.168.1.20"), true, false, &[]));
        assert!(is_source_allowed(ip("::ffff:192.168.1.20"), true, false, &[]));
        assert!(!is_source_allowed(ip("8.8.8.8"), true, false, &[]));
        assert!(!is_source_allowed(ip("172.32.0.1"), true, false, &[]));
        assert!(!is_source_allowed(ip("2001:4860:4860::8888"), true, false, &[]));
        // ACL disabled allows everything.
        assert!(is_source_allowed(ip("8.8.8.8"), false, false, &[]));
    }

    #[test]
    fn paired_only_restricts_to_whitelist() {
        let paired = vec![ip("192.168.1.50")];
        assert!(is_source_allowed(ip("127.0.0.1"), true, true, &paired));
        assert!(is_source_allowed(ip("192.168.1.50"), true, true, &paired));
        assert!(!is_source_allowed(ip("192.168.1.51"), true, true, &paired));
    }

    #[test]
    fn token_bucket_limits_burst_and_refills() {
        let limiter = RateLimiter::new(2);
        let t0 = Instant::now();
        let src = ip("192.168.1.10");
        assert!(limiter.try_acquire_at(src, t0));
        assert!(limiter.try_acquire_at(src, t0));
        assert!(!limiter.try_acquire_at(src, t0));
        // Other source has its own bucket.
        assert!(limiter.try_acquire_at(ip("192.168.1.11"), t0));
        // After 500ms one token is refilled.
        let t1 = t0 + Duration::from_millis(500);
        assert!(limiter.try_acquire_at(src, t1));
        assert!(!limiter.try_acquire_at(src, t1));
        // After 10s bucket is capped at burst, not overflowing.
        let t2 = t1 + Duration::from_secs(10);
        assert!(limiter.try_acquire_at(src, t2));
        assert!(limiter.try_acquire_at(src, t2));
        assert!(!limiter.try_acquire_at(src, t2));
    }
}
