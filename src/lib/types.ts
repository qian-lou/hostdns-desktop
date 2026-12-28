export type IpAddr = string;
export type GroupKind = 'environment' | 'general';

export interface RuleGroup {
  id: string;
  name: string;
  kind: GroupKind;
  enabled: boolean;
  content: string;
}

export interface ConditionalForwarder {
  suffix: string;
  upstreams: IpAddr[];
}

export interface DeviceEnvBinding {
  ip: IpAddr;
  envGroupId: string;
}

export interface SubscriptionDiff {
  firstFetch: boolean;
  added: string[];
  removed: string[];
  fetchedAtMs: number;
}

export interface RemoteSubscription {
  id: string;
  name: string;
  url: string;
  token: string | null;
  enabled: boolean;
  intervalSecs: number;
  content: string;
  etag: string | null;
  lastCheckedMs: number | null;
  lastSuccessMs: number | null;
  lastError: string | null;
  lastChangedMs: number | null;
  pendingDiff: SubscriptionDiff | null;
  pendingContent: string | null;
}

export interface AppConfig {
  dnsPort: number;
  bindLoopback: boolean;
  preferredLanIp: IpAddr | null;
  ttlSeconds: number;
  upstreamTimeoutMs: number;
  maxInflightUpstreams: number;
  raceUpstreams: boolean;
  upstreams: IpAddr[];
  publicFallback: IpAddr[];
  conditionalForwarders: ConditionalForwarder[];
  internalDomains: string[];
  aclEnabled: boolean;
  pairedOnly: boolean;
  pairedDevices: IpAddr[];
  rateLimitQps: number;
  diagHttpPort: number;
  autoStart: boolean;
  subscriptionTimeoutMs: number;
  subscriptions: RemoteSubscription[];
  activeEnvGroup: string | null;
  activeGeneralGroups: string[];
  deviceEnvBindings: DeviceEnvBinding[];
  groups: RuleGroup[];
}

export interface RuleLineError {
  line: number;
  message: string;
  raw: string;
}

export interface ConflictInfo {
  groupId: string;
  line: number;
  pattern: string;
  overriddenByGroupId: string;
  overriddenBy: string;
}

/** Domains a wildcard rule does not cover because another group defines them exactly. */
export interface WildcardException {
  line: number;
  pattern: string;
  domains: string[];
  total: number;
  groupName: string;
}

export interface GroupDiagnostics {
  groupId: string;
  errors: RuleLineError[];
  conflicts: ConflictInfo[];
  exceptions: WildcardException[];
}

export interface NetInterface {
  name: string;
  ip: IpAddr;
  isLoopback: boolean;
  isLan: boolean;
}

export interface PortConflict {
  port: number;
  protocol: string;
  pid: number | null;
  processName: string | null;
  command: string | null;
  message: string;
}

export type ServiceStatus =
  | { state: 'stopped' }
  | { state: 'running'; port: number; bindIps: IpAddr[]; diagPort: number }
  | { state: 'error'; message: string; conflicts: PortConflict[]; permissionDenied: boolean };

export type LogAction = 'rule' | 'upstream' | 'blocked' | 'error';

export interface LogRecord {
  id: number;
  tsMs: number;
  source: IpAddr;
  protocol: string;
  domain: string;
  qtype: string;
  action: LogAction;
  hit: boolean;
  group: string | null;
  detail: string;
  result: string[];
  rcode: string;
  elapsedUs: number;
}

export interface MetricsSnapshot {
  qps: number;
  totalQueries: number;
  hits: number;
  hitRate: number;
  blocked: number;
  upstreamQueries: number;
  droppedLogs: number;
  activeDevices: number;
}

export interface DeviceInfo {
  ip: IpAddr;
  queryCount: number;
  firstSeenMs: number;
  lastSeenMs: number;
  lastDomain: string | null;
}

/** How far a device got while connecting. */
export interface ClientProbe {
  ip: IpAddr;
  pageMs: number | null;
  dnsOkMs: number | null;
  blockedMs: number | null;
}

/** An environment delivered by a subscription. */
export interface TeamEnvironment {
  id: string;
  name: string;
  subscriptionId: string;
  subscriptionName: string;
}

export interface SystemServiceInfo {
  installed: boolean;
  canInstall: boolean;
  appVersion: string;
  ipcVersion: string;
}

export interface StateSnapshot {
  coreVersion: string;
  ipcVersion: string;
  config: AppConfig;
  service: ServiceStatus;
  metrics: MetricsSnapshot;
  devices: DeviceInfo[];
  probes: ClientProbe[];
  teamEnvironments: TeamEnvironment[];
  interfaces: NetInterface[];
  selectedLanIp: IpAddr | null;
  diagPort: number;
  droppedLogs: number;
  diagnostics: GroupDiagnostics[];
  resolverDomains: string[];
  dhcpDns: IpAddr[];
  hostname: string;
  globalTakeoverActive: boolean;
  dnsRecoveryNotice: string | null;
}

export type CoreEvent =
  | { type: 'logBatch'; records: LogRecord[]; dropped: number }
  | { type: 'state'; state: StateSnapshot }
  | {
      type: 'metrics';
      metrics: MetricsSnapshot;
      devices: DeviceInfo[];
      droppedLogs: number;
      probes: ClientProbe[];
    };

export interface ConnectionInfo {
  connected: boolean;
  message: string | null;
}

export type ThemeMode = 'light' | 'dark';
