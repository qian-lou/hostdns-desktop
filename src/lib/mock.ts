import type {
  AppConfig,
  ClientProbe,
  CoreEvent,
  DeviceInfo,
  GroupDiagnostics,
  LogRecord,
  MetricsSnapshot,
  NetInterface,
  RemoteSubscription,
  RuleLineError,
  ServiceStatus,
  StateSnapshot,
  SubscriptionDiff,
  TeamEnvironment,
} from './types';
import { parseTeamSections } from './team';
import type { Bridge, EventHandlers } from './bridge';

interface ParsedEntry {
  line: number;
  kind: 'exact' | 'wildcard';
  value: string;
  ip: string | null;
  cname: string | null;
}

const IPV4_RE = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;

function isValidIp(token: string): boolean {
  if (IPV4_RE.test(token)) return true;
  if (!token.includes(':') || !/^[0-9a-fA-F:.]+$/.test(token)) return false;
  try {
    new URL(`http://[${token}]/`);
    return true;
  } catch {
    return false;
  }
}

function normalizeDomain(
  raw: string,
): { kind: 'exact' | 'wildcard'; value: string } | { error: string } {
  const token = raw.trim();
  if (!token) return { error: '域名为空' };
  const lower = token.toLowerCase();
  let wildcard = false;
  let body = lower;
  if (lower.startsWith('*.')) {
    wildcard = true;
    body = lower.slice(2);
  }
  if (body.includes('*')) return { error: '通配符仅支持开头的 *. 形式' };
  if (!body) return { error: '通配符缺少域名后缀' };
  if (body.endsWith('.')) body = body.slice(0, -1);
  if (!body) return { error: '域名无效' };
  if (body.length > 253) return { error: '域名长度超过 253' };
  if (body.startsWith('.') || body.endsWith('.') || body.includes('..')) {
    return { error: '域名包含空标签' };
  }
  for (const label of body.split('.')) {
    if (label.length > 63) return { error: '域名标签长度超过 63' };
    if (label.startsWith('-') || label.endsWith('-')) {
      return { error: '域名标签不能以连字符开头或结尾' };
    }
    if (!/^[a-z0-9_-]+$/.test(label)) return { error: `域名包含非法字符: ${label}` };
  }
  return { kind: wildcard ? 'wildcard' : 'exact', value: body };
}

function parseHosts(content: string): { entries: ParsedEntry[]; errors: RuleLineError[] } {
  const entries: ParsedEntry[] = [];
  const errors: RuleLineError[] = [];
  const lines = content.split('\n');
  lines.forEach((raw, index) => {
    const line = index + 1;
    const code = raw.split('#')[0].trim();
    if (!code) return;
    const tokens = code.split(/\s+/);
    // CNAME rule: `source CNAME target` (exact domains only). / CNAME 规则：精确域名。
    if (tokens.length >= 2 && tokens[1].toLowerCase() === 'cname') {
      if (tokens.length !== 3) {
        errors.push({ line, message: 'CNAME 规则格式应为: 域名 CNAME 目标域名', raw });
        return;
      }
      const source = normalizeDomain(tokens[0]);
      if ('error' in source) {
        errors.push({ line, message: `${source.error}: ${tokens[0]}`, raw });
        return;
      }
      const target = normalizeDomain(tokens[2]);
      if ('error' in target) {
        errors.push({ line, message: `${target.error}: ${tokens[2]}`, raw });
        return;
      }
      if (source.kind !== 'exact' || target.kind !== 'exact') {
        errors.push({ line, message: 'CNAME 规则仅支持精确域名（不支持通配符）', raw });
        return;
      }
      if (source.value === target.value) {
        errors.push({ line, message: 'CNAME 目标不能与源域名相同', raw });
        return;
      }
      entries.push({
        line,
        kind: 'exact',
        value: source.value,
        ip: null,
        cname: target.value,
      });
      return;
    }
    const ip = tokens[0];
    if (!isValidIp(ip)) {
      errors.push({ line, message: `无效的 IP 地址: ${ip}`, raw });
      return;
    }
    const patterns: { kind: 'exact' | 'wildcard'; value: string }[] = [];
    let lineError: string | null = null;
    for (const token of tokens.slice(1)) {
      const normalized = normalizeDomain(token);
      if ('error' in normalized) {
        lineError = `${normalized.error}: ${token}`;
        break;
      }
      patterns.push(normalized);
    }
    if (lineError) {
      errors.push({ line, message: lineError, raw });
      return;
    }
    if (patterns.length === 0) {
      errors.push({ line, message: '缺少域名', raw });
      return;
    }
    for (const pattern of patterns) {
      entries.push({
        line,
        kind: pattern.kind,
        value: pattern.value,
        ip,
        cname: null,
      });
    }
  });
  return { entries, errors };
}

