//! Lock-free rule engine backed by `ArcSwap<RuleSnapshot>`.
//! 基于 `ArcSwap<RuleSnapshot>` 的无锁规则引擎。
//!
//! Lookup complexity is O(L) in the domain length L, independent of rule count:
//! exact matches use a HashMap, wildcard matches use a reverse-label trie that
//! returns the longest matching suffix.
//! 查询复杂度为域名长度 L 的 O(L)，与规则总数无关：精确匹配走 HashMap，
//! 泛域名匹配走逆序 Label Trie 并返回最长后缀。

use arc_swap::ArcSwap;
use compact_str::CompactString;
use hostdns_common::{
    team_environment_id, AppConfig, ConflictInfo, GroupDiagnostics, GroupKind, RuleGroup,
    RuleLineError, TeamDocument, WildcardException,
};
use smallvec::SmallVec;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::acl::canonical_ip;
use crate::parser::{normalize_query_name, parse_hosts, RuleEntry, RulePattern, RuleTarget};

/// Inline storage for the common 1-2 IP case. / 常见 1-2 个 IP 的内联存储。
pub type IpList = SmallVec<[IpAddr; 2]>;

/// Provenance of a compiled rule. / 编译规则的来源信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMeta {
    pub group_id: String,
    pub group_name: String,
    pub pattern: RulePattern,
    /// 1-based line in the winning group. / 胜出分组中的行号。
    pub line: usize,
    /// 0 = active environment group, then general groups in order.
    /// 0 表示激活的环境分组，其后为通用分组顺序。
    pub priority: usize,
}

/// Result of matching a query name against the snapshot. / 查询名匹配结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMatch {
    /// All IPs configured for the pattern, round-robin rotated.
    /// 该模式配置的全部 IP，已按轮询顺序旋转。
    pub ips: IpList,
    /// CNAME target when the matched rule is a CNAME rule. / 命中 CNAME 规则时的目标域名。
    pub cname: Option<CompactString>,
    pub meta: RuleMeta,
    pub is_wildcard: bool,
}

#[derive(Debug, Clone)]
enum ExactRule {
    Ips(IpList, RuleMeta),
    Cname(CompactString, RuleMeta),
}

#[derive(Debug, Default, Clone)]
struct TrieNode {
    children: HashMap<CompactString, usize>,
    /// Rule `*.suffix` stored on the node representing `suffix`.
    /// 规则 `*.suffix` 存储在后缀 `suffix` 对应节点上。
    wildcard: Option<(IpList, RuleMeta)>,
}

/// Reverse-label trie for wildcard suffix matching in O(L).
/// 逆序标签 Trie，用于 O(L) 泛域名后缀匹配。
#[derive(Debug, Default, Clone)]
pub struct ReverseLabelTrie {
    nodes: Vec<TrieNode>,
}

impl ReverseLabelTrie {
    fn new() -> Self {
        Self {
            nodes: vec![TrieNode::default()],
        }
    }

    /// Insert or extend the IP list for `*.suffix`. / 插入或追加 `*.suffix` 的 IP 列表。
    ///
    /// Time: O(L) Space: O(L) for new nodes. / 时间复杂度 O(L)，空间复杂度 O(L)。
    fn insert(&mut self, suffix: &str, ip: IpAddr, meta: RuleMeta) -> bool {
        let mut idx = 0usize;
        for label in suffix.rsplit('.') {
            if let Some(&next) = self.nodes[idx].children.get(label) {
                idx = next;
            } else {
                self.nodes.push(TrieNode::default());
                let next = self.nodes.len() - 1;
                self.nodes[idx]
                    .children
                    .insert(CompactString::from(label), next);
                idx = next;
            }
        }
        match &mut self.nodes[idx].wildcard {
            Some((ips, _)) => {
                if ips.contains(&ip) {
                    return false;
                }
                ips.push(ip);
                false
            }
            slot @ None => {
                let mut ips = IpList::new();
                ips.push(ip);
                *slot = Some((ips, meta));
                true
            }
        }
    }

    /// Return the longest wildcard suffix matching `domain`.
    /// 返回匹配 `domain` 的最长泛域名后缀规则。
    ///
    /// `*.dev.com` matches `a.dev.com` and `x.a.dev.com` but NOT the root
    /// domain `dev.com` (RFC-compliant). / `*.dev.com` 不匹配根域 `dev.com`。
    ///
    /// Time: O(L) Space: O(1). / 时间复杂度 O(L)，空间复杂度 O(1)。
    pub fn longest_suffix_match(&self, domain: &str) -> Option<&(IpList, RuleMeta)> {
        if self.nodes.len() <= 1 || domain.is_empty() {
            return None;
        }
        let labels: SmallVec<[&str; 8]> = domain.rsplit('.').collect();
        let mut idx = 0usize;
        let mut best: Option<&(IpList, RuleMeta)> = None;
        for (depth, label) in labels.iter().enumerate() {
            let Some(&next) = self.nodes[idx].children.get(*label) else {
                break;
            };
            idx = next;
            // A wildcard must leave at least one label to its left.
            // 通配符左侧必须至少剩余一个标签。
            if depth + 1 < labels.len() {
                if let Some(wildcard) = &self.nodes[idx].wildcard {
                    best = Some(wildcard);
                }
            }
        }
        best
    }

