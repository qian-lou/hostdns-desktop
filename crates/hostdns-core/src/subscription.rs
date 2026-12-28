//! Remote read-only hosts subscriptions: HTTPS validation, bounded fetch and diff audit.
//! 远程只读 hosts 订阅：HTTPS 校验、有界拉取与 Diff 审计。

use futures_util::StreamExt;
use hostdns_common::{
    RemoteSubscription, SubscriptionDiff, TeamDocument, MAX_SUBSCRIPTION_BYTES,
};
use std::collections::HashMap;
use std::time::Duration;

/// Result of one subscription HTTP fetch. / 单次订阅 HTTP 拉取结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchOutcome {
    /// New body; `None` means 304 Not Modified. / 新内容；`None` 表示 304 未变更。
    pub content: Option<String>,
    pub etag: Option<String>,
}

/// Maximum redirects followed per fetch. / 单次拉取最多跟随的重定向次数。
const MAX_REDIRECTS: usize = 5;

fn http_allowed() -> bool {
    std::env::var("HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS").is_ok_and(|value| value == "1")
}

/// Follow a bounded number of redirects without ever leaving HTTPS.
/// 有限次跟随重定向，且不允许降级离开 HTTPS。
fn redirect_policy(allow_http: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error("重定向次数过多")
        } else if attempt.url().scheme() != "https" && !allow_http {
            attempt.error("订阅重定向到了非 HTTPS 地址")
        } else {
            attempt.follow()
        }
    })
}

/// Validate a subscription URL. HTTPS is mandatory unless the test-only
/// environment override `HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS=1` is set.
/// 校验订阅 URL；除非设置仅测试用的 `HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS=1`，否则强制 HTTPS。
///
/// Time: O(L) Space: O(1). / 时间复杂度 O(L)，空间复杂度 O(1)。
pub fn validate_subscription_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("订阅 URL 不能为空".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|e| format!("无效的订阅 URL: {e}"))?;
    let allow_http = http_allowed();
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if allow_http => Ok(()),
        "http" => Err("订阅 URL 必须使用 HTTPS".to_string()),
        other => Err(format!("不支持的订阅 URL 协议: {other}")),
    }
}

/// Fetch a subscription body with a hard timeout and a 2 MiB streaming size cap.
/// 在硬超时与 2 MiB 流式大小上限内拉取订阅内容。
///
/// Time: O(B) bytes streamed, B <= 2 MiB. Space: O(B). / 时间复杂度 O(B)，空间复杂度 O(B)。
pub async fn fetch_subscription(
    url: &str,
    token: Option<&str>,
    etag: Option<&str>,
    timeout_ms: u64,
) -> Result<FetchOutcome, String> {
    validate_subscription_url(url)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms.max(1)))
        .redirect(redirect_policy(http_allowed()))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;
    let mut request = client.get(url.trim());
    // Not forwarded when a redirect leaves the host. / 重定向到其他主机时不会携带。
    if let Some(token) = token.map(str::trim).filter(|token| !token.is_empty()) {
        request = request.bearer_auth(token);
    }
    if let Some(etag) = etag {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let response = request
        .send()
        .await
        .map_err(|e| format!("拉取订阅失败: {e}"))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(FetchOutcome {
            content: None,
            etag: etag.map(str::to_string),
        });
    }
    if matches!(status.as_u16(), 401 | 403) {
        return Err(format!(
            "没有访问权限（HTTP {}），请检查访问令牌",
            status.as_u16()
        ));
    }
    if !status.is_success() {
        return Err(format!("订阅服务器返回 HTTP {}", status.as_u16()));
    }
    if let Some(length) = response.content_length() {
        if length > MAX_SUBSCRIPTION_BYTES as u64 {
            return Err(format!(
                "订阅内容超过大小上限 ({MAX_SUBSCRIPTION_BYTES} 字节)"
            ));
        }
    }
    let response_etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let mut body: Vec<u8> = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("读取订阅内容失败: {e}"))?;
        if body.len() + chunk.len() > MAX_SUBSCRIPTION_BYTES {
            return Err(format!(
                "订阅内容超过大小上限 ({MAX_SUBSCRIPTION_BYTES} 字节)"
            ));
        }
        body.extend_from_slice(&chunk);
    }
    let content =
        String::from_utf8(body).map_err(|_| "订阅内容不是有效的 UTF-8 文本".to_string())?;
    Ok(FetchOutcome {
        content: Some(content),
        etag: response_etag,
    })
}

/// Non-empty lines, labelled with the team environment they belong to. Moving a rule
/// to another environment therefore counts as a change.
/// 非空行，并标注所属的团队环境；因此把规则移到另一个环境也算变更。
fn reviewed_lines(text: &str) -> Vec<String> {
    let document = TeamDocument::parse(text);
    text.lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty())
        .map(|(number, line)| match document.environment_at(number) {
            Some(environment) if !line.starts_with("#!") => {
                format!("[{}] {line}", document.environments[environment])
            }
            _ => line.to_string(),
        })
        .collect()
}

fn line_counts(lines: &[String]) -> HashMap<&str, usize> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for line in lines {
        *counts.entry(line.as_str()).or_insert(0) += 1;
    }
    counts
}

