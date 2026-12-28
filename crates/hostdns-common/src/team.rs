//! Team documents: one subscription that carries a whole set of environments.
//! 团队配置：用一份订阅下发整套环境。
//!
//! A team document is an ordinary hosts file whose `#!` lines split it into
//! sections. Programs that do not know them see comments, and a document without
//! any `#!` line stays a flat list of shared rules.
//! 团队配置就是普通 hosts 文件，用 `#!` 行分段；其他程序会把这些行当作注释，
//! 没有 `#!` 行的文件仍是一份共享规则。
//!
//! ```text
//! 10.0.0.9 sso.example.com          # shared by every environment
//! #! environment 开发
//! 10.0.1.1 api.example.com
//! #! environment 测试
//! 10.0.2.1 api.example.com
//! #! general
//! 10.0.0.8 metrics.example.com      # shared again
//! #! internal example.internal      # never sent to public DNS
//! #! forward example.internal 10.0.0.2 10.0.0.3
//! ```

use crate::model::{AppConfig, ConditionalForwarder, RemoteSubscription, RuleLineError};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// Most environments one team document may define. / 单份团队配置最多定义的环境数。
pub const MAX_TEAM_ENVIRONMENTS: usize = 64;

/// An environment delivered by a subscription. / 由订阅下发的环境。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamEnvironment {
    /// Usable wherever an environment group id is expected. / 可用于任何需要环境分组 ID 的位置。
    pub id: String,
    pub name: String,
    pub subscription_id: String,
    pub subscription_name: String,
}

/// Stable id of a team environment: renaming it upstream makes it a new one.
/// 团队环境的稳定 ID；远端改名后视为新环境。
pub fn team_environment_id(subscription_id: &str, name: &str) -> String {
    format!("{subscription_id}::{name}")
}

/// Everything in a team document except the rules themselves.
/// 团队配置中除规则本身以外的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamDocument {
    /// Environment names in order of appearance. / 按出现顺序排列的环境名。
    pub environments: Vec<String>,
    pub internal_domains: Vec<String>,
    pub forwarders: Vec<ConditionalForwarder>,
    pub errors: Vec<RuleLineError>,
    /// Section starts as (line, environment index); `None` means shared rules.
    /// 各段起始（行号，环境序号）；`None` 表示共享规则。
    sections: Vec<(usize, Option<usize>)>,
}

/// Lowercase a domain suffix and drop `*.` and outer dots; `None` when invalid.
/// 规范化域名后缀，去除 `*.` 与首尾点；无效时返回 `None`。
pub fn normalize_domain_suffix(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    let body = lower.strip_prefix("*.").unwrap_or(&lower).trim_matches('.');
    let valid = !body.is_empty()
        && body.len() <= 253
        && body.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    valid.then(|| body.to_string())
}

impl TeamDocument {
    /// Time: O(T) in the document length. / 时间复杂度 O(T)，T 为文档长度。
    pub fn parse(content: &str) -> Self {
        let mut doc = Self::default();
        for (index, raw) in content.lines().enumerate() {
            let line = index + 1;
            let Some(rest) = raw.trim().strip_prefix("#!") else {
                continue;
            };
            let mut words = rest.split_whitespace();
            let Some(keyword) = words.next() else {
                continue;
            };
            let args: Vec<&str> = words.collect();
            let result = match keyword {
                "environment" => doc.start_environment(line, &args.join(" ")),
                "general" => {
                    doc.sections.push((line, None));
                    Ok(())
                }
                "internal" => doc.add_internal(&args),
                "forward" => doc.add_forwarder(&args),
                // `#!/bin/sh` and the like are plain comments. / `#!/bin/sh` 等视为普通注释。
                _ if !rest.starts_with(char::is_whitespace) => Ok(()),
                other => Err(format!("未知的团队配置指令: {other}")),
            };
            if let Err(message) = result {
                doc.errors.push(RuleLineError {
                    line,
                    message,
                    raw: raw.to_string(),
                });
            }
        }
        doc
    }

    fn start_environment(&mut self, line: usize, name: &str) -> Result<(), String> {
        if name.is_empty() {
            return Err("环境缺少名称，格式应为: #! environment 名称".to_string());
        }
        let index = match self.environments.iter().position(|known| known == name) {
            Some(index) => index,
            None if self.environments.len() >= MAX_TEAM_ENVIRONMENTS => {
                return Err(format!("环境数量超过 {MAX_TEAM_ENVIRONMENTS} 个"));
            }
            None => {
                self.environments.push(name.to_string());
                self.environments.len() - 1
            }
        };
        self.sections.push((line, Some(index)));
        Ok(())
    }

    fn add_internal(&mut self, args: &[&str]) -> Result<(), String> {
        if args.is_empty() {
            return Err("缺少域名，格式应为: #! internal 域名".to_string());
        }
        for arg in args {
            let suffix =
                normalize_domain_suffix(arg).ok_or_else(|| format!("域名无效: {arg}"))?;
            if !self.internal_domains.contains(&suffix) {
                self.internal_domains.push(suffix);
            }
        }
        Ok(())
    }

