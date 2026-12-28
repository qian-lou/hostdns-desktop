//! Observability pipeline: lock-bounded metrics, device tracking, and the
//! non-blocking log path (bounded MPSC -> ring buffer -> micro-batch broadcast).
//! 可观测性管道：指标、设备统计与非阻塞日志路径（有界 MPSC -> 环形缓冲 -> 微批广播）。

use hostdns_common::{
    ClientProbe, CoreEvent, DeviceInfo, LogBatch, LogRecord, MetricsSnapshot, DEVICE_ACTIVE_WINDOW_MS,
    LOG_BATCH_SIZE, LOG_CHANNEL_CAPACITY, LOG_FLUSH_INTERVAL_MS, LOG_RING_CAPACITY,
};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc};
use tokio::time::{interval, Duration, MissedTickBehavior};

use crate::acl::canonical_ip;

/// Current wall clock in milliseconds since UNIX epoch. / 当前 Unix 毫秒时间戳。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Event broadcast capacity per subscriber. / 每个订阅者的事件广播容量。
pub const EVENT_CHANNEL_CAPACITY: usize = 1024;
/// Devices older than this are pruned from memory. / 超过该时长未见的设备会被清理。
const DEVICE_RETENTION_MS: u64 = 60 * 60 * 1000;
/// Most connecting devices remembered at once. / 最多同时记录的接入中设备数。
const MAX_PROBES: usize = 256;

#[derive(Debug)]
struct MetricsInner {
    total_queries: u64,
    hits: u64,
    blocked: u64,
    upstream_queries: u64,
    /// Recent per-second query buckets (sec, count), at most 4 entries.
    /// 最近按秒聚合的查询桶（秒, 次数），最多保留 4 个。
    buckets: VecDeque<(u64, u64)>,
    devices: HashMap<IpAddr, DeviceInfo>,
    probes: HashMap<IpAddr, ClientProbe>,
}

fn probe_last_ms(probe: &ClientProbe) -> u64 {
    let times = [probe.page_ms, probe.dns_ok_ms, probe.blocked_ms];
    times.into_iter().flatten().max().unwrap_or(0)
}

/// Query and device metrics tracker. / 查询与设备指标追踪器。
#[derive(Debug)]
pub struct MetricsTracker {
    inner: Mutex<MetricsInner>,
}