    /// Iterate all wildcard rules (suffix, ips, meta) for diagnostics/tests.
    /// 遍历全部泛域名规则（用于诊断与测试）。
    pub fn iter_wildcards(&self) -> impl Iterator<Item = (&str, &IpList, &RuleMeta)> {
        self.nodes.iter().filter_map(|node| {
            node.wildcard
                .as_ref()
                .map(|(ips, meta)| (meta.pattern.suffix(), ips, meta))
        })
    }
}

/// Immutable rule snapshot swapped atomically on config changes.
/// 配置变更时原子切换的不可变规则快照。
#[derive(Debug, Default)]
pub struct RuleSnapshot {
    exact: HashMap<CompactString, ExactRule>,
    trie: ReverseLabelTrie,
    round_robin: AtomicUsize,
    /// Device IP → bound environment group id. / 设备 IP → 绑定的环境分组 ID。
    device_env: HashMap<IpAddr, CompactString>,
    /// Isolated snapshots per environment group (env + general + subscriptions).
    /// 每个环境分组的隔离快照（环境 + 通用 + 订阅）。
    env_snapshots: HashMap<CompactString, RuleSnapshot>,
}

impl RuleSnapshot {
    pub fn empty() -> Self {
        Self {
            exact: HashMap::new(),
            trie: ReverseLabelTrie::new(),
            round_robin: AtomicUsize::new(0),
            device_env: HashMap::new(),
            env_snapshots: HashMap::new(),
        }
    }

    pub fn exact_len(&self) -> usize {
        self.exact.len()
    }

    pub fn wildcard_len(&self) -> usize {
        self.trie.iter_wildcards().count()
    }

    /// Look up a query name: exact match first, then longest wildcard suffix.
    /// 查询：精确匹配优先，其次最长后缀泛域名匹配。
    ///
    /// Time: O(L) Space: O(k) where k is matched IP count. / 时间复杂度 O(L)，空间复杂度 O(k)。
    pub fn lookup(&self, domain: &str) -> Option<RuleMatch> {
        let normalized = normalize_query_name(domain);
        if normalized.is_empty() {
            return None;
        }
        if let Some(rule) = self.exact.get(normalized.as_str()) {
            return Some(match rule {
                ExactRule::Ips(ips, meta) => RuleMatch {
                    ips: self.rotate(ips),
                    cname: None,
                    meta: meta.clone(),
                    is_wildcard: false,
                },
                ExactRule::Cname(target, meta) => RuleMatch {
                    ips: IpList::new(),
                    cname: Some(target.clone()),
                    meta: meta.clone(),
                    is_wildcard: false,
                },
            });
        }
        self.trie
            .longest_suffix_match(&normalized)
            .map(|(ips, meta)| RuleMatch {
                ips: self.rotate(ips),
                cname: None,
                meta: meta.clone(),
                is_wildcard: true,
            })
    }

    /// Look up for a client source IP, honoring per-device environment isolation.
    /// 按客户端来源 IP 查询，支持按设备 IP 隔离环境。
    ///
    /// Time: O(L) Space: O(k). / 时间复杂度 O(L)，空间复杂度 O(k)。
    pub fn lookup_for_source(&self, domain: &str, source: Option<IpAddr>) -> Option<RuleMatch> {
        if let Some(ip) = source {
            if let Some(env_id) = self.device_env.get(&canonical_ip(ip)) {
                if let Some(env_snapshot) = self.env_snapshots.get(env_id.as_str()) {
                    return env_snapshot.lookup(domain);
                }
            }
        }
        self.lookup(domain)
    }

    fn rotate(&self, ips: &IpList) -> IpList {
        if ips.len() <= 1 {
            return ips.clone();
        }
        let start = self.round_robin.fetch_add(1, Ordering::Relaxed) % ips.len();
        let mut out = IpList::with_capacity(ips.len());
        out.extend(ips.iter().cycle().skip(start).take(ips.len()).copied());
        out
    }
}

/// Compiled snapshot plus per-group diagnostics. / 编译后的快照与分组诊断。
#[derive(Debug)]
pub struct CompiledRules {
    pub snapshot: Arc<RuleSnapshot>,
    pub diagnostics: Vec<GroupDiagnostics>,
}

/// Order active groups by priority: environment group first, then general groups
/// in the user-defined overlay order. Disabled groups are excluded.
/// 按优先级排列激活分组：环境分组最优先，其后按用户叠加顺序排列通用分组；禁用分组被排除。
///
/// Time: O(G) Space: O(G). / 时间复杂度 O(G)，空间复杂度 O(G)。
pub fn active_groups_in_priority(config: &AppConfig) -> Vec<&RuleGroup> {
    let mut active: Vec<&RuleGroup> = Vec::new();
    if let Some(env_id) = &config.active_env_group {
        if let Some(group) = config.groups.iter().find(|g| {
            g.id == *env_id && g.kind == GroupKind::Environment && g.enabled
        }) {
            active.push(group);
        }
    }
    for id in &config.active_general_groups {
        if let Some(group) = config.groups.iter().find(|g| {
            g.id == *id && g.kind == GroupKind::General && g.enabled
        }) {
            active.push(group);
        }
    }
    active
}

/// Which rules a parsed source holds. / 已解析来源所含规则的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    Environment,
    General,
    /// Rules a subscription shares with every environment. / 订阅中所有环境共享的规则。
    Shared,
}

