//! Fault-tolerant hosts syntax parser with wildcard and domain normalization.
//! 支持泛域名与域名规范化的容错 hosts 语法解析器。

use compact_str::CompactString;
use hostdns_common::RuleLineError;
use smallvec::SmallVec;
use std::net::IpAddr;

/// Normalized rule pattern. / 规范化后的规则模式。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RulePattern {
    /// Exact domain, e.g. `api.dev.com`. / 精确域名。
    Exact(CompactString),
    /// Wildcard base suffix, e.g. `*.dev.com` stores `dev.com`. / 泛域名基后缀。
    Wildcard(CompactString),
}

impl RulePattern {
    /// Display form used in logs and conflict messages. / 日志与冲突提示中的展示形式。
    pub fn display(&self) -> String {
        match self {
            RulePattern::Exact(domain) => domain.to_string(),
            RulePattern::Wildcard(suffix) => format!("*.{suffix}"),
        }
    }

    pub fn suffix(&self) -> &str {
        match self {
            RulePattern::Exact(d) | RulePattern::Wildcard(d) => d,
        }
    }
}

/// Rule target: an IP address (A/AAAA rule) or a CNAME target domain.
/// 规则目标：IP 地址（A/AAAA 规则）或 CNAME 目标域名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleTarget {
    Ip(IpAddr),
    Cname(CompactString),
}

/// One parsed rule entry bound to its source line. / 绑定源码行的单条解析规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleEntry {
    /// 1-based line number. / 从 1 开始的行号。
    pub line: usize,
    pub pattern: RulePattern,
    pub target: RuleTarget,
}

impl RuleEntry {
    pub fn ip(&self) -> Option<IpAddr> {
        match &self.target {
            RuleTarget::Ip(ip) => Some(*ip),
            RuleTarget::Cname(_) => None,
        }
    }

    pub fn cname(&self) -> Option<&str> {
        match &self.target {
            RuleTarget::Cname(target) => Some(target.as_str()),
            RuleTarget::Ip(_) => None,
        }
    }
}

/// Result of parsing a hosts document. / hosts 文档解析结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedHosts {
    pub entries: Vec<RuleEntry>,
    pub errors: Vec<RuleLineError>,
}

/// Normalize and validate a domain token (supports leading `*.`).
/// 规范化并校验域名（支持前缀 `*.`）。
///
/// Rules: ASCII lowercase, strip a single trailing root dot, reject empty or
/// overlong labels, reject any `*` except the leading `*.` wildcard prefix.
/// / 规则：转小写、去除单个末尾根点、拒绝空/超长标签、仅允许开头 `*.` 通配符。
///
/// Time: O(D) where D is the token length. Space: O(D). / 时间复杂度 O(D)，空间复杂度 O(D)。
pub fn normalize_domain(raw: &str) -> Result<RulePattern, String> {
    let token = raw.trim();
    if token.is_empty() {
        return Err("域名为空".to_string());
    }
    let lower = token.to_ascii_lowercase();
    let (wildcard, body) = if let Some(rest) = lower.strip_prefix("*.") {
        (true, rest)
    } else {
        (false, lower.as_str())
    };
    if body.contains('*') {
        return Err("通配符仅支持开头的 *. 形式".to_string());
    }
    if body.is_empty() {
        return Err("通配符缺少域名后缀".to_string());
    }
    let body = body.strip_suffix('.').unwrap_or(body);
    if body.is_empty() {
        return Err("域名无效".to_string());
    }
    if body.len() > 253 {
        return Err("域名长度超过 253".to_string());
    }
    if body.starts_with('.') || body.ends_with('.') || body.contains("..") {
        return Err("域名包含空标签".to_string());
    }
    for label in body.split('.') {
        if label.len() > 63 {
            return Err("域名标签长度超过 63".to_string());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("域名标签不能以连字符开头或结尾".to_string());
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(format!("域名包含非法字符: {label}"));
        }
    }
    let body = CompactString::from(body);
    if wildcard {
        Ok(RulePattern::Wildcard(body))
    } else {
        Ok(RulePattern::Exact(body))
    }
}