impl Default for MetricsTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsTracker {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(MetricsInner {
                total_queries: 0,
                hits: 0,
                blocked: 0,
                upstream_queries: 0,
                buckets: VecDeque::with_capacity(4),
                devices: HashMap::with_capacity(16),
                probes: HashMap::new(),
            }),
        }
    }

    /// Record one processed query. / 记录一次已处理查询。
    ///
    /// Time: O(1) amortized. Space: O(1) per device. / 均摊时间复杂度 O(1)。
    pub fn record(
        &self,
        source: IpAddr,
        domain: &str,
        ts_ms: u64,
        hit: bool,
        upstream: bool,
        blocked: bool,
    ) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner.total_queries = inner.total_queries.saturating_add(1);
        if hit {
            inner.hits = inner.hits.saturating_add(1);
        }
        if upstream {
            inner.upstream_queries = inner.upstream_queries.saturating_add(1);
        }
        if blocked {
            inner.blocked = inner.blocked.saturating_add(1);
            return;
        }
        let sec = ts_ms / 1000;
        match inner.buckets.back_mut() {
            Some((bucket_sec, count)) if *bucket_sec == sec => {
                *count = count.saturating_add(1);
            }
            _ => {
                inner.buckets.push_back((sec, 1));
                while inner.buckets.len() > 4 {
                    inner.buckets.pop_front();
                }
            }
        }
        let device = inner.devices.entry(source).or_insert_with(|| DeviceInfo {
            ip: source,
            query_count: 0,
            first_seen_ms: ts_ms,
            last_seen_ms: ts_ms,
            last_domain: None,
        });
        device.query_count = device.query_count.saturating_add(1);
        device.last_seen_ms = ts_ms;
        device.last_domain = Some(domain.to_string());
        if inner.devices.len() > 1024 {
            let cutoff = ts_ms.saturating_sub(DEVICE_RETENTION_MS);
            inner.devices.retain(|_, d| d.last_seen_ms >= cutoff);
        }
    }

    fn update_probe(&self, source: IpAddr, ts_ms: u64, update: impl FnOnce(&mut ClientProbe)) {
        let source = canonical_ip(source);
        if source.is_loopback() {
            return;
        }
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        let cutoff = ts_ms.saturating_sub(DEVICE_RETENTION_MS);
        inner.probes.retain(|_, probe| probe_last_ms(probe) >= cutoff);
        if inner.probes.len() >= MAX_PROBES && !inner.probes.contains_key(&source) {
            return;
        }
        update(inner.probes.entry(source).or_insert(ClientProbe {
            ip: source,
            page_ms: None,
            dns_ok_ms: None,
            blocked_ms: None,
        }));
    }

    /// Note a visit to the check page. / 记录一次诊断页访问。
    pub fn note_page(&self, source: IpAddr, ts_ms: u64, through_dns: bool) {
        self.update_probe(source, ts_ms, |probe| {
            probe.page_ms = Some(ts_ms);
            // Access was granted, so an earlier rejection no longer applies.
            // 已允许访问，此前的拒绝记录不再有效。
            probe.blocked_ms = None;
            if through_dns {
                probe.dns_ok_ms = Some(ts_ms);
            }
        });
    }

    /// Note a device rejected by access control. / 记录被访问控制拒绝的设备。
    pub fn note_blocked(&self, source: IpAddr, ts_ms: u64) {
        self.update_probe(source, ts_ms, |probe| probe.blocked_ms = Some(ts_ms));
    }

    /// Connecting devices, most recent first. / 接入中的设备，最近的在前。
    pub fn probes(&self) -> Vec<ClientProbe> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        let mut list: Vec<ClientProbe> = inner.probes.values().cloned().collect();
        list.sort_by_key(|probe| std::cmp::Reverse(probe_last_ms(probe)));
        list
    }

    fn qps_at(inner: &MetricsInner, now_ms_value: u64) -> f64 {
        let now_sec = now_ms_value / 1000;
        let sum: u64 = inner
            .buckets
            .iter()
            .filter(|(sec, _)| *sec == now_sec || *sec + 1 == now_sec)
            .map(|(_, count)| *count)
            .sum();
        sum as f64 / 2.0
    }

    /// Snapshot metrics at the given time. / 在指定时间生成指标快照。
    pub fn snapshot(&self, now_ms_value: u64, dropped_logs: u64) -> MetricsSnapshot {
        let Ok(mut inner) = self.inner.lock() else {
            return MetricsSnapshot::default();
        };
        let cutoff = now_ms_value.saturating_sub(DEVICE_ACTIVE_WINDOW_MS);
        let retention = now_ms_value.saturating_sub(DEVICE_RETENTION_MS);
        inner.devices.retain(|_, d| d.last_seen_ms >= retention);
        let active_devices = inner
            .devices
            .values()
            .filter(|d| d.last_seen_ms >= cutoff)
            .count();
        let hit_rate = if inner.total_queries == 0 {
            0.0
        } else {
            inner.hits as f64 / inner.total_queries as f64
        };
        MetricsSnapshot {
            qps: Self::qps_at(&inner, now_ms_value),
            total_queries: inner.total_queries,
            hits: inner.hits,
            hit_rate,
            blocked: inner.blocked,
            upstream_queries: inner.upstream_queries,
            dropped_logs,
            active_devices,
        }
    }

    /// Devices sorted by most recently seen first. / 按最近活跃时间倒序返回设备。
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        let mut list: Vec<DeviceInfo> = inner.devices.values().cloned().collect();
        list.sort_by(|a, b| b.last_seen_ms.cmp(&a.last_seen_ms).then(a.ip.cmp(&b.ip)));
        list
    }

    pub fn active_device_count(&self, now_ms_value: u64) -> usize {
        let Ok(inner) = self.inner.lock() else {
            return 0;
        };
        let cutoff = now_ms_value.saturating_sub(DEVICE_ACTIVE_WINDOW_MS);
        inner
            .devices
            .values()
            .filter(|d| d.last_seen_ms >= cutoff)
            .count()
    }
}