/// One parsed, independently activated set of rules. / 一组已解析、可独立激活的规则。
struct RuleSource {
    /// Group id, team environment id or subscription id. / 分组、团队环境或订阅的 ID。
    key: String,
    /// Item whose editor shows the diagnostics. / 在其编辑器中展示诊断的条目。
    owner_id: String,
    name: String,
    kind: SourceKind,
    from_team: bool,
    enabled: bool,
    entries: Vec<RuleEntry>,
}

/// Parse every group and subscription, splitting team documents by environment.
/// 解析全部分组与订阅，并按环境拆分团队配置。
///
/// Time: O(T) in the total rule text. / 时间复杂度 O(T)，T 为规则文本总长。
fn parse_sources(config: &AppConfig) -> (Vec<RuleSource>, HashMap<String, GroupDiagnostics>) {
    let mut sources = Vec::with_capacity(config.groups.len() + config.subscriptions.len());
    let mut diagnostics = HashMap::new();
    let mut add_diagnostics = |id: &str, errors: Vec<RuleLineError>| {
        diagnostics.insert(
            id.to_string(),
            GroupDiagnostics {
                group_id: id.to_string(),
                errors,
                ..GroupDiagnostics::default()
            },
        );
    };
    for group in &config.groups {
        let parsed = parse_hosts(&group.content);
        add_diagnostics(&group.id, parsed.errors);
        sources.push(RuleSource {
            key: group.id.clone(),
            owner_id: group.id.clone(),
            name: group.name.clone(),
            kind: match group.kind {
                GroupKind::Environment => SourceKind::Environment,
                GroupKind::General => SourceKind::General,
            },
            from_team: false,
            enabled: group.enabled,
            entries: parsed.entries,
        });
    }
    for subscription in &config.subscriptions {
        let parsed = parse_hosts(&subscription.content);
        let document = TeamDocument::parse(&subscription.content);
        let mut errors = parsed.errors;
        errors.extend(document.errors.iter().cloned());
        errors.sort_by_key(|error| error.line);
        add_diagnostics(&subscription.id, errors);

        let mut shared = Vec::new();
        let mut environments: Vec<Vec<RuleEntry>> = vec![Vec::new(); document.environments.len()];
        for entry in parsed.entries {
            match document.environment_at(entry.line) {
                Some(index) => environments[index].push(entry),
                None => shared.push(entry),
            }
        }
        for (name, entries) in document.environments.iter().zip(environments) {
            sources.push(RuleSource {
                key: team_environment_id(&subscription.id, name),
                owner_id: subscription.id.clone(),
                name: name.clone(),
                kind: SourceKind::Environment,
                from_team: true,
                enabled: subscription.enabled,
                entries,
            });
        }
        sources.push(RuleSource {
            key: subscription.id.clone(),
            owner_id: subscription.id.clone(),
            name: subscription.name.clone(),
            kind: SourceKind::Shared,
            from_team: true,
            enabled: subscription.enabled,
            entries: shared,
        });
    }
    (sources, diagnostics)
}

/// Sources in effect with the given environment, highest priority first: the user's
/// own environment, the user's general groups, the team environment, then the rules
/// shared by subscriptions. Personal rules therefore always override the team's.
/// 指定环境下生效的来源，优先级从高到低：个人环境、个人通用分组、团队环境、
/// 订阅共享规则；因此个人规则始终可以覆盖团队规则。
fn sources_for_environment<'a>(
    config: &AppConfig,
    sources: &'a [RuleSource],
    env_id: Option<&str>,
) -> Vec<&'a RuleSource> {
    let environment = sources.iter().find(|source| {
        source.kind == SourceKind::Environment
            && source.enabled
            && Some(source.key.as_str()) == env_id
    });
    let mut out: Vec<&RuleSource> = Vec::new();
    out.extend(environment.filter(|source| !source.from_team));
    for id in &config.active_general_groups {
        out.extend(sources.iter().find(|source| {
            source.kind == SourceKind::General && source.enabled && source.key == *id
        }));
    }
    out.extend(environment.filter(|source| source.from_team));
    out.extend(
        sources
            .iter()
            .filter(|source| source.kind == SourceKind::Shared && source.enabled),
    );
    out
}

struct SnapshotParts {
    exact: HashMap<CompactString, ExactRule>,
    trie: ReverseLabelTrie,
}