interface RuleSource {
  key: string;
  /** Item whose editor shows the diagnostics. */
  id: string;
  name: string;
  kind: 'environment' | 'general' | 'shared';
  team: boolean;
  enabled: boolean;
  entries: ParsedEntry[];
}

function ruleSources(config: AppConfig): RuleSource[] {
  const own = config.groups.map((group) => ({
    key: group.id,
    id: group.id,
    name: group.name,
    kind: group.kind,
    team: false,
    enabled: group.enabled,
    entries: parseHosts(group.content).entries,
  }));
  const team = config.subscriptions.flatMap((sub) => {
    const { entries } = parseHosts(sub.content);
    const sections = parseTeamSections(sub.content);
    const base = { id: sub.id, team: true, enabled: sub.enabled };
    return [
      ...sections.environments.map((name) => ({
        ...base,
        key: `${sub.id}::${name}`,
        name,
        kind: 'environment' as const,
        entries: entries.filter((entry) => sections.environmentAt(entry.line) === name),
      })),
      {
        ...base,
        key: sub.id,
        name: sub.name,
        kind: 'shared' as const,
        entries: entries.filter((entry) => sections.environmentAt(entry.line) === null),
      },
    ];
  });
  return [...own, ...team];
}

function teamEnvironments(config: AppConfig): TeamEnvironment[] {
  return config.subscriptions
    .filter((sub) => sub.enabled)
    .flatMap((sub) =>
      parseTeamSections(sub.content).environments.map((name) => ({
        id: `${sub.id}::${name}`,
        name,
        subscriptionId: sub.id,
        subscriptionName: sub.name,
      })),
    );
}

/** Highest priority first: own environment, own general rules, team environment, team shared. */
function activeRuleSources(config: AppConfig, envId = config.activeEnvGroup): RuleSource[] {
  const sources = ruleSources(config).filter((source) => source.enabled);
  const environment = sources.filter(
    (source) => source.kind === 'environment' && source.key === envId,
  );
  return [
    ...environment.filter((source) => !source.team),
    ...config.activeGeneralGroups.flatMap((id) =>
      sources.filter((source) => source.kind === 'general' && source.key === id),
    ),
    ...environment.filter((source) => source.team),
    ...sources.filter((source) => source.kind === 'shared'),
  ];
}