/// Normalize a DNS query name for lookup (lowercase, strip trailing dot).
/// 规范化 DNS 查询名用于匹配（小写并去除末尾根点）。
///
/// Time: O(L) Space: O(L) / 时间复杂度 O(L)，空间复杂度 O(L)。
pub fn normalize_query_name(name: &str) -> String {
    let trimmed = name.trim().trim_end_matches('.');
    trimmed.to_ascii_lowercase()
}

/// Parse a hosts document line by line; invalid lines are reported and skipped
/// without affecting the remaining valid rules.
/// 按行解析 hosts 文档；错误行仅上报并跳过，不影响其余合法规则。
///
/// Time: O(T) where T is total content length. Space: O(R) entries. / 时间复杂度 O(T)，空间复杂度 O(R)。
pub fn parse_hosts(content: &str) -> ParsedHosts {
    let mut parsed = ParsedHosts::default();
    let mut patterns: SmallVec<[RulePattern; 4]> = SmallVec::new();
    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let code = raw_line.split('#').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        let mut tokens = code.split_whitespace();
        let Some(first_token) = tokens.next() else {
            continue;
        };
        let tokens: SmallVec<[&str; 4]> = tokens.collect();

        // CNAME syntax: `a.test.com CNAME b.prod.com` / CNAME 语法。
        if tokens
            .first()
            .map(|token| token.eq_ignore_ascii_case("cname"))
            .unwrap_or(false)
        {
            let error = parse_cname_line(first_token, &tokens);
            match error {
                Ok((source, target)) => parsed.entries.push(RuleEntry {
                    line: line_no,
                    pattern: RulePattern::Exact(source),
                    target: RuleTarget::Cname(target),
                }),
                Err(message) => parsed.errors.push(RuleLineError {
                    line: line_no,
                    message,
                    raw: raw_line.to_string(),
                }),
            }
            continue;
        }

        let Ok(ip) = first_token.parse::<IpAddr>() else {
            parsed.errors.push(RuleLineError {
                line: line_no,
                message: format!("无效的 IP 地址: {first_token}"),
                raw: raw_line.to_string(),
            });
            continue;
        };
        patterns.clear();
        let mut line_error: Option<String> = None;
        for token in tokens.iter() {
            match normalize_domain(token) {
                Ok(pattern) => patterns.push(pattern),
                Err(msg) => {
                    line_error = Some(format!("{msg}: {token}"));
                    break;
                }
            }
        }
        if let Some(message) = line_error {
            parsed.errors.push(RuleLineError {
                line: line_no,
                message,
                raw: raw_line.to_string(),
            });
            continue;
        }
        if patterns.is_empty() {
            parsed.errors.push(RuleLineError {
                line: line_no,
                message: "缺少域名".to_string(),
                raw: raw_line.to_string(),
            });
            continue;
        }
        for pattern in patterns.iter() {
            parsed.entries.push(RuleEntry {
                line: line_no,
                pattern: pattern.clone(),
                target: RuleTarget::Ip(ip),
            });
        }
    }
    parsed
}