/// Compile one ordered rule-source list into exact/trie maps, recording conflicts.
/// 将一组有序规则来源编译为精确/泛域名映射，并记录冲突。
fn build_snapshot_parts(
    active_sources: &[&RuleSource],
    group_diags: &mut HashMap<String, GroupDiagnostics>,
) -> SnapshotParts {
    let mut exact: HashMap<CompactString, ExactRule> = HashMap::new();
    let mut trie = ReverseLabelTrie::new();
    // Pattern → (source key, owner id, name) of the winning source. / 模式 → 胜出来源。
    let mut winners: HashMap<RulePattern, (&str, &str, &str)> = HashMap::new();

    // Process active sources strictly in priority order. / 严格按优先级顺序处理激活来源。
    for (priority, source) in active_sources.iter().copied().enumerate() {
        let source_id: &str = &source.owner_id;
        let source_name: &str = &source.name;
        let group_diag = group_diags
            .get_mut(source_id)
            .expect("diagnostics entry exists");
        for entry in &source.entries {
            let pattern = &entry.pattern;
            match winners.get(pattern).copied() {
                Some((winner_key, winner_group_id, winner_name)) => {
                    if winner_key == source.key.as_str() {
                        // Same source: merge multiple IPs for round-robin, or flag
                        // an IP/CNAME type clash as a duplicate definition.
                        // 同来源：合并多 IP 轮询；IP 与 CNAME 混用视为重复定义。
                        match (pattern, &entry.target) {
                            (RulePattern::Exact(domain), RuleTarget::Ip(ip)) => {
                                match exact.get_mut(domain.as_str()) {
                                    Some(ExactRule::Ips(ips, _)) => {
                                        if !ips.contains(ip) {
                                            ips.push(*ip);
                                        }
                                    }
                                    Some(ExactRule::Cname(..)) => {
                                        group_diag.conflicts.push(ConflictInfo {
                                            group_id: source_id.to_string(),
                                            line: entry.line,
                                            pattern: pattern.display(),
                                            overridden_by_group_id: winner_group_id.to_string(),
                                            overridden_by: "同分组重复定义".to_string(),
                                        });
                                    }
                                    None => {}
                                }
                            }
                            (RulePattern::Wildcard(_), RuleTarget::Ip(ip)) => {
                                let meta = RuleMeta {
                                    group_id: source_id.to_string(),
                                    group_name: source_name.to_string(),
                                    pattern: pattern.clone(),
                                    line: entry.line,
                                    priority,
                                };
                                trie.insert(pattern.suffix(), *ip, meta);
                            }
                            (RulePattern::Exact(domain), RuleTarget::Cname(_)) => {
                                if matches!(exact.get(domain.as_str()), Some(ExactRule::Ips(..))) {
                                    group_diag.conflicts.push(ConflictInfo {
                                        group_id: source_id.to_string(),
                                        line: entry.line,
                                        pattern: pattern.display(),
                                        overridden_by_group_id: winner_group_id.to_string(),
                                        overridden_by: "同分组重复定义".to_string(),
                                    });
                                }
                            }
                            (RulePattern::Wildcard(_), RuleTarget::Cname(_)) => {}
                        }
                    } else {
                        group_diag.conflicts.push(ConflictInfo {
                            group_id: source_id.to_string(),
                            line: entry.line,
                            pattern: pattern.display(),
                            overridden_by_group_id: winner_group_id.to_string(),
                            overridden_by: winner_name.to_string(),
                        });
                    }
                }
                None => {
                    let meta = RuleMeta {
                        group_id: source_id.to_string(),
                        group_name: source_name.to_string(),
                        pattern: pattern.clone(),
                        line: entry.line,
                        priority,
                    };
                    winners.insert(
                        pattern.clone(),
                        (source.key.as_str(), source_id, source_name),
                    );
                    match (pattern, &entry.target) {
                        (RulePattern::Exact(domain), RuleTarget::Ip(ip)) => {
                            let mut ips = IpList::new();
                            ips.push(*ip);
                            exact.insert(domain.clone(), ExactRule::Ips(ips, meta));
                        }
                        (RulePattern::Wildcard(_), RuleTarget::Ip(ip)) => {
                            trie.insert(pattern.suffix(), *ip, meta);
                        }
                        (RulePattern::Exact(domain), RuleTarget::Cname(target)) => {
                            exact.insert(domain.clone(), ExactRule::Cname(target.clone(), meta));
                        }
                        (RulePattern::Wildcard(_), RuleTarget::Cname(_)) => {}
                    }
                }
            }
        }
    }

    SnapshotParts { exact, trie }
}

/// Domains listed per wildcard before only counting them. / 每条泛域名规则列出的域名上限。
const MAX_LISTED_EXCEPTIONS: usize = 3;

/// Point out wildcard rules that lose single domains to an exact rule of a
/// lower-priority source, which is easily mistaken for the wildcard not working.
/// 标出被较低优先级来源的精确规则夺走部分域名的泛域名规则，避免误以为规则未生效。
fn note_wildcard_exceptions(
    parts: &SnapshotParts,
    group_diags: &mut HashMap<String, GroupDiagnostics>,
) {
    // (owner id, line) → pattern and the (domain, group) pairs it does not cover.
    let mut found: HashMap<(&str, usize), (String, Vec<(&str, &str)>)> = HashMap::new();
    for (domain, rule) in &parts.exact {
        let exact = match rule {
            ExactRule::Ips(_, meta) | ExactRule::Cname(_, meta) => meta,
        };
        let Some((_, wildcard)) = parts.trie.longest_suffix_match(domain) else {
            continue;
        };
        if wildcard.priority < exact.priority {
            found
                .entry((wildcard.group_id.as_str(), wildcard.line))
                .or_insert_with(|| (wildcard.pattern.display(), Vec::new()))
                .1
                .push((domain.as_str(), exact.group_name.as_str()));
        }
    }
    for ((owner_id, line), (pattern, mut domains)) in found {
        domains.sort_unstable();
        let Some(diag) = group_diags.get_mut(owner_id) else {
            continue;
        };
        let total = domains.len();
        domains.truncate(MAX_LISTED_EXCEPTIONS);
        let mut groups: Vec<&str> = Vec::new();
        for (_, group) in &domains {
            if !groups.contains(group) {
                groups.push(*group);
            }
        }
        diag.exceptions.push(WildcardException {
            line,
            pattern,
            total,
            group_name: groups.join("、"),
            domains: domains
                .iter()
                .map(|(domain, _)| domain.to_string())
                .collect(),
        });
    }
    for diag in group_diags.values_mut() {
        diag.exceptions.sort_by_key(|exception| exception.line);
    }
}