/// Non-blocking logging pipeline shared with the DNS hot path.
/// DNS 热路径共享的非阻塞日志管道。
pub struct LogPipeline {
    tx: mpsc::Sender<LogRecord>,
    ring: Arc<Mutex<VecDeque<LogRecord>>>,
    dropped: Arc<AtomicU64>,
    events: broadcast::Sender<CoreEvent>,
    stream_enabled: Arc<AtomicBool>,
    next_id: AtomicU64,
}

impl LogPipeline {
    pub fn spawn() -> Arc<Self> {
        Self::spawn_with_capacity(LOG_CHANNEL_CAPACITY)
    }

    pub(crate) fn spawn_with_capacity(capacity: usize) -> Arc<Self> {
        let (tx, mut rx) = mpsc::channel::<LogRecord>(capacity.max(1));
        let (events, _) = broadcast::channel::<CoreEvent>(EVENT_CHANNEL_CAPACITY);
        let ring = Arc::new(Mutex::new(VecDeque::with_capacity(LOG_RING_CAPACITY)));
        let dropped = Arc::new(AtomicU64::new(0));
        let stream_enabled = Arc::new(AtomicBool::new(true));
        let pipeline = Arc::new(Self {
            tx,
            ring: ring.clone(),
            dropped: dropped.clone(),
            events: events.clone(),
            stream_enabled: stream_enabled.clone(),
            next_id: AtomicU64::new(0),
        });

        tokio::spawn(async move {
            let mut ticker = interval(Duration::from_millis(LOG_FLUSH_INTERVAL_MS));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut batch: Vec<LogRecord> = Vec::with_capacity(LOG_BATCH_SIZE);
            loop {
                tokio::select! {
                    maybe = rx.recv() => {
                        match maybe {
                            Some(record) => {
                                batch.push(record);
                                if batch.len() >= LOG_BATCH_SIZE {
                                    flush_batch(&ring, &events, &stream_enabled, &dropped, &mut batch);
                                }
                            }
                            None => break,
                        }
                    }
                    _ = ticker.tick() => {
                        if !batch.is_empty() {
                            flush_batch(&ring, &events, &stream_enabled, &dropped, &mut batch);
                        }
                    }
                }
            }
            if !batch.is_empty() {
                flush_batch(&ring, &events, &stream_enabled, &dropped, &mut batch);
            }
        });
        pipeline
    }