/// Validate a CNAME rule: `source CNAME target` (exactly 3 tokens, exact domains only).
/// 校验 CNAME 规则：`源域名 CNAME 目标域名`（恰好 3 个 token，仅支持精确域名）。
fn parse_cname_line(
    source_token: &str,
    rest: &[&str],
) -> Result<(CompactString, CompactString), String> {
    if rest.len() != 2 {
        return Err("CNAME 规则格式应为: 域名 CNAME 目标域名".to_string());
    }
    let source = match normalize_domain(source_token) {
        Ok(RulePattern::Exact(domain)) => domain,
        Ok(RulePattern::Wildcard(_)) => return Err("CNAME 源域名不支持通配符".to_string()),
        Err(err) => return Err(format!("CNAME 源域名无效: {err}")),
    };
    let target = match normalize_domain(rest[1]) {
        Ok(RulePattern::Exact(domain)) => domain,
        Ok(RulePattern::Wildcard(_)) => return Err("CNAME 目标域名不支持通配符".to_string()),
        Err(err) => return Err(format!("CNAME 目标域名无效: {err}")),
    };
    if source == target {
        return Err("CNAME 不能指向自身".to_string());
    }
    Ok((source, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipv4_ipv6_multi_domain_and_comments() {
        let content = "\
# full comment
127.0.0.1 localhost  # inline comment
::1 localhost ip6-localhost
192.168.1.10 *.Dev.Com. API.dev.com
";
        let parsed = parse_hosts(content);
        assert!(parsed.errors.is_empty(), "errors: {:?}", parsed.errors);
        assert_eq!(parsed.entries.len(), 5);
        assert_eq!(parsed.entries[0].ip(), Some("127.0.0.1".parse::<IpAddr>().unwrap()));
        assert_eq!(parsed.entries[0].line, 2);
        assert_eq!(parsed.entries[1].line, 3);
        assert!(matches!(parsed.entries[1].ip(), Some(IpAddr::V6(_))));
        assert_eq!(
            parsed.entries[3].pattern,
            RulePattern::Wildcard("dev.com".into())
        );
        assert_eq!(
            parsed.entries[4].pattern,
            RulePattern::Exact("api.dev.com".into())
        );
    }

    #[test]
    fn fault_tolerant_reports_bad_lines_and_keeps_good_ones() {
        let content = "\
not-an-ip a.com
1.2.3.4 ok.com
1.2.3.4
1.2.3.4 bad@domain.com
1.2.3.4 a.*.com
5.6.7.8 also-ok.com
";
        let parsed = parse_hosts(content);
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.errors.len(), 4);
        assert_eq!(parsed.errors[0].line, 1);
        assert_eq!(parsed.errors[1].line, 3);
        assert_eq!(parsed.errors[2].line, 4);
        assert_eq!(parsed.errors[3].line, 5);
        assert_eq!(parsed.entries[1].pattern.display(), "also-ok.com");
    }

    #[test]
    fn normalizes_case_and_trailing_dot() {
        let p = normalize_domain("API.Dev.COM.").unwrap();
        assert_eq!(p, RulePattern::Exact("api.dev.com".into()));
        let w = normalize_domain("*.Dev.COM.").unwrap();
        assert_eq!(w, RulePattern::Wildcard("dev.com".into()));
    }

    #[test]
    fn rejects_invalid_domains() {
        assert!(normalize_domain("").is_err());
        assert!(normalize_domain("*").is_err());
        assert!(normalize_domain("a.*.com").is_err());
        assert!(normalize_domain("a..com").is_err());
        assert!(normalize_domain("a.com..").is_err());
        assert!(normalize_domain("-bad.com").is_err());
        assert!(normalize_domain("中文.com").is_err());
        assert!(normalize_domain("a b.com").is_err());
        assert!(normalize_domain(&format!("{}.com", "a".repeat(64))).is_err());
    }

    #[test]
    fn wildcard_dot_after_root_is_rejected() {
        // `*.com.` is valid and normalized; `*.` alone is not.
        assert!(normalize_domain("*.").is_err());
        assert_eq!(
            normalize_domain("*.com.").unwrap(),
            RulePattern::Wildcard("com".into())
        );
    }

    #[test]
    fn parses_cname_rules_case_insensitively() {
        let content = "\
A.Test.COM cname B.Prod.com.
*.wild.com CNAME target.com
a.com CNAME
a.com CNAME b.com extra
a.com CNAME a.com
10.0.0.1 ok.com
";
        let parsed = parse_hosts(content);
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(
            parsed.entries[0].pattern,
            RulePattern::Exact("a.test.com".into())
        );
        assert_eq!(parsed.entries[0].cname(), Some("b.prod.com"));
        assert!(parsed.entries[0].ip().is_none());
        assert_eq!(parsed.entries[1].ip(), Some("10.0.0.1".parse().unwrap()));
        assert_eq!(parsed.errors.len(), 4);
        assert_eq!(parsed.errors[0].line, 2);
        assert!(parsed.errors[0].message.contains("通配符"));
        assert_eq!(parsed.errors[1].line, 3);
        assert_eq!(parsed.errors[2].line, 4);
        assert_eq!(parsed.errors[3].line, 5);
        assert!(parsed.errors[3].message.contains("自身"));
    }
}