/// Parse every group and subscription and compile the active ones into a lock-free snapshot.
/// 解析全部分组与订阅，并将激活项编译为无锁快照。
///
/// Time: O(T + R) where T is total rule text and R is total rule entries, plus
/// O(R) for each environment bound to a device.
/// Space: O(R). / 时间复杂度 O(T + R)，每个绑定设备的环境另需 O(R)；空间复杂度 O(R)。
pub fn compile_rules(config: &AppConfig) -> CompiledRules {
    let (sources, mut group_diags) = parse_sources(config);
    let global_env = config.active_env_group.as_deref();
    let primary = build_snapshot_parts(
        &sources_for_environment(config, &sources, global_env),
        &mut group_diags,
    );
    note_wildcard_exceptions(&primary, &mut group_diags);

    // Device IP → environment id, for environments that exist.
    // 设备 IP → 环境 ID（仅保留存在的环境）。
    let device_env: HashMap<IpAddr, CompactString> = config
        .device_env_bindings
        .iter()
        .filter(|binding| {
            sources.iter().any(|source| {
                source.kind == SourceKind::Environment && source.key == binding.env_group_id
            })
        })
        .map(|binding| {
            (
                canonical_ip(binding.ip),
                CompactString::from(binding.env_group_id.as_str()),
            )
        })
        .collect();

    // Compile an isolated snapshot for every other environment a device is bound to.
    // A disabled one is left out, so its devices follow the active environment.
    // 为设备绑定的其他环境编译隔离快照；已停用的环境不编译，其设备跟随当前环境。
    let mut env_snapshots: HashMap<CompactString, RuleSnapshot> = HashMap::new();
    for env_id in device_env.values() {
        let usable = sources.iter().any(|source| {
            source.kind == SourceKind::Environment
                && source.enabled
                && source.key.as_str() == env_id.as_str()
        });
        if !usable || global_env == Some(env_id.as_str()) || env_snapshots.contains_key(env_id) {
            continue;
        }
        let mut scratch: HashMap<String, GroupDiagnostics> = group_diags
            .keys()
            .map(|id| (id.clone(), GroupDiagnostics::default()))
            .collect();
        let parts = build_snapshot_parts(
            &sources_for_environment(config, &sources, Some(env_id.as_str())),
            &mut scratch,
        );
        env_snapshots.insert(
            env_id.clone(),
            RuleSnapshot {
                exact: parts.exact,
                trie: parts.trie,
                round_robin: AtomicUsize::new(0),
                device_env: HashMap::new(),
                env_snapshots: HashMap::new(),
            },
        );
    }

    let ids = config
        .groups
        .iter()
        .map(|group| &group.id)
        .chain(config.subscriptions.iter().map(|sub| &sub.id));
    let diagnostics: Vec<GroupDiagnostics> = ids
        .filter_map(|id| group_diags.remove(id))
        .filter(|diag| {
            !diag.errors.is_empty() || !diag.conflicts.is_empty() || !diag.exceptions.is_empty()
        })
        .collect();

    CompiledRules {
        snapshot: Arc::new(RuleSnapshot {
            exact: primary.exact,
            trie: primary.trie,
            round_robin: AtomicUsize::new(0),
            device_env,
            env_snapshots,
        }),
        diagnostics,
    }
}

/// Shared atomic rule snapshot handle. / 共享的原子规则快照句柄。
pub type SharedRuleEngine = Arc<ArcSwap<RuleSnapshot>>;