    /// Hot-path log call: never blocks; drops and counts when the channel is full.
    /// 热路径日志调用：永不阻塞；通道满时丢弃并计数。
    ///
    /// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
    pub fn try_log(&self, record: LogRecord) {
        if self.tx.try_send(record).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed).saturating_add(1)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn recent(&self) -> Vec<LogRecord> {
        match self.ring.lock() {
            Ok(ring) => ring.iter().cloned().collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn clear(&self) {
        if let Ok(mut ring) = self.ring.lock() {
            ring.clear();
        }
    }

    pub fn set_stream_enabled(&self, enabled: bool) {
        self.stream_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn stream_enabled(&self) -> bool {
        self.stream_enabled.load(Ordering::Relaxed)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.events.subscribe()
    }

    pub fn events_sender(&self) -> broadcast::Sender<CoreEvent> {
        self.events.clone()
    }
}

fn flush_batch(
    ring: &Mutex<VecDeque<LogRecord>>,
    events: &broadcast::Sender<CoreEvent>,
    stream_enabled: &AtomicBool,
    dropped: &AtomicU64,
    batch: &mut Vec<LogRecord>,
) {
    if batch.is_empty() {
        return;
    }
    if let Ok(mut ring) = ring.lock() {
        for record in batch.iter() {
            if ring.len() >= LOG_RING_CAPACITY {
                ring.pop_front();
            }
            ring.push_back(record.clone());
        }
    }
    if stream_enabled.load(Ordering::Relaxed) {
        let payload = LogBatch {
            records: std::mem::take(batch),
            dropped: dropped.load(Ordering::Relaxed),
        };
        let _ = events.send(CoreEvent::LogBatch(payload));
    } else {
        batch.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hostdns_common::LogAction;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn metrics_track_qps_hit_rate_and_devices() {
        let tracker = MetricsTracker::new();
        let t0 = 1_700_000_000_000u64;
        // 3 queries from phone in second 0: 2 hits, 1 upstream.
        tracker.record(ip("192.168.1.50"), "a.dev.com", t0, true, false, false);
        tracker.record(ip("192.168.1.50"), "b.dev.com", t0 + 10, true, false, false);
        tracker.record(ip("192.168.1.50"), "c.com", t0 + 20, false, true, false);
        // 1 blocked query from a public IP should not count as a device.
        tracker.record(ip("8.8.8.8"), "d.com", t0 + 30, false, false, true);

        let snap = tracker.snapshot(t0 + 500, 7);
        assert_eq!(snap.total_queries, 4);
        assert_eq!(snap.hits, 2);
        assert!((snap.hit_rate - 0.5).abs() < f64::EPSILON);
        assert_eq!(snap.blocked, 1);
        assert_eq!(snap.upstream_queries, 1);
        assert_eq!(snap.dropped_logs, 7);
        assert_eq!(snap.active_devices, 1);
        assert!((snap.qps - 1.5).abs() < 1e-9);
        assert_eq!(tracker.devices().len(), 1);
        assert_eq!(tracker.devices()[0].ip, ip("192.168.1.50"));
        assert_eq!(tracker.devices()[0].query_count, 3);
        assert_eq!(tracker.devices()[0].last_domain.as_deref(), Some("c.com"));
    }

    #[test]
    fn devices_become_inactive_after_window() {
        let tracker = MetricsTracker::new();
        let t0 = 1_700_000_000_000u64;
        tracker.record(ip("192.168.1.50"), "a.dev.com", t0, true, false, false);
        assert_eq!(tracker.active_device_count(t0 + 1_000), 1);
        assert_eq!(
            tracker.active_device_count(t0 + DEVICE_ACTIVE_WINDOW_MS + 1),
            0
        );
    }

    fn sample_record(id: u64) -> LogRecord {
        LogRecord {
            id,
            ts_ms: 1,
            source: ip("192.168.1.50"),
            protocol: "UDP".into(),
            domain: "api.dev.com".into(),
            qtype: "A".into(),
            action: LogAction::Rule,
            hit: true,
            group: Some("开发环境".into()),
            detail: "api.dev.com".into(),
            result: vec!["10.0.0.1".into()],
            rcode: "NOERROR".into(),
            elapsed_us: 42,
        }
    }

    #[tokio::test]
    async fn pipeline_batches_records_and_keeps_ring_buffer() {
        let pipeline = LogPipeline::spawn();
        let mut rx = pipeline.subscribe();
        for i in 0..3 {
            pipeline.try_log(sample_record(i));
        }
        let event = tokio::time::timeout(Duration::from_millis(500), rx.recv())
            .await
            .expect("batch event")
            .unwrap();
        match event {
            CoreEvent::LogBatch(batch) => {
                assert_eq!(batch.records.len(), 3);
                assert_eq!(batch.dropped, 0);
            }
            other => panic!("unexpected event {other:?}"),
        }
        assert_eq!(pipeline.recent().len(), 3);
        pipeline.clear();
        assert!(pipeline.recent().is_empty());
    }

    #[tokio::test]
    async fn pipeline_drops_when_channel_is_full() {
        let pipeline = LogPipeline::spawn_with_capacity(1);
        // Collector task has not been polled yet: first send fills the channel.
        pipeline.try_log(sample_record(1));
        pipeline.try_log(sample_record(2));
        pipeline.try_log(sample_record(3));
        assert_eq!(pipeline.dropped(), 2);
    }

    #[tokio::test]
    async fn paused_stream_still_records_into_ring() {
        let pipeline = LogPipeline::spawn();
        let mut rx = pipeline.subscribe();
        pipeline.set_stream_enabled(false);
        pipeline.try_log(sample_record(1));
        // No event should be emitted while paused.
        let result = tokio::time::timeout(Duration::from_millis(150), rx.recv()).await;
        assert!(result.is_err());
        assert_eq!(pipeline.recent().len(), 1);
    }
}