    fn add_forwarder(&mut self, args: &[&str]) -> Result<(), String> {
        let Some((suffix, servers)) = args.split_first().filter(|(_, rest)| !rest.is_empty())
        else {
            return Err("格式应为: #! forward 域名后缀 DNS地址".to_string());
        };
        let suffix =
            normalize_domain_suffix(suffix).ok_or_else(|| format!("域名无效: {suffix}"))?;
        let mut upstreams = Vec::with_capacity(servers.len());
        for server in servers {
            let ip: IpAddr = server
                .parse()
                .map_err(|_| format!("DNS 地址无效: {server}"))?;
            upstreams.push(ip);
        }
        self.forwarders.push(ConditionalForwarder { suffix, upstreams });
        Ok(())
    }

    /// Environment that owns `line`, or `None` for shared rules.
    /// 指定行所属的环境；`None` 表示共享规则。
    pub fn environment_at(&self, line: usize) -> Option<usize> {
        let after = self.sections.partition_point(|(start, _)| *start <= line);
        after
            .checked_sub(1)
            .and_then(|index| self.sections[index].1)
    }
}

impl RemoteSubscription {
    /// Environments in the approved content. / 已确认内容中的环境。
    pub fn team_environments(&self) -> Vec<TeamEnvironment> {
        TeamDocument::parse(&self.content)
            .environments
            .into_iter()
            .map(|name| TeamEnvironment {
                id: team_environment_id(&self.id, &name),
                name,
                subscription_id: self.id.clone(),
                subscription_name: self.name.clone(),
            })
            .collect()
    }
}

impl AppConfig {
    /// Environments delivered by enabled subscriptions. / 已启用订阅下发的环境。
    pub fn team_environments(&self) -> Vec<TeamEnvironment> {
        self.subscriptions
            .iter()
            .filter(|subscription| subscription.enabled)
            .flat_map(RemoteSubscription::team_environments)
            .collect()
    }

    /// Internal domains and forwarders in effect: the user's own first, then the
    /// team's, so a personal forwarder for the same suffix wins.
    /// 生效的内网域名与转发规则：个人设置在前，团队在后，同后缀时个人设置优先。
    pub fn effective_dns_routing(&self) -> (Vec<String>, Vec<ConditionalForwarder>) {
        let mut internal: Vec<String> = self
            .internal_domains
            .iter()
            .filter_map(|domain| normalize_domain_suffix(domain))
            .collect();
        let mut forwarders = self.conditional_forwarders.clone();
        for subscription in self.subscriptions.iter().filter(|sub| sub.enabled) {
            let doc = TeamDocument::parse(&subscription.content);
            internal.extend(doc.internal_domains);
            forwarders.extend(doc.forwarders);
        }
        (internal, forwarders)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\
10.0.0.9 sso.example.com
#! environment 开发
10.0.1.1 api.example.com
#! environment 测试 二组
10.0.2.1 api.example.com
#! general
10.0.0.8 metrics.example.com
#! environment 开发
10.0.1.2 web.example.com
#! internal Example.Internal *.corp.example.com
#! forward corp.example.com 10.0.0.2 10.0.0.3
";

    #[test]
    fn sections_assign_lines_to_environments() {
        let doc = TeamDocument::parse(DOC);
        assert_eq!(doc.environments, vec!["开发", "测试 二组"]);
        assert!(doc.errors.is_empty());
        assert_eq!(doc.environment_at(1), None);
        assert_eq!(doc.environment_at(3), Some(0));
        assert_eq!(doc.environment_at(5), Some(1));
        assert_eq!(doc.environment_at(7), None);
        assert_eq!(doc.environment_at(9), Some(0));
        assert_eq!(
            doc.internal_domains,
            vec!["example.internal", "corp.example.com"]
        );
        assert_eq!(doc.forwarders.len(), 1);
        assert_eq!(doc.forwarders[0].suffix, "corp.example.com");
        assert_eq!(doc.forwarders[0].upstreams.len(), 2);
    }

    #[test]
    fn plain_hosts_files_have_no_sections() {
        let doc = TeamDocument::parse("#!/bin/sh\n# note\n10.0.0.1 a.example.com\n");
        assert_eq!(doc, TeamDocument::default());
        assert_eq!(doc.environment_at(3), None);
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        let doc = TeamDocument::parse(
            "#! enviroment 开发\n#! environment\n#! internal\n#! forward corp.com\n#! forward corp.com 1.2.3\n",
        );
        let lines: Vec<usize> = doc.errors.iter().map(|error| error.line).collect();
        assert_eq!(lines, vec![1, 2, 3, 4, 5]);
        assert!(doc.environments.is_empty());
    }
}