function analyzeConfig(config: AppConfig): GroupDiagnostics[] {
  const result = new Map<string, GroupDiagnostics>();
  for (const { id, content, team } of [
    ...config.groups.map((group) => ({ ...group, team: false })),
    ...config.subscriptions.map((sub) => ({ ...sub, team: true })),
  ]) {
    const errors = [...parseHosts(content).errors, ...(team ? parseTeamSections(content).errors : [])];
    errors.sort((a, b) => a.line - b.line);
    result.set(id, { groupId: id, errors, conflicts: [], exceptions: [] });
  }
  const active = activeRuleSources(config);
  const winners = new Map<string, { source: RuleSource; rank: number; entry: ParsedEntry }>();
  active.forEach((source, rank) => {
    for (const entry of source.entries) {
      const key = `${entry.kind}:${entry.value}`;
      const winner = winners.get(key);
      if (!winner) {
        winners.set(key, { source, rank, entry });
        continue;
      }
      const sameSource = winner.source.key === source.key;
      const mixed = entry.kind === 'exact' && !winner.entry.cname !== !entry.cname;
      if (sameSource && !mixed) continue;
      result.get(source.id)?.conflicts.push({
        groupId: source.id,
        line: entry.line,
        pattern: entry.kind === 'wildcard' ? `*.${entry.value}` : entry.value,
        overriddenByGroupId: winner.source.id,
        overriddenBy: sameSource ? '同分组重复定义' : winner.source.name,
      });
    }
  });
  const all = [...winners.values()];
  for (const wildcard of all.filter((item) => item.entry.kind === 'wildcard')) {
    const escaped = all
      .filter(
        (item) =>
          item.entry.kind === 'exact' &&
          item.rank > wildcard.rank &&
          item.entry.value.endsWith(`.${wildcard.entry.value}`),
      )
      .sort((a, b) => a.entry.value.localeCompare(b.entry.value));
    if (escaped.length === 0) continue;
    result.get(wildcard.source.id)?.exceptions.push({
      line: wildcard.entry.line,
      pattern: `*.${wildcard.entry.value}`,
      domains: escaped.slice(0, 3).map((item) => item.entry.value),
      total: escaped.length,
      groupName: [...new Set(escaped.slice(0, 3).map((item) => item.source.name))].join('、'),
    });
  }
  return [...result.values()].filter(
    (diag) => diag.errors.length + diag.conflicts.length + diag.exceptions.length > 0,
  );
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

function defaultConfig(): AppConfig {
  return {
    dnsPort: 53,
    bindLoopback: true,
    preferredLanIp: null,
    ttlSeconds: 1,
    upstreamTimeoutMs: 2000,
    maxInflightUpstreams: 1024,
    raceUpstreams: false,
    upstreams: [],
    publicFallback: ['223.5.5.5', '119.29.29.29'],
    conditionalForwarders: [{ suffix: 'corp.internal', upstreams: ['10.0.0.2'] }],
    internalDomains: [],
    aclEnabled: true,
    pairedOnly: false,
    pairedDevices: [],
    rateLimitQps: 200,
    diagHttpPort: 5380,
    autoStart: true,
    subscriptionTimeoutMs: 10000,
    deviceEnvBindings: [],
    subscriptions: [
      {
        id: 'sub-team',
        name: '团队公共规则（示例）',
        url: 'https://example.com/team-hosts.txt',
        token: null,
        enabled: true,
        intervalSecs: 300,
        content:
          '10.20.0.1 sub.dev.com\n10.20.0.2 *.sub.dev.com\n\n#! environment 联调\n10.20.1.1 api.dev.com\n10.20.1.2 *.dev.com\n\n#! environment 压测\n10.20.2.1 api.dev.com\n10.20.2.2 *.dev.com\n',
        etag: null,
        lastCheckedMs: null,
        lastSuccessMs: null,
        lastError: null,
        lastChangedMs: null,
        pendingDiff: null,
        pendingContent: null,
      },
    ],
    activeEnvGroup: 'env-dev',
    activeGeneralGroups: ['gen-base', 'gen-extra'],
    groups: [
      {
        id: 'env-dev',
        name: '开发环境',
        kind: 'environment',
        enabled: true,
        content:
          '# 开发环境（示例数据）\n10.0.0.10 api.dev.com\n10.0.0.11 *.dev.com\nfd00::10 v6.dev.com\n10.0.0.12 dual.dev.com\nfd00::12 dual.dev.com\na.test.com CNAME b.prod.com\n10.0.0.20 b.prod.com\n',
      },
      {
        id: 'env-test',
        name: '测试环境',
        kind: 'environment',
        enabled: true,
        content: '10.0.1.10 api.dev.com\n10.0.1.11 *.dev.com\n',
      },
      {
        id: 'env-pre',
        name: '预发环境',
        kind: 'environment',
        enabled: true,
        content: '10.0.2.10 api.dev.com\n10.0.2.11 *.dev.com\n',
      },
      {
        id: 'gen-base',
        name: '基础公共规则',
        kind: 'general',
        enabled: true,
        content: '10.8.8.8 api.dev.com\n10.8.8.9 exact.dev.com\n',
      },
      {
        id: 'gen-extra',
        name: '埋点与监控',
        kind: 'general',
        enabled: true,
        content: '10.9.9.9 metrics.dev.com\n# 下面这行 IP 非法：仅标红并跳过，不影响其余规则\nnot-an-ip example.com\n',
      },
    ],
  };
}

const interfaces: NetInterface[] = [
  { name: 'en0', ip: '192.168.1.23', isLoopback: false, isLan: true },
  { name: 'en1', ip: '10.1.2.3', isLoopback: false, isLan: true },
  { name: 'lo0', ip: '127.0.0.1', isLoopback: true, isLan: false },
];

class MockBackend implements Bridge {
  private config: AppConfig = defaultConfig();
  private service: ServiceStatus = {
    state: 'running',
    port: 53,
    bindIps: ['192.168.1.23', '127.0.0.1'],
    diagPort: 5380,
  };
  private selectedLanIp = '192.168.1.23';
  private resolverDomains: string[] = [];
  private globalTakeoverActive = false;
  private dnsRecoveryNotice: string | null = null;
  private diagnostics = analyzeConfig(this.config);
  private logs: LogRecord[] = [];
  private nextLogId = 1;
  private dropped = 0;
  private streamEnabled = true;
  private subscribers = new Set<(event: CoreEvent) => void>();
  private devices = new Map<string, DeviceInfo>();
  private probes: ClientProbe[] = [];
  private serviceInstalled = false;
  private totals = { total: 0, hits: 0, blocked: 0, upstream: 0, windowCount: 0, qps: 0 };
  private logTimer: ReturnType<typeof setInterval> | null = null;
  private metricsTimer: ReturnType<typeof setInterval> | null = null;

  constructor() {
    this.seedDevices();
    this.seedLogs();
  }

  private seedDevices() {
    const now = Date.now();
    for (const [ip, count, domain] of [
      ['192.168.1.50', 42, 'api.dev.com'],
      ['192.168.1.77', 17, 'metrics.dev.com'],
    ] as const) {
      this.devices.set(ip, {
        ip,
        queryCount: count,
        firstSeenMs: now - 120_000,
        lastSeenMs: now - 1000,
        lastDomain: domain,
      });
    }
  }

  private seedLogs() {
    const base = Date.now() - 12_000;
    const samples: Array<Partial<LogRecord> & { domain: string; action: LogRecord['action'] }> = [
      { domain: 'api.dev.com', action: 'rule', hit: true, group: '开发环境', detail: 'api.dev.com', result: ['10.0.0.10'], qtype: 'A' },
      { domain: 'foo.dev.com', action: 'rule', hit: true, group: '开发环境', detail: '*.dev.com', result: ['10.0.0.11'], qtype: 'A' },
      { domain: 'api.dev.com', action: 'rule', hit: true, group: '开发环境', detail: 'api.dev.com', result: ['NODATA'], qtype: 'HTTPS', rcode: 'NOERROR' },
      { domain: 'metrics.dev.com', action: 'rule', hit: true, group: '埋点与监控', detail: 'metrics.dev.com', result: ['10.9.9.9'], qtype: 'A' },
      { domain: 'github.com', action: 'upstream', hit: false, detail: '上游 223.5.5.5', result: ['140.82.112.3'], qtype: 'A' },
      { domain: 'exact.dev.com', action: 'rule', hit: true, group: '基础公共规则', detail: 'exact.dev.com', result: ['10.8.8.9'], qtype: 'A' },
      { domain: 'dual.dev.com', action: 'rule', hit: true, group: '开发环境', detail: 'dual.dev.com', result: ['fd00::12'], qtype: 'AAAA' },
      { domain: 'registry.npmjs.org', action: 'upstream', hit: false, detail: '上游 10.0.0.2', result: ['104.16.24.34'], qtype: 'A' },
    ];
    samples.forEach((sample, index) => {
      const record: LogRecord = {
        id: this.nextLogId++,
        tsMs: base + index * 1300,
        source: index % 2 === 0 ? '192.168.1.50' : '192.168.1.77',
        protocol: index % 3 === 0 ? 'TCP' : 'UDP',
        domain: sample.domain,
        qtype: sample.qtype ?? 'A',
        action: sample.action,
        hit: sample.hit ?? false,
        group: sample.group ?? null,
        detail: sample.detail ?? '',
        result: sample.result ?? [],
        rcode: sample.rcode ?? 'NOERROR',
        elapsedUs: 120 + index * 37,
      };
      this.logs.push(record);
      this.totals.total += 1;
      if (record.hit) this.totals.hits += 1;
      if (record.action === 'upstream') this.totals.upstream += 1;
    });
  }

  private metricsSnapshot(): MetricsSnapshot {
    const total = this.totals.total;
    return {
      qps: this.totals.qps,
      totalQueries: total,
      hits: this.totals.hits,
      hitRate: total > 0 ? this.totals.hits / total : 0,
      blocked: this.totals.blocked,
      upstreamQueries: this.totals.upstream,
      droppedLogs: this.dropped,
      activeDevices: this.devices.size,
    };
  }

  private snapshot(): StateSnapshot {
    return {
      coreVersion: '0.1.0',
      ipcVersion: '2',
      config: clone(this.config),
      service: clone(this.service),
      metrics: this.metricsSnapshot(),
      devices: Array.from(this.devices.values()).sort((a, b) => b.lastSeenMs - a.lastSeenMs),
      probes: clone(this.probes),
      teamEnvironments: teamEnvironments(this.config),
      interfaces: clone(interfaces),
      selectedLanIp: this.selectedLanIp,
      diagPort: this.service.state === 'running' ? this.service.diagPort : this.config.diagHttpPort,
      droppedLogs: this.dropped,
      diagnostics: clone(this.diagnostics),
      resolverDomains: [...this.resolverDomains],
      dhcpDns: ['10.0.0.2', '223.5.5.5'],
      hostname: 'macbook-pro.local',
      globalTakeoverActive: this.globalTakeoverActive,
      dnsRecoveryNotice: this.dnsRecoveryNotice,
    };
  }

  private emit(event: CoreEvent) {
    if (event.type === 'logBatch' && !this.streamEnabled) return;
    for (const subscriber of this.subscribers) {
      try {
        subscriber(event);
      } catch {
        // ignore subscriber errors in mock
      }
    }
  }

  private emitState() {
    this.emit({ type: 'state', state: this.snapshot() });
  }

  private startTimers() {
    if (this.logTimer === null) {
      this.logTimer = setInterval(() => this.generateLogs(), 650);
    }
    if (this.metricsTimer === null) {
      this.metricsTimer = setInterval(() => {
        this.totals.qps = this.totals.windowCount;
        this.totals.windowCount = 0;
        this.emit({
          type: 'metrics',
          metrics: this.metricsSnapshot(),
          devices: Array.from(this.devices.values()),
          droppedLogs: this.dropped,
          probes: clone(this.probes),
        });
      }, 1000);
    }
  }

  private lookup(
    domain: string,
    sourceIp?: string,
  ): { kind: 'exact' | 'wildcard'; value: string; ip: string; group: RuleSource } | null {
    // Device-bound environment overrides the global environment. / 设备绑定环境覆盖全局环境。
    const binding = sourceIp
      ? (this.config.deviceEnvBindings ?? []).find((item) => item.ip === sourceIp)
      : undefined;
    const boundEnv = ruleSources(this.config).find(
      (source) =>
        source.kind === 'environment' && source.enabled && source.key === binding?.envGroupId,
    );
    const active = activeRuleSources(this.config, boundEnv?.key ?? this.config.activeEnvGroup);
    const exact = new Map<string, { entry: ParsedEntry; group: RuleSource }>();
    const wildcards: Array<{ value: string; ip: string; group: RuleSource }> = [];
    for (const group of active) {
      for (const entry of group.entries) {
        if (entry.kind === 'exact') {
          if (!exact.has(entry.value)) exact.set(entry.value, { entry, group });
        } else if (entry.ip) {
          wildcards.push({ value: entry.value, ip: entry.ip, group });
        }
      }
    }
    // Follow CNAME chains with depth and cycle protection. / 带深度与循环保护的 CNAME 链解析。
    let current = domain;
    let hops = 0;
    let firstMatch: { value: string; group: RuleSource } | null = null;
    const visited = new Set<string>([current]);
    while (hops <= 8) {
      const hit = exact.get(current);
      if (!hit) break;
      if (!firstMatch) firstMatch = { value: current, group: hit.group };
      if (hit.entry.cname) {
        if (visited.has(hit.entry.cname)) return null;
        visited.add(hit.entry.cname);
        current = hit.entry.cname;
        hops += 1;
        continue;
      }
      if (hit.entry.ip) {
        return {
          kind: 'exact',
          value: firstMatch.value,
          ip: hit.entry.ip,
          group: firstMatch.group,
        };
      }
      break;
    }
    if (firstMatch) return null;
    wildcards.sort((a, b) => b.value.length - a.value.length);
    for (const wildcard of wildcards) {
      if (domain.endsWith(`.${wildcard.value}`)) {
        return { kind: 'wildcard', value: wildcard.value, ip: wildcard.ip, group: wildcard.group };
      }
    }
    return null;
  }

  private generateLogs() {
    const domainPool = [
      'api.dev.com',
      'foo.dev.com',
      'dual.dev.com',
      'v6.dev.com',
      'metrics.dev.com',
      'exact.dev.com',
      'github.com',
      'registry.npmjs.org',
    ];
    const qtypes = ['A', 'A', 'A', 'AAAA', 'HTTPS', 'TXT'];
    const sourcePool = ['192.168.1.50', '192.168.1.77'];
    const count = Math.random() < 0.25 ? 2 : 1;
    const records: LogRecord[] = [];
    const now = Date.now();
    for (let i = 0; i < count; i += 1) {
      const domain = domainPool[Math.floor(Math.random() * domainPool.length)];
      const qtype = qtypes[Math.floor(Math.random() * qtypes.length)];
      const source = sourcePool[Math.floor(Math.random() * sourcePool.length)];
      const matched = this.lookup(domain, source);
      let record: LogRecord;
      if (matched && ['A', 'AAAA', 'HTTPS', 'SVCB'].includes(qtype)) {
        let result: string[] = ['NODATA'];
        if (qtype === 'A' && !matched.ip.includes(':')) result = [matched.ip];
        if (qtype === 'AAAA' && matched.ip.includes(':')) result = [matched.ip];
        if (matched.ip.includes(':')) {
          result = qtype === 'AAAA' ? [matched.ip] : ['NODATA'];
        }
        record = {
          id: this.nextLogId++,
          tsMs: now,
          source,
          protocol: 'UDP',
          domain,
          qtype,
          action: 'rule',
          hit: true,
          group: matched.group.name,
          detail: matched.kind === 'wildcard' ? `*.${matched.value}` : matched.value,
          result,
          rcode: 'NOERROR',
          elapsedUs: 60 + Math.floor(Math.random() * 900),
        };
        this.totals.hits += 1;
      } else {
        const nx = domain === 'missing.dev.com';
        record = {
          id: this.nextLogId++,
          tsMs: now,
          source,
          protocol: Math.random() < 0.15 ? 'TCP' : 'UDP',
          domain,
          qtype,
          action: 'upstream',
          hit: false,
          group: null,
          detail: `上游 ${Math.random() < 0.5 ? '10.0.0.2' : '223.5.5.5'}`,
          result: nx ? [] : [qtype === 'AAAA' ? '2606:50c0:8000::153' : '140.82.112.3'],
          rcode: nx ? 'NXDOMAIN' : 'NOERROR',
          elapsedUs: 1800 + Math.floor(Math.random() * 24_000),
        };
        this.totals.upstream += 1;
      }
      this.totals.total += 1;
      this.totals.windowCount += 1;
      this.logs.push(record);
      if (this.logs.length > 10_000) this.logs.splice(0, this.logs.length - 10_000);
      const device = this.devices.get(source);
      if (device) {
        device.queryCount += 1;
        device.lastSeenMs = now;
        device.lastDomain = domain;
      }
      records.push(record);
    }
    this.emit({ type: 'logBatch', records, dropped: this.dropped });
  }

  async getConnection() {
    return { connected: true, message: null };
  }

  async getState() {
    return this.snapshot();
  }

  async getLogs() {
    return clone(this.logs);
  }

  async saveConfig(config: AppConfig) {
    this.config = clone(config);
    const envIds = new Set(
      ruleSources(this.config)
        .filter((source) => source.kind === 'environment')
        .map((source) => source.key),
    );
    const seenIps = new Set<string>();
    this.config.deviceEnvBindings = (this.config.deviceEnvBindings ?? []).filter((binding) => {
      if (!envIds.has(binding.envGroupId) || seenIps.has(binding.ip)) return false;
      seenIps.add(binding.ip);
      return true;
    });
    this.diagnostics = analyzeConfig(this.config);
    if (this.config.preferredLanIp) {
      const iface = interfaces.find((item) => item.isLan && item.ip === this.config.preferredLanIp);
      if (iface) this.selectedLanIp = iface.ip;
    }
    if (this.service.state === 'running') {
      this.service = {
        state: 'running',
        port: this.config.dnsPort,
        bindIps: this.config.bindLoopback
          ? [this.selectedLanIp, '127.0.0.1']
          : [this.selectedLanIp],
        diagPort: this.service.diagPort,
      };
    }
    this.emitState();
    return this.snapshot();
  }

  async startService() {
    if (this.service.state !== 'running') {
      this.service = {
        state: 'running',
        port: this.config.dnsPort,
        bindIps: this.config.bindLoopback
          ? [this.selectedLanIp, '127.0.0.1']
          : [this.selectedLanIp],
        diagPort: this.config.diagHttpPort,
      };
      this.emitState();
    }
    return this.snapshot();
  }

  async stopService() {
    this.service = { state: 'stopped' };
    this.emitState();
    return this.snapshot();
  }

  async clearLogs() {
    this.logs = [];
  }

  async setLogStream(enabled: boolean) {
    this.streamEnabled = enabled;
  }

  async readSystemHosts() {
    return [
      '##',
      '# Host Database',
      '##',
      '127.0.0.1\tlocalhost',
      '255.255.255.255\tbroadcasthost',
      '::1             localhost',
      '10.0.0.30\tlegacy-api.internal',
    ].join('\n');
  }

  async applyResolver(domains: string[]) {
    this.resolverDomains = domains.map((item) =>
      item.trim().toLowerCase().replace(/^\*\./, '').replace(/\.$/, ''),
    );
    this.emitState();
    return this.snapshot();
  }

  async removeResolver() {
    this.resolverDomains = [];
    this.emitState();
    return this.snapshot();
  }

  private computeDiff(oldContent: string, newContent: string, firstFetch: boolean): SubscriptionDiff {
    const lines = (text: string) =>
      text
        .split('\n')
        .map((line) => line.trim())
        .filter((line) => line.length > 0);
    const count = (items: string[]) => {
      const map = new Map<string, number>();
      for (const item of items) map.set(item, (map.get(item) ?? 0) + 1);
      return map;
    };
    const oldLines = lines(oldContent);
    const newLines = lines(newContent);
    const oldCounts = count(oldLines);
    const newCounts = count(newLines);
    const added: string[] = [];
    const seenNew = new Map<string, number>();
    for (const line of newLines) {
      const allowed = oldCounts.get(line) ?? 0;
      const seen = seenNew.get(line) ?? 0;
      if (seen >= allowed) added.push(line);
      seenNew.set(line, seen + 1);
    }
    const removed: string[] = [];
    const seenOld = new Map<string, number>();
    for (const line of oldLines) {
      const allowed = newCounts.get(line) ?? 0;
      const seen = seenOld.get(line) ?? 0;
      if (seen >= allowed) removed.push(line);
      seenOld.set(line, seen + 1);
    }
    return { firstFetch, added, removed, fetchedAtMs: Date.now() };
  }

  private simulateSubscriptionFetch(sub: RemoteSubscription): void {
    if (!sub.url.startsWith('https://') && !sub.url.startsWith('http://localhost')) {
      throw new Error('订阅 URL 必须使用 HTTPS');
    }
    const now = Date.now();
    const firstFetch = sub.lastSuccessMs === null;
    const extraLine = `10.20.0.${10 + Math.floor(Math.random() * 200)} fetched.sub.dev.com`;
    const nextContent =
      firstFetch && !sub.content
        ? '10.20.0.1 sub.dev.com\n10.20.0.2 *.sub.dev.com\n'
        : `${sub.content}${sub.content.endsWith('\n') || sub.content === '' ? '' : '\n'}${extraLine}\n`;
    sub.lastCheckedMs = now;
    sub.lastSuccessMs = now;
    sub.lastError = null;
    sub.etag = `"mock-${now}"`;
    if (nextContent !== sub.content) {
      const diff = this.computeDiff(sub.content, nextContent, firstFetch);
      sub.lastChangedMs = now;
      sub.pendingDiff = diff;
      sub.pendingContent = nextContent;
    }
  }

  async fetchSubscription(id: string) {
    const sub = this.config.subscriptions.find((item) => item.id === id);
    if (!sub) throw new Error(`订阅不存在: ${id}`);
    try {
      this.simulateSubscriptionFetch(sub);
    } catch (error) {
      sub.lastCheckedMs = Date.now();
      sub.lastError = error instanceof Error ? error.message : String(error);
      this.diagnostics = analyzeConfig(this.config);
      this.emitState();
      throw error;
    }
    this.diagnostics = analyzeConfig(this.config);
    this.emitState();
    return this.snapshot();
  }

  async acknowledgeSubscriptionDiff(id: string, fetchedAtMs: number) {
    const sub = this.config.subscriptions.find((item) => item.id === id);
    if (!sub) throw new Error(`订阅不存在: ${id}`);
    if (sub.pendingDiff && sub.pendingDiff.fetchedAtMs !== fetchedAtMs) {
      throw new Error('订阅内容已再次更新，请重新审计后确认');
    }
    sub.content = sub.pendingContent ?? sub.content;
    sub.pendingDiff = null;
    sub.pendingContent = null;
    this.diagnostics = analyzeConfig(this.config);
    this.emitState();
    return this.snapshot();
  }

  async enableGlobalTakeover() {
    if (this.config.dnsPort !== 53) {
      throw new Error('全局接管要求 DNS 端口为 53，请先在设置中修改端口');
    }
    if (!this.config.bindLoopback) {
      throw new Error('全局接管要求开启回环监听 (127.0.0.1)');
    }
    if (this.service.state !== 'running') {
      throw new Error('请先启动 DNS 服务再启用全局接管');
    }
    this.globalTakeoverActive = true;
    this.dnsRecoveryNotice = null;
    this.emitState();
    return this.snapshot();
  }

  async disableGlobalTakeover() {
    this.globalTakeoverActive = false;
    this.emitState();
    return this.snapshot();
  }

  async resetSystemDns() {
    this.globalTakeoverActive = false;
    this.resolverDomains = [];
    this.dnsRecoveryNotice = null;
    this.emitState();
    return this.snapshot();
  }

  async acknowledgeRecovery() {
    this.dnsRecoveryNotice = null;
    this.emitState();
    return this.snapshot();
  }

  async getSystemService() {
    return {
      installed: this.serviceInstalled,
      canInstall: true,
      appVersion: '0.1.0',
      ipcVersion: '2',
    };
  }

  async installSystemService() {
    await new Promise((resolve) => setTimeout(resolve, 600));
    this.serviceInstalled = true;
    this.config.dnsPort = 53;
    this.service = { state: 'stopped' };
    await this.startService();
  }

  async uninstallSystemService() {
    await new Promise((resolve) => setTimeout(resolve, 600));
    this.serviceInstalled = false;
    this.emitState();
    return null;
  }

  async subscribeEvents(handlers: EventHandlers) {
    // Its own function each time: strict mode subscribes twice with one handler.
    const subscriber = (event: CoreEvent) => handlers.onEvent(event);
    this.subscribers.add(subscriber);
    this.startTimers();
    return () => {
      this.subscribers.delete(subscriber);
    };
  }

  async onCoreStatus() {
    return () => {};
  }

  async onLogsResumed() {
    return () => {};
  }
}

export const mockBridge: Bridge = new MockBackend();