/// Compute an ordered line-multiset diff between old and new subscription content.
/// 计算新旧订阅内容的有序行多重集 Diff。
///
/// Time: O(L_old + L_new). Space: O(L_old + L_new). / 时间复杂度 O(L_old + L_new)，空间复杂度 O(L_old + L_new)。
pub fn compute_diff(
    old: &str,
    new: &str,
    first_fetch: bool,
    fetched_at_ms: u64,
) -> SubscriptionDiff {
    let old_lines = reviewed_lines(old);
    let new_lines = reviewed_lines(new);
    let old_counts = line_counts(&old_lines);
    let new_counts = line_counts(&new_lines);

    let mut added = Vec::new();
    let mut seen_new: HashMap<&str, usize> = HashMap::new();
    for line in new_lines.iter().map(String::as_str) {
        let allowed = old_counts.get(line).copied().unwrap_or(0);
        let seen = seen_new.entry(line).or_insert(0);
        if *seen >= allowed {
            added.push(line.to_string());
        }
        *seen += 1;
    }

    let mut removed = Vec::new();
    let mut seen_old: HashMap<&str, usize> = HashMap::new();
    for line in old_lines.iter().map(String::as_str) {
        let allowed = new_counts.get(line).copied().unwrap_or(0);
        let seen = seen_old.entry(line).or_insert(0);
        if *seen >= allowed {
            removed.push(line.to_string());
        }
        *seen += 1;
    }

    SubscriptionDiff {
        first_fetch,
        added,
        removed,
        fetched_at_ms,
    }
}

/// Whether a subscription is due for an automatic refresh. / 订阅是否到达自动刷新时间。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn is_due(subscription: &RemoteSubscription, now_ms: u64) -> bool {
    if !subscription.enabled {
        return false;
    }
    match subscription.last_checked_ms {
        None => true,
        Some(last) => {
            let interval_ms = subscription.interval_secs.saturating_mul(1_000);
            now_ms.saturating_sub(last) >= interval_ms
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn url_validation_requires_https() {
        let _guard = crate::test_env_lock();
        assert!(validate_subscription_url("https://example.com/hosts.txt").is_ok());
        assert!(validate_subscription_url("http://example.com/hosts.txt").is_err());
        assert!(validate_subscription_url("ftp://example.com/hosts.txt").is_err());
        assert!(validate_subscription_url("not a url").is_err());
        assert!(validate_subscription_url("").is_err());
    }

    #[test]
    fn diff_reports_added_and_removed_lines_in_order() {
        let old = "# old\n10.0.0.1 a.test.com\n10.0.0.2 b.test.com\n";
        let new = "# old\n10.0.0.1 a.test.com\n10.0.0.3 c.test.com\n10.0.0.3 c.test.com\n";
        let diff = compute_diff(old, new, false, 42);
        assert!(!diff.first_fetch);
        assert_eq!(diff.added, vec!["10.0.0.3 c.test.com", "10.0.0.3 c.test.com"]);
        assert_eq!(diff.removed, vec!["10.0.0.2 b.test.com"]);
        assert_eq!(diff.fetched_at_ms, 42);
    }

    #[test]
    fn moving_a_rule_to_another_environment_is_a_change() {
        let old = "#! environment 开发\n10.0.0.1 a.com\n#! environment 测试\n";
        let new = "#! environment 开发\n#! environment 测试\n10.0.0.1 a.com\n";
        let diff = compute_diff(old, new, false, 1);
        assert_eq!(diff.added, vec!["[测试] 10.0.0.1 a.com"]);
        assert_eq!(diff.removed, vec!["[开发] 10.0.0.1 a.com"]);
    }

    #[test]
    fn first_fetch_diff_contains_all_lines() {
        let diff = compute_diff("", "10.0.0.1 a.test.com\n# note\n", true, 7);
        assert!(diff.first_fetch);
        assert_eq!(diff.added, vec!["10.0.0.1 a.test.com", "# note"]);
        assert!(diff.removed.is_empty());
    }

    #[test]
    fn due_respects_enabled_and_interval() {
        let mut sub = RemoteSubscription {
            id: "s1".into(),
            name: "team".into(),
            url: "https://example.com/hosts".into(),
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
        };
        assert!(is_due(&sub, 1_000));
        sub.last_checked_ms = Some(10_000);
        assert!(!is_due(&sub, 69_999));
        assert!(is_due(&sub, 70_000));
        sub.enabled = false;
        assert!(!is_due(&sub, 100_000));
    }

    async fn spawn_http_server(
        response: Vec<u8>,
        delay: Option<Duration>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                }
                let _ = socket.write_all(&response).await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{addr}/hosts"), handle)
    }

    #[tokio::test]
    async fn fetch_enforces_size_limit_and_success() {
        let _guard = crate::test_env_lock();
        std::env::set_var("HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS", "1");
        let body = "10.0.0.1 a.test.com\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .into_bytes();
        let (url, handle) = spawn_http_server(response, None).await;
        let outcome = fetch_subscription(&url, None, None, 2_000).await.unwrap();
        assert_eq!(outcome.content.as_deref(), Some(body));
        assert_eq!(outcome.etag.as_deref(), Some("\"v1\""));
        handle.await.unwrap();

        // Oversized body must be rejected. / 超大响应体必须被拒绝。
        let big = "x".repeat(MAX_SUBSCRIPTION_BYTES + 16);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            big.len(),
            big
        )
        .into_bytes();
        let (url, handle) = spawn_http_server(response, None).await;
        let err = fetch_subscription(&url, None, None, 5_000).await.unwrap_err();
        assert!(err.contains("大小上限"), "unexpected error: {err}");
        handle.await.unwrap();

        std::env::remove_var("HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS");
    }

    #[tokio::test]
    async fn fetch_times_out() {
        let _guard = crate::test_env_lock();
        std::env::set_var("HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS", "1");
        let (url, handle) = spawn_http_server(Vec::new(), Some(Duration::from_millis(500))).await;
        let err = fetch_subscription(&url, None, None, 80).await.unwrap_err();
        assert!(err.contains("拉取订阅失败"), "unexpected error: {err}");
        handle.abort();
        std::env::remove_var("HOSTDNS_ALLOW_HTTP_SUBSCRIPTIONS");
    }
}