pub fn new_shared_engine(snapshot: Arc<RuleSnapshot>) -> SharedRuleEngine {
    Arc::new(ArcSwap::from(snapshot))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str, name: &str, kind: GroupKind, content: &str) -> RuleGroup {
        RuleGroup {
            id: id.into(),
            name: name.into(),
            kind,
            enabled: true,
            content: content.into(),
        }
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn exact_beats_wildcard() {
        let cfg = AppConfig {
            active_env_group: Some("env".into()),
            groups: vec![group(
                "env",
                "开发环境",
                GroupKind::Environment,
                "10.0.0.1 *.dev.com\n10.0.0.2 api.dev.com\n",
            )],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        let hit = compiled.snapshot.lookup("api.dev.com").unwrap();
        assert!(!hit.is_wildcard);
        assert_eq!(hit.ips.as_slice(), &[ip("10.0.0.2")]);
        let wild = compiled.snapshot.lookup("web.dev.com").unwrap();
        assert!(wild.is_wildcard);
        assert_eq!(wild.ips.as_slice(), &[ip("10.0.0.1")]);
    }

    #[test]
    fn wildcard_does_not_match_root_domain() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group("g", "通用", GroupKind::General, "10.0.0.1 *.dev.com\n")],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert!(compiled.snapshot.lookup("dev.com").is_none());
        assert!(compiled.snapshot.lookup("a.dev.com").is_some());
        assert!(compiled.snapshot.lookup("x.y.dev.com").is_some());
        assert!(compiled.snapshot.lookup("notdev.com").is_none());
    }

    #[test]
    fn longest_suffix_wins() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group(
                "g",
                "通用",
                GroupKind::General,
                "10.0.0.1 *.dev.com\n10.0.0.2 *.b.dev.com\n",
            )],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        let hit = compiled.snapshot.lookup("x.b.dev.com").unwrap();
        assert_eq!(hit.ips.as_slice(), &[ip("10.0.0.2")]);
        assert_eq!(hit.meta.pattern.display(), "*.b.dev.com");
        let hit2 = compiled.snapshot.lookup("x.c.dev.com").unwrap();
        assert_eq!(hit2.ips.as_slice(), &[ip("10.0.0.1")]);
    }

    #[test]
    fn same_domain_multiple_ips_round_robin() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group(
                "g",
                "通用",
                GroupKind::General,
                "10.0.0.1 rr.com\n10.0.0.2 rr.com\n::1 rr.com\n10.0.0.1 rr.com\n",
            )],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        let first = compiled.snapshot.lookup("rr.com").unwrap();
        assert_eq!(first.ips.len(), 3);
        let second = compiled.snapshot.lookup("rr.com").unwrap();
        assert_ne!(first.ips, second.ips);
        let third = compiled.snapshot.lookup("rr.com").unwrap();
        assert_ne!(second.ips, third.ips);
        let fourth = compiled.snapshot.lookup("rr.com").unwrap();
        assert_eq!(first.ips, fourth.ips);
        // Order-preserving rotation check.
        assert_eq!(first.ips.as_slice(), &[ip("10.0.0.1"), ip("10.0.0.2"), ip("::1")]);
        assert_eq!(second.ips.as_slice(), &[ip("10.0.0.2"), ip("::1"), ip("10.0.0.1")]);
    }

    #[test]
    fn env_group_overrides_general_with_conflict_diagnostics() {
        let cfg = AppConfig {
            active_env_group: Some("env".into()),
            active_general_groups: vec!["g1".into()],
            groups: vec![
                group("env", "预发环境", GroupKind::Environment, "10.0.0.9 api.com\n"),
                group("g1", "通用规则", GroupKind::General, "10.0.0.1 api.com\n10.0.0.2 web.com\n"),
            ],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert_eq!(compiled.snapshot.lookup("api.com").unwrap().ips.as_slice(), &[ip("10.0.0.9")]);
        assert_eq!(compiled.snapshot.lookup("web.com").unwrap().ips.as_slice(), &[ip("10.0.0.2")]);
        let g1_diag = compiled
            .diagnostics
            .iter()
            .find(|d| d.group_id == "g1")
            .unwrap();
        assert_eq!(g1_diag.conflicts.len(), 1);
        assert_eq!(g1_diag.conflicts[0].pattern, "api.com");
        assert_eq!(g1_diag.conflicts[0].line, 1);
        assert_eq!(g1_diag.conflicts[0].overridden_by, "预发环境");
    }

    #[test]
    fn general_overlay_order_defines_priority() {
        let cfg = AppConfig {
            active_general_groups: vec!["g2".into(), "g1".into()],
            groups: vec![
                group("g1", "第一组", GroupKind::General, "10.0.0.1 a.com\n"),
                group("g2", "第二组", GroupKind::General, "10.0.0.2 a.com\n"),
            ],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert_eq!(compiled.snapshot.lookup("a.com").unwrap().ips.as_slice(), &[ip("10.0.0.2")]);
        let g1 = compiled.diagnostics.iter().find(|d| d.group_id == "g1").unwrap();
        assert_eq!(g1.conflicts[0].overridden_by, "第二组");
    }

    #[test]
    fn disabled_or_inactive_groups_do_not_apply() {
        let mut cfg = AppConfig {
            active_env_group: Some("env".into()),
            active_general_groups: vec!["g1".into(), "g2".into()],
            groups: vec![
                group("env", "环境", GroupKind::Environment, "10.0.0.1 e.com\n"),
                group("g1", "通用1", GroupKind::General, "10.0.0.2 g.com\n"),
                group("g2", "通用2", GroupKind::General, "10.0.0.3 h.com\n"),
            ],
            ..AppConfig::default()
        };
        cfg.groups[1].enabled = false;
        let compiled = compile_rules(&cfg);
        assert!(compiled.snapshot.lookup("g.com").is_none());
        assert!(compiled.snapshot.lookup("h.com").is_some());
        assert!(compiled.snapshot.lookup("e.com").is_some());
    }

    #[test]
    fn parse_errors_are_reported_per_group_without_breaking_valid_rules() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group(
                "g",
                "通用",
                GroupKind::General,
                "bad ip here\n10.0.0.1 ok.com\n1.2.3.4 bad..domain\n",
            )],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert!(compiled.snapshot.lookup("ok.com").is_some());
        let diag = compiled.diagnostics.iter().find(|d| d.group_id == "g").unwrap();
        assert_eq!(diag.errors.len(), 2);
        assert_eq!(diag.errors[0].line, 1);
        assert_eq!(diag.errors[1].line, 3);
    }

    #[test]
    fn lookup_normalizes_case_and_trailing_dot() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group("g", "通用", GroupKind::General, "10.0.0.1 API.Dev.com.\n")],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert!(compiled.snapshot.lookup("api.dev.com").is_some());
        assert!(compiled.snapshot.lookup("API.DEV.COM.").is_some());
    }

    #[test]
    fn wildcard_multiple_ips_merge_and_rotate() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group(
                "g",
                "通用",
                GroupKind::General,
                "10.0.0.1 *.dev.com\n10.0.0.2 *.dev.com\n",
            )],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        let hit = compiled.snapshot.lookup("a.dev.com").unwrap();
        assert_eq!(hit.ips.len(), 2);
        assert_eq!(compiled.snapshot.wildcard_len(), 1);
    }

    #[test]
    fn cname_rules_match_and_priority_conflicts() {
        let cfg = AppConfig {
            active_env_group: Some("env".into()),
            active_general_groups: vec!["g".into()],
            groups: vec![
                group(
                    "env",
                    "环境",
                    GroupKind::Environment,
                    "a.test.com CNAME b.prod.com\nb.prod.com CNAME c.prod.com\n",
                ),
                group(
                    "g",
                    "通用",
                    GroupKind::General,
                    "10.0.0.1 a.test.com\n10.0.0.2 b.prod.com\n",
                ),
            ],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        let hit = compiled.snapshot.lookup("a.test.com").unwrap();
        assert_eq!(hit.cname.as_deref(), Some("b.prod.com"));
        assert!(hit.ips.is_empty());
        assert_eq!(hit.meta.group_name, "环境");
        let target = compiled.snapshot.lookup("b.prod.com").unwrap();
        assert_eq!(target.cname.as_deref(), Some("c.prod.com"));
        let g_diag = compiled.diagnostics.iter().find(|d| d.group_id == "g").unwrap();
        assert_eq!(g_diag.conflicts.len(), 2);
        assert_eq!(g_diag.conflicts[0].overridden_by, "环境");
    }

    #[test]
    fn device_env_bindings_isolate_environment_per_source() {
        let cfg = AppConfig {
            active_env_group: Some("env-dev".into()),
            active_general_groups: vec!["g".into()],
            device_env_bindings: vec![
                hostdns_common::DeviceEnvBinding {
                    ip: "192.168.1.50".parse().unwrap(),
                    env_group_id: "env-pre".into(),
                },
                hostdns_common::DeviceEnvBinding {
                    ip: "192.168.1.60".parse().unwrap(),
                    env_group_id: "ghost".into(),
                },
            ],
            groups: vec![
                group(
                    "env-dev",
                    "开发环境",
                    GroupKind::Environment,
                    "10.0.0.1 api.dev.com\n10.0.0.2 *.dev.com\n",
                ),
                group(
                    "env-pre",
                    "预发环境",
                    GroupKind::Environment,
                    "10.0.2.1 api.dev.com\npre.dev.com CNAME target.prod.com\n",
                ),
                group(
                    "g",
                    "通用",
                    GroupKind::General,
                    "10.8.8.8 exact.dev.com\n10.8.8.9 pre.dev.com\n",
                ),
            ],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        let snapshot = &compiled.snapshot;
        // Default device uses the globally active dev environment. / 默认设备使用全局开发环境。
        let dev = snapshot
            .lookup_for_source("api.dev.com", Some("192.168.1.51".parse().unwrap()))
            .unwrap();
        assert_eq!(dev.ips.to_vec(), vec!["10.0.0.1".parse::<IpAddr>().unwrap()]);
        assert_eq!(dev.meta.group_name, "开发环境");
        // Bound device sees the pre environment, plus shared general rules.
        // 绑定设备使用预发环境并叠加通用规则。
        let pre = snapshot
            .lookup_for_source("api.dev.com", Some("192.168.1.50".parse().unwrap()))
            .unwrap();
        assert_eq!(pre.ips.to_vec(), vec!["10.0.2.1".parse::<IpAddr>().unwrap()]);
        assert_eq!(pre.meta.group_name, "预发环境");
        let pre_wild = snapshot
            .lookup_for_source("foo.dev.com", Some("192.168.1.50".parse().unwrap()));
        assert!(pre_wild.is_none(), "dev wildcard must not leak into pre env");
        let shared = snapshot
            .lookup_for_source("exact.dev.com", Some("192.168.1.50".parse().unwrap()))
            .unwrap();
        assert_eq!(shared.ips.to_vec(), vec!["10.8.8.8".parse::<IpAddr>().unwrap()]);
        // CNAME in bound env beats the general IP rule. / 绑定环境的 CNAME 覆盖通用 IP 规则。
        let cname = snapshot
            .lookup_for_source("pre.dev.com", Some("192.168.1.50".parse().unwrap()))
            .unwrap();
        assert_eq!(cname.cname.as_deref(), Some("target.prod.com"));
        // Binding to a missing env falls back to the global environment.
        // 绑定到不存在的环境时回退全局环境。
        let fallback = snapshot
            .lookup_for_source("api.dev.com", Some("192.168.1.60".parse().unwrap()))
            .unwrap();
        assert_eq!(fallback.ips.to_vec(), vec!["10.0.0.1".parse::<IpAddr>().unwrap()]);
        // No source uses the global view. / 无来源时使用全局视图。
        let anonymous = snapshot.lookup_for_source("api.dev.com", None).unwrap();
        assert_eq!(anonymous.ips.to_vec(), vec!["10.0.0.1".parse::<IpAddr>().unwrap()]);
    }

    #[test]
    fn subscriptions_are_lowest_priority_read_only_rules() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group("g", "通用", GroupKind::General, "10.0.0.1 shared.com\n")],
            subscriptions: vec![hostdns_common::RemoteSubscription {
                id: "sub1".into(),
                name: "团队共享".into(),
                url: "https://example.com/hosts".into(),
                token: None,
                enabled: true,
                interval_secs: 300,
                content: "10.9.0.1 team.com\n10.9.0.2 shared.com\nbad line\n".into(),
                etag: None,
                last_checked_ms: None,
                last_success_ms: None,
                last_error: None,
                last_changed_ms: None,
                pending_diff: None,
                pending_content: None,
            }],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert_eq!(
            compiled.snapshot.lookup("team.com").unwrap().ips.as_slice(),
            &[ip("10.9.0.1")]
        );
        assert_eq!(
            compiled.snapshot.lookup("shared.com").unwrap().ips.as_slice(),
            &[ip("10.0.0.1")]
        );
        let sub_diag = compiled
            .diagnostics
            .iter()
            .find(|d| d.group_id == "sub1")
            .unwrap();
        assert_eq!(sub_diag.errors.len(), 1);
        assert_eq!(sub_diag.conflicts.len(), 1);
        assert_eq!(sub_diag.conflicts[0].overridden_by, "通用");

        let mut disabled = cfg.clone();
        disabled.subscriptions[0].enabled = false;
        let compiled2 = compile_rules(&disabled);
        assert!(compiled2.snapshot.lookup("team.com").is_none());
    }

    #[test]
    fn team_environments_switch_and_personal_rules_override_them() {
        let content = "\
10.9.0.1 shared.com
#! environment 开发
10.1.0.1 api.com
10.1.0.2 web.com
#! environment 测试
10.2.0.1 api.com
";
        let subscription: hostdns_common::RemoteSubscription = serde_json::from_value(
            serde_json::json!({
                "id": "s1", "name": "团队", "url": "https://example.com/hosts", "content": content,
            }),
        )
        .unwrap();
        let mut cfg = AppConfig {
            active_env_group: Some(team_environment_id("s1", "开发")),
            active_general_groups: vec!["mine".into()],
            device_env_bindings: vec![hostdns_common::DeviceEnvBinding {
                ip: ip("192.168.1.50"),
                env_group_id: team_environment_id("s1", "测试"),
            }],
            groups: vec![group("mine", "我的", GroupKind::General, "10.0.0.7 web.com\n")],
            subscriptions: vec![subscription],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        let snapshot = &compiled.snapshot;
        let api = snapshot.lookup("api.com").unwrap();
        assert_eq!(api.ips.as_slice(), &[ip("10.1.0.1")]);
        assert_eq!(api.meta.group_name, "开发");
        assert_eq!(snapshot.lookup("web.com").unwrap().ips.as_slice(), &[ip("10.0.0.7")]);
        assert_eq!(snapshot.lookup("shared.com").unwrap().meta.group_name, "团队");
        let bound = snapshot
            .lookup_for_source("api.com", Some(ip("192.168.1.50")))
            .unwrap();
        assert_eq!(bound.ips.as_slice(), &[ip("10.2.0.1")]);

        // Without an active environment only the shared rules apply.
        // 未激活环境时只有共享规则生效。
        cfg.active_env_group = None;
        let compiled = compile_rules(&cfg);
        assert!(compiled.snapshot.lookup("api.com").is_none());
        assert!(compiled.snapshot.lookup("shared.com").is_some());
    }

    #[test]
    fn exact_rules_that_escape_a_wildcard_are_pointed_out() {
        let cfg = AppConfig {
            active_env_group: Some("env".into()),
            active_general_groups: vec!["g".into()],
            groups: vec![
                group(
                    "env",
                    "环境",
                    GroupKind::Environment,
                    "10.0.0.1 *.dev.com\n10.0.0.2 own.dev.com\n",
                ),
                group("g", "通用", GroupKind::General, "10.0.0.3 api.dev.com\n"),
            ],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert_eq!(
            compiled.snapshot.lookup("api.dev.com").unwrap().ips.as_slice(),
            &[ip("10.0.0.3")]
        );
        let env = compiled.diagnostics.iter().find(|d| d.group_id == "env").unwrap();
        assert_eq!(env.exceptions.len(), 1);
        assert_eq!(env.exceptions[0].line, 1);
        assert_eq!(env.exceptions[0].domains, vec!["api.dev.com"]);
        assert_eq!(env.exceptions[0].total, 1);
        assert_eq!(env.exceptions[0].group_name, "通用");
    }

    #[test]
    fn root_and_deep_wildcard_chain() {
        let cfg = AppConfig {
            active_general_groups: vec!["g".into()],
            groups: vec![group(
                "g",
                "通用",
                GroupKind::General,
                "1.1.1.1 *.com\n2.2.2.2 *.a.com\n3.3.3.3 *.b.a.com\n",
            )],
            ..AppConfig::default()
        };
        let compiled = compile_rules(&cfg);
        assert_eq!(compiled.snapshot.lookup("x.com").unwrap().ips.as_slice(), &[ip("1.1.1.1")]);
        assert_eq!(compiled.snapshot.lookup("x.a.com").unwrap().ips.as_slice(), &[ip("2.2.2.2")]);
        assert_eq!(compiled.snapshot.lookup("x.b.a.com").unwrap().ips.as_slice(), &[ip("3.3.3.3")]);
        assert_eq!(compiled.snapshot.lookup("a.com").unwrap().ips.as_slice(), &[ip("1.1.1.1")]);
        assert!(compiled.snapshot.lookup("com").is_none());
    }
}
