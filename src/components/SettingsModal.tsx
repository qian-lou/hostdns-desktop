import { useEffect, useId, useState } from 'react';
import { Slot } from '@radix-ui/react-slot';
import {
  CloudDownload,
  Laptop,
  Network,
  Plus,
  RefreshCw,
  Settings2,
  ShieldCheck,
  Trash2,
} from 'lucide-react';
import type {
  AppConfig,
  RemoteSubscription,
  StateSnapshot,
  SystemServiceInfo,
} from '@/lib/types';
import { cn, formatTime, newId } from '@/lib/utils';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Card } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { ScrollArea } from '@/components/ui/scroll-area';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Separator } from '@/components/ui/separator';
import { Switch } from '@/components/ui/switch';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { Textarea } from '@/components/ui/textarea';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';

/** Select items cannot have an empty value. / 下拉选项不能使用空值。 */
const AUTO_INTERFACE = 'auto';

export type SettingsTab = 'basic' | 'upstream' | 'security' | 'subscriptions' | 'resolver';

interface SettingsModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  snapshot: StateSnapshot;
  initialTab?: SettingsTab;
  systemService: SystemServiceInfo | null;
  serviceOutdated: boolean;
  serviceBusy: boolean;
  onInstallService: () => void;
  onUninstallService: () => void;
  /** Applies the form to the latest config; resolves to whether it was saved. */
  onSave: (updater: (config: AppConfig) => AppConfig) => Promise<boolean>;
  onApplyResolver: (domains: string[]) => Promise<void>;
  onRemoveResolver: () => Promise<void>;
  onFetchSubscription: (id: string) => Promise<void>;
  onEnableGlobalTakeover: () => Promise<void>;
  onDisableGlobalTakeover: () => Promise<void>;
  onResetSystemDns: () => Promise<void>;
  onToast: (message: string, tone?: 'info' | 'error' | 'success') => void;
}

interface ConditionalRow {
  suffix: string;
  upstreams: string;
}

interface FormState {
  dnsPort: string;
  diagHttpPort: string;
  ttlSeconds: string;
  bindLoopback: boolean;
  preferredLanIp: string;
  autoStart: boolean;
  raceUpstreams: boolean;
  upstreamsText: string;
  publicFallbackText: string;
  conditional: ConditionalRow[];
  internalDomainsText: string;
  aclEnabled: boolean;
  pairedOnly: boolean;
  pairedDevicesText: string;
  rateLimitQps: string;
  maxInflightUpstreams: string;
  upstreamTimeoutMs: string;
  resolverText: string;
  subscriptionTimeoutMs: string;
  subscriptions: RemoteSubscription[];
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

function parseIpList(text: string): { ips: string[]; invalid: string[] } {
  const tokens = text
    .split(/[\s,]+/)
    .map((token) => token.trim())
    .filter(Boolean);
  const ips: string[] = [];
  const invalid: string[] = [];
  for (const token of tokens) {
    if (isValidIp(token)) ips.push(token);
    else invalid.push(token);
  }
  return { ips, invalid };
}

function parseDomainList(text: string): { domains: string[]; invalid: string[] } {
  const domains: string[] = [];
  const invalid: string[] = [];
  for (const token of text.split(/[\s,]+/).filter(Boolean)) {
    const domain = token.toLowerCase().replace(/^\*\./, '').replace(/\.$/, '');
    if (/^[a-z0-9_-]{1,63}(\.[a-z0-9_-]{1,63})*$/.test(domain)) domains.push(domain);
    else invalid.push(token);
  }
  return { domains: [...new Set(domains)], invalid };
}

function buildForm(snapshot: StateSnapshot): FormState {
  const config = snapshot.config;
  return {
    dnsPort: String(config.dnsPort),
    diagHttpPort: String(config.diagHttpPort),
    ttlSeconds: String(config.ttlSeconds),
    bindLoopback: config.bindLoopback,
    preferredLanIp: config.preferredLanIp ?? '',
    autoStart: config.autoStart,
    raceUpstreams: config.raceUpstreams,
    upstreamsText: config.upstreams.join('\n'),
    publicFallbackText: config.publicFallback.join('\n'),
    conditional: config.conditionalForwarders.map((item) => ({
      suffix: item.suffix,
      upstreams: item.upstreams.join(', '),
    })),
    internalDomainsText: config.internalDomains.join('\n'),
    aclEnabled: config.aclEnabled,
    pairedOnly: config.pairedOnly,
    pairedDevicesText: config.pairedDevices.join('\n'),
    rateLimitQps: String(config.rateLimitQps),
    maxInflightUpstreams: String(config.maxInflightUpstreams),
    upstreamTimeoutMs: String(config.upstreamTimeoutMs),
    resolverText: snapshot.resolverDomains.join('\n'),
    subscriptionTimeoutMs: String(config.subscriptionTimeoutMs),
    subscriptions: config.subscriptions.map((sub) => ({ ...sub })),
  };
}

const TABS: Array<{
  id: SettingsTab;
  label: string;
  description: string;
  icon: React.ComponentType<{ className?: string }>;
}> = [
  {
    id: 'basic',
    label: '通用',
    description: '端口、网卡与启动方式。修改端口或网卡会短暂重启 DNS 服务。',
    icon: Settings2,
  },
  {
    id: 'upstream',
    label: '上游 DNS',
    description: '没有命中规则的域名，会转发到这里的服务器解析。',
    icon: Network,
  },
  {
    id: 'security',
    label: '访问控制',
    description: '限制哪些设备可以使用这台电脑的 DNS。',
    icon: ShieldCheck,
  },
  {
    id: 'subscriptions',
    label: '远程订阅',
    description: '定时获取团队共享的规则，内容变更经你确认后才会生效。',
    icon: CloudDownload,
  },
  {
    id: 'resolver',
    label: '本机解析',
    description: '让这台电脑自身的域名解析也使用 HostDNS。这里的操作立即生效。',
    icon: Laptop,
  },
];

export function SettingsModal({
  open,
  onOpenChange,
  snapshot,
  initialTab = 'basic',
  systemService,
  serviceOutdated,
  serviceBusy,
  onInstallService,
  onUninstallService,
  onSave,
  onApplyResolver,
  onRemoveResolver,
  onFetchSubscription,
  onEnableGlobalTakeover,
  onDisableGlobalTakeover,
  onResetSystemDns,
  onToast,
}: SettingsModalProps) {
  const [tab, setTab] = useState<SettingsTab>(initialTab);
  const [form, setForm] = useState<FormState>(() => buildForm(snapshot));
  const [saving, setSaving] = useState(false);
  const [resolverBusy, setResolverBusy] = useState(false);
  const [takeoverBusy, setTakeoverBusy] = useState(false);
  const [fetchingSubId, setFetchingSubId] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setTab(initialTab);
      setForm(buildForm(snapshot));
      setSaving(false);
      setResolverBusy(false);
      setTakeoverBusy(false);
      setFetchingSubId(null);
    }
    // Reset the form only when the dialog opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialTab]);

  const patch = <K extends keyof FormState>(key: K, value: FormState[K]) => {
    setForm((prev) => ({ ...prev, [key]: value }));
  };

  const handleSave = async () => {
    const errors: string[] = [];
    const dnsPort = Number(form.dnsPort);
    if (!Number.isInteger(dnsPort) || dnsPort < 1 || dnsPort > 65535) {
      errors.push('“DNS 监听端口”需为 1~65535 的整数');
    }
    const diagHttpPort = Number(form.diagHttpPort);
    if (!Number.isInteger(diagHttpPort) || diagHttpPort < 1 || diagHttpPort > 65535) {
      errors.push('“诊断页端口”需为 1~65535 的整数');
    }
    const ttlSeconds = Number(form.ttlSeconds);
    if (!Number.isFinite(ttlSeconds) || ttlSeconds < 0 || ttlSeconds > 60) {
      errors.push('“规则缓存时间”需为 0~60 秒');
    }
    const rateLimitQps = Number(form.rateLimitQps);
    if (!Number.isInteger(rateLimitQps) || rateLimitQps < 1) {
      errors.push('“单设备每秒查询上限”需为正整数');
    }
    const maxInflight = Number(form.maxInflightUpstreams);
    if (!Number.isInteger(maxInflight) || maxInflight < 1) {
      errors.push('“同时转发上限”需为正整数');
    }
    const timeoutMs = Number(form.upstreamTimeoutMs);
    if (!Number.isInteger(timeoutMs) || timeoutMs < 100) {
      errors.push('“上游超时”需为不小于 100 的整数');
    }
    const upstreams = parseIpList(form.upstreamsText);
    if (upstreams.invalid.length > 0) {
      errors.push(`“首选服务器”中有无效 IP：${upstreams.invalid.join(', ')}`);
    }
    const fallback = parseIpList(form.publicFallbackText);
    if (fallback.invalid.length > 0) {
      errors.push(`“备用服务器”中有无效 IP：${fallback.invalid.join(', ')}`);
    }
    const paired = parseIpList(form.pairedDevicesText);
    if (paired.invalid.length > 0) {
      errors.push(`“指定设备”中有无效 IP：${paired.invalid.join(', ')}`);
    }
    const conditional = form.conditional
      .filter((row) => row.suffix.trim() || row.upstreams.trim())
      .map((row) => {
        const suffix = row.suffix.trim().replace(/^\*\./, '').replace(/\.$/, '');
        if (!suffix) errors.push('“按域名指定服务器”中有一行没有填写域名');
        const parsed = parseIpList(row.upstreams);
        if (parsed.invalid.length > 0) {
          errors.push(`${suffix || '未填写域名'} 的服务器中有无效 IP：${parsed.invalid.join(', ')}`);
        }
        if (suffix && parsed.ips.length === 0) {
          errors.push(`请为 ${suffix} 填写至少一个服务器 IP`);
        }
        return { suffix, upstreams: parsed.ips };
      });
    const internal = parseDomainList(form.internalDomainsText);
    if (internal.invalid.length > 0) {
      errors.push(`“内网域名”中有无效域名：${internal.invalid.join(', ')}`);
    }
    const subscriptionTimeoutMs = Number(form.subscriptionTimeoutMs);
    if (
      !Number.isInteger(subscriptionTimeoutMs) ||
      subscriptionTimeoutMs < 100 ||
      subscriptionTimeoutMs > 60000
    ) {
      errors.push('订阅的“请求超时”需为 100~60000 的整数');
    }
    const subscriptions = form.subscriptions.map((sub, index) => {
      const name = sub.name.trim() || `订阅 ${index + 1}`;
      const url = sub.url.trim();
      let urlOk = false;
      if (!url) {
        errors.push(`订阅「${name}」没有填写地址`);
      } else {
        try {
          const parsed = new URL(url);
          urlOk = parsed.protocol === 'https:';
          if (!urlOk) errors.push(`订阅「${name}」的地址必须以 https:// 开头`);
        } catch {
          errors.push(`订阅「${name}」的地址格式不正确`);
        }
      }
      const interval = Number(sub.intervalSecs);
      if (!Number.isInteger(interval) || interval < 5 || interval > 86400) {
        errors.push(`订阅「${name}」的更新间隔需为 5~86400 的整数`);
      }
      return {
        ...sub,
        name,
        url,
        intervalSecs: Number.isFinite(interval)
          ? Math.min(86400, Math.max(5, Math.round(interval)))
          : 300,
      };
    });

    if (errors.length > 0) {
      onToast(errors[0], 'error');
      return;
    }

    // Merge into the latest config so that rule edits not yet saved are kept.
    // 合并到最新配置，保留尚未保存的规则编辑。
    const applyForm = (base: AppConfig): AppConfig => ({
      ...base,
      dnsPort,
      diagHttpPort,
      ttlSeconds: Math.min(60, Math.max(0, Math.round(ttlSeconds))),
      bindLoopback: form.bindLoopback,
      preferredLanIp: form.preferredLanIp || null,
      autoStart: form.autoStart,
      raceUpstreams: form.raceUpstreams,
      upstreams: upstreams.ips,
      publicFallback: fallback.ips,
      conditionalForwarders: conditional,
      internalDomains: internal.domains,
      aclEnabled: form.aclEnabled,
      pairedOnly: form.pairedOnly,
      pairedDevices: paired.ips,
      rateLimitQps,
      maxInflightUpstreams: maxInflight,
      upstreamTimeoutMs: timeoutMs,
      subscriptionTimeoutMs,
      subscriptions: subscriptions.map((sub) => ({
        ...(base.subscriptions.find((item) => item.id === sub.id) ?? sub),
        name: sub.name,
        url: sub.url,
        token: sub.token?.trim() || null,
        enabled: sub.enabled,
        intervalSecs: sub.intervalSecs,
      })),
    });
    setSaving(true);
    try {
      if (await onSave(applyForm)) onOpenChange(false);
    } finally {
      setSaving(false);
    }
  };

  const handleApplyResolver = async () => {
    const domains = form.resolverText
      .split(/[\s,]+/)
      .map((item) => item.trim())
      .filter(Boolean);
    if (domains.length === 0) {
      onToast('请填写至少一个域名，例如 dev.com', 'error');
      return;
    }
    setResolverBusy(true);
    try {
      await onApplyResolver(domains);
    } finally {
      setResolverBusy(false);
    }
  };

  const handleRemoveResolver = async () => {
    setResolverBusy(true);
    try {
      await onRemoveResolver();
    } finally {
      setResolverBusy(false);
    }
  };

  const updateSubscription = (
    id: string,
    updater: (sub: RemoteSubscription) => RemoteSubscription,
  ) => {
    setForm((prev) => ({
      ...prev,
      subscriptions: prev.subscriptions.map((sub) => (sub.id === id ? updater(sub) : sub)),
    }));
  };

  const addSubscription = () => {
    const sub: RemoteSubscription = {
      id: newId('sub'),
      name: '新订阅',
      url: 'https://',
      token: null,
      enabled: true,
      intervalSecs: 300,
      content: '',
      etag: null,
      lastCheckedMs: null,
      lastSuccessMs: null,
      lastError: null,
      lastChangedMs: null,
      pendingDiff: null,
      pendingContent: null,
    };
    setForm((prev) => ({ ...prev, subscriptions: [...prev.subscriptions, sub] }));
  };

  const handleFetchSubscription = async (id: string) => {
    setFetchingSubId(id);
    try {
      await onFetchSubscription(id);
    } finally {
      setFetchingSubId(null);
    }
  };

  const handleEnableTakeover = async () => {
    setTakeoverBusy(true);
    try {
      await onEnableGlobalTakeover();
    } finally {
      setTakeoverBusy(false);
    }
  };

  const handleDisableTakeover = async () => {
    setTakeoverBusy(true);
    try {
      await onDisableGlobalTakeover();
    } finally {
      setTakeoverBusy(false);
    }
  };

  const handleResetSystemDns = async () => {
    setTakeoverBusy(true);
    try {
      await onResetSystemDns();
    } finally {
      setTakeoverBusy(false);
    }
  };

  const activeTab = TABS.find((item) => item.id === tab) ?? TABS[0];
  const lanInterfaces = snapshot.interfaces.filter((iface) => iface.isLan);
  const preferredMissing =
    form.preferredLanIp !== '' &&
    !lanInterfaces.some((iface) => iface.ip === form.preferredLanIp);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="h-[640px] max-w-[840px] flex-row">
        <Tabs
          orientation="vertical"
          value={tab}
          onValueChange={(value) => setTab(value as SettingsTab)}
          className="flex min-h-0 min-w-0 flex-1"
        >
          <div className="w-44 shrink-0 border-r border-border bg-sidebar p-3">
            <DialogTitle className="px-2 pb-3 pt-2 text-sm text-muted-foreground">
              设置
            </DialogTitle>
            <TabsList aria-label="设置分类" className="flex flex-col gap-px">
              {TABS.map((item) => {
                const Icon = item.icon;
                return (
                  <TabsTrigger key={item.id} value={item.id}>
                    <Icon className="h-3.5 w-3.5" />
                    {item.label}
                  </TabsTrigger>
                );
              })}
            </TabsList>
          </div>

        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <DialogHeader>
            <h2 className="text-lg font-semibold leading-6">{activeTab.label}</h2>
            <DialogDescription>{activeTab.description}</DialogDescription>
          </DialogHeader>
          <ScrollArea className="flex-1" viewportClassName="px-6 pb-6">
            <TabsContent value="basic" className="space-y-5">
              {systemService?.canInstall ? (
                <section className="flex items-center justify-between gap-6 border-b border-border pb-5">
                  <div className="min-w-0">
                    <h3 className="flex items-center gap-2 text-sm font-medium">
                      系统服务
                      <Badge
                        variant={
                          serviceOutdated ? 'warning' : systemService.installed ? 'success' : 'outline'
                        }
                      >
                        {serviceOutdated ? '需要更新' : systemService.installed ? '已安装' : '未安装'}
                      </Badge>
                    </h3>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      {systemService.installed
                        ? '开机自动运行，退出 HostDNS 后手机仍可解析。卸载后规则会保留。'
                        : '连接手机需要它：使用 53 端口，开机自动运行。现有规则会一并迁移，安装时需要输入电脑密码。'}
                    </p>
                  </div>
                  <div className="flex shrink-0 gap-2">
                    {systemService.installed ? (
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={serviceBusy}
                        onClick={onUninstallService}
                      >
                        卸载
                      </Button>
                    ) : null}
                    <Button
                      size="sm"
                      variant={systemService.installed && !serviceOutdated ? 'outline' : 'default'}
                      disabled={serviceBusy}
                      onClick={onInstallService}
                    >
                      {serviceBusy
                        ? '正在处理…'
                        : serviceOutdated
                          ? '更新'
                          : systemService.installed
                            ? '重新安装'
                            : '安装'}
                    </Button>
                  </div>
                </section>
              ) : null}
              <div className="grid gap-x-5 gap-y-5 sm:grid-cols-2">
                <Field
                  label="DNS 监听端口"
                  hint="手机只支持 53；没有管理员权限时可改用 15353"
                >
                  <Input
                    type="number"
                    min={1}
                    max={65535}
                    value={form.dnsPort}
                    onChange={(event) => patch('dnsPort', event.target.value)}
                  />
                </Field>
                <Field label="诊断页端口" hint="被占用时自动尝试后续端口">
                  <Input
                    type="number"
                    min={1}
                    max={65535}
                    value={form.diagHttpPort}
                    onChange={(event) => patch('diagHttpPort', event.target.value)}
                  />
                </Field>
                <Field
                  label="规则缓存时间（秒）"
                  hint="0~60，默认 1。越小，切换环境后生效越快"
                >
                  <Input
                    type="number"
                    min={0}
                    max={60}
                    value={form.ttlSeconds}
                    onChange={(event) => patch('ttlSeconds', event.target.value)}
                  />
                </Field>
                <Field label="局域网网卡" hint="手机通过这块网卡连接本机">
                  {(control) => (
                    <Select
                      value={form.preferredLanIp || AUTO_INTERFACE}
                      onValueChange={(value) =>
                        patch('preferredLanIp', value === AUTO_INTERFACE ? '' : value)
                      }
                    >
                      <SelectTrigger {...control}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={AUTO_INTERFACE}>自动选择</SelectItem>
                        {lanInterfaces.map((iface) => (
                          <SelectItem key={`${iface.name}-${iface.ip}`} value={iface.ip}>
                            {iface.name} · {iface.ip}
                          </SelectItem>
                        ))}
                        {preferredMissing ? (
                          <SelectItem value={form.preferredLanIp}>
                            {form.preferredLanIp}（当前不可用）
                          </SelectItem>
                        ) : null}
                      </SelectContent>
                    </Select>
                  )}
                </Field>
              </div>
              <ToggleRow
                label="允许本机使用"
                description="同时监听 127.0.0.1，本机解析需要开启"
                checked={form.bindLoopback}
                onCheckedChange={(checked) => patch('bindLoopback', checked)}
              />
              <ToggleRow
                label="自动启动 DNS 服务"
                description="打开 HostDNS 后立即开始解析"
                checked={form.autoStart}
                onCheckedChange={(checked) => patch('autoStart', checked)}
              />
            </TabsContent>

            <TabsContent value="upstream" className="space-y-5">
              <div className="grid gap-x-5 gap-y-5 sm:grid-cols-2">
                <Field
                  label="首选服务器"
                  hint={
                    snapshot.dhcpDns.length > 0
                      ? `每行一个 IP。留空则使用系统原有 DNS：${snapshot.dhcpDns.join('、')}`
                      : '每行一个 IP。留空则使用系统原有 DNS（当前未检测到）'
                  }
                >
                  <Textarea
                    rows={4}
                    placeholder="10.0.0.2&#10;10.0.0.3"
                    value={form.upstreamsText}
                    onChange={(event) => patch('upstreamsText', event.target.value)}
                  />
                </Field>
                <Field label="备用服务器" hint="每行一个 IP。首选服务器都失败时依次尝试，内网域名除外">
                  <Textarea
                    rows={4}
                    placeholder="223.5.5.5&#10;119.29.29.29"
                    value={form.publicFallbackText}
                    onChange={(event) => patch('publicFallbackText', event.target.value)}
                  />
                </Field>
              </div>
              <ToggleRow
                label="同时查询所有服务器"
                description="采用最先返回的有效结果。备用服务器也会收到每一次查询，内网域名除外"
                checked={form.raceUpstreams}
                onCheckedChange={(checked) => patch('raceUpstreams', checked)}
              />
              <Field
                label="内网域名"
                hint="每行一个，包含全部子域名。这些域名只在公司 DNS 查询，不会发往备用服务器。单段主机名以及 internal、local、lan、corp 等内网后缀已自动保护。"
              >
                <Textarea
                  rows={2}
                  placeholder="corp.example.com"
                  value={form.internalDomainsText}
                  onChange={(event) => patch('internalDomainsText', event.target.value)}
                />
              </Field>
              <div>
                <div className="mb-2 flex items-center justify-between">
                  <Label>按域名指定服务器（Split DNS）</Label>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() =>
                      patch('conditional', [...form.conditional, { suffix: '', upstreams: '' }])
                    }
                  >
                    <Plus className="h-3.5 w-3.5" />
                    添加规则
                  </Button>
                </div>
                <div className="space-y-2">
                  {form.conditional.length === 0 ? (
                    <p className="rounded-md border border-dashed border-border px-3 py-3 text-center text-xs text-muted-foreground">
                      例如让 corp.internal 使用公司内网 DNS 10.0.0.2
                    </p>
                  ) : (
                    form.conditional.map((row, index) => (
                      <div key={index} className="flex items-center gap-2">
                        <Input
                          placeholder="corp.internal"
                          value={row.suffix}
                          onChange={(event) => {
                            const next = [...form.conditional];
                            next[index] = { ...row, suffix: event.target.value };
                            patch('conditional', next);
                          }}
                          className="flex-1 font-mono"
                        />
                        <span className="text-muted-foreground">→</span>
                        <Input
                          placeholder="10.0.0.2, 10.0.0.3"
                          value={row.upstreams}
                          onChange={(event) => {
                            const next = [...form.conditional];
                            next[index] = { ...row, upstreams: event.target.value };
                            patch('conditional', next);
                          }}
                          className="flex-1 font-mono"
                        />
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          aria-label="删除规则"
                          onClick={() =>
                            patch(
                              'conditional',
                              form.conditional.filter((_, idx) => idx !== index),
                            )
                          }
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </Button>
                      </div>
                    ))
                  )}
                </div>
                <p className="mt-1.5 text-[11px] text-muted-foreground">
                  包含全部子域名，后缀更长的优先。指向本机的地址会被忽略，以免循环查询。
                </p>
              </div>
            </TabsContent>

            <TabsContent value="security" className="space-y-5">
              <ToggleRow
                label="仅允许局域网设备"
                description="拒绝来自公网地址的查询，建议保持开启"
                checked={form.aclEnabled}
                onCheckedChange={(checked) => patch('aclEnabled', checked)}
              />
              <ToggleRow
                label="仅允许指定设备"
                description="只有本机和下方列出的设备可以查询"
                checked={form.pairedOnly}
                onCheckedChange={(checked) => patch('pairedOnly', checked)}
              />
              <Field label="指定设备" hint="每行一个 IP">
                <Textarea
                  rows={3}
                  placeholder="192.168.1.50"
                  value={form.pairedDevicesText}
                  onChange={(event) => patch('pairedDevicesText', event.target.value)}
                />
              </Field>
              <div className="grid gap-x-5 gap-y-5 sm:grid-cols-3">
                <Field label="单设备每秒查询上限" hint="默认 200">
                  <Input
                    type="number"
                    min={1}
                    value={form.rateLimitQps}
                    onChange={(event) => patch('rateLimitQps', event.target.value)}
                  />
                </Field>
                <Field label="同时转发上限" hint="默认 1024">
                  <Input
                    type="number"
                    min={1}
                    value={form.maxInflightUpstreams}
                    onChange={(event) => patch('maxInflightUpstreams', event.target.value)}
                  />
                </Field>
                <Field label="上游超时（毫秒）" hint="默认 2000">
                  <Input
                    type="number"
                    min={100}
                    value={form.upstreamTimeoutMs}
                    onChange={(event) => patch('upstreamTimeoutMs', event.target.value)}
                  />
                </Field>
              </div>
            </TabsContent>

            <TabsContent value="subscriptions" className="space-y-5">
              <div>
                <div className="mb-1.5 flex items-center justify-between">
                  <Label>订阅</Label>
                  <Button variant="outline" size="sm" onClick={addSubscription}>
                    <Plus className="h-3.5 w-3.5" />
                    添加订阅
                  </Button>
                </div>
                <div className="space-y-2.5">
                  {form.subscriptions.length === 0 ? (
                    <p className="rounded-md border border-dashed border-border px-3 py-4 text-center text-xs text-muted-foreground">
                      添加团队提供的 HTTPS 地址，即可获得共享规则或整套环境（不超过 2 MB）
                    </p>
                  ) : (
                    form.subscriptions.map((sub) => {
                      const live = snapshot.config.subscriptions.find(
                        (item) => item.id === sub.id,
                      );
                      const saved = Boolean(live);
                      const statusSource = live ?? sub;
                      return (
                        <Card key={sub.id} className="space-y-2 p-3">
                          <div className="flex items-center gap-2">
                            <Input
                              value={sub.name}
                              placeholder="订阅名称"
                              onChange={(event) =>
                                updateSubscription(sub.id, (item) => ({
                                  ...item,
                                  name: event.target.value,
                                }))
                              }
                              className="h-7 flex-1"
                            />
                            <Switch
                              checked={sub.enabled}
                              onCheckedChange={(checked) =>
                                updateSubscription(sub.id, (item) => ({
                                  ...item,
                                  enabled: checked,
                                }))
                              }
                              aria-label="启用订阅"
                            />
                            <Button
                              variant="ghost"
                              size="icon-sm"
                              aria-label="删除订阅"
                              onClick={() =>
                                setForm((prev) => ({
                                  ...prev,
                                  subscriptions: prev.subscriptions.filter(
                                    (item) => item.id !== sub.id,
                                  ),
                                }))
                              }
                            >
                              <Trash2 className="h-3.5 w-3.5" />
                            </Button>
                          </div>
                          <Input
                            value={sub.url}
                            placeholder="https://example.com/hosts.txt"
                            onChange={(event) =>
                              updateSubscription(sub.id, (item) => ({
                                ...item,
                                url: event.target.value,
                              }))
                            }
                            className="h-7 font-mono text-xs"
                          />
                          <Input
                            type="password"
                            autoComplete="off"
                            value={sub.token ?? ''}
                            aria-label="访问令牌"
                            placeholder="访问令牌（私有地址才需要）"
                            onChange={(event) =>
                              updateSubscription(sub.id, (item) => ({
                                ...item,
                                token: event.target.value,
                              }))
                            }
                            className="h-7 text-xs"
                          />
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-[11px] text-muted-foreground">更新间隔（秒）</span>
                            <Input
                              type="number"
                              min={5}
                              max={86400}
                              value={String(sub.intervalSecs)}
                              onChange={(event) =>
                                updateSubscription(sub.id, (item) => ({
                                  ...item,
                                  intervalSecs: Number(event.target.value),
                                }))
                              }
                              className="h-7 w-24"
                            />
                            <Tooltip>
                              <TooltipTrigger asChild>
                                <span className="inline-flex">
                                  <Button
                                      variant="outline"
                                      size="sm"
                                      disabled={!saved || fetchingSubId !== null}
                                      onClick={() => void handleFetchSubscription(sub.id)}
                                    >
                                      <RefreshCw
                                        className={cn(
                                          'h-3 w-3',
                                          fetchingSubId === sub.id && 'animate-spin',
                                        )}
                                      />
                                      {fetchingSubId === sub.id ? '正在更新…' : '立即更新'}
                                    </Button>
                                </span>
                              </TooltipTrigger>
                              <TooltipContent>
                                {saved ? '立即检查更新' : '保存后才能更新'}
                              </TooltipContent>
                            </Tooltip>
                            <span className="ml-auto text-[11px] text-muted-foreground">
                              {statusSource.lastSuccessMs
                                ? `${formatTime(statusSource.lastSuccessMs).slice(0, 8)} 更新`
                                : '尚未更新'}
                            </span>
                          </div>
                          {statusSource.lastError ? (
                            <p className="text-xs text-destructive">
                              更新失败：{statusSource.lastError}
                            </p>
                          ) : null}
                          {statusSource.pendingDiff ? (
                            <p className="text-xs text-warning">
                              有变更待确认：新增 {statusSource.pendingDiff.added.length} 行，删除{' '}
                              {statusSource.pendingDiff.removed.length} 行
                            </p>
                          ) : null}
                        </Card>
                      );
                    })
                  )}
                </div>
              </div>
              <p className="text-xs text-muted-foreground">
                要给团队下发整套环境，先在这台电脑配好，再从「导入导出」中下载团队配置文件，上传到同事能访问的
                HTTPS 地址。同事自己的规则始终优先。
              </p>
              <Field label="请求超时（毫秒）" hint="100~60000，默认 10000">
                <Input
                  type="number"
                  min={100}
                  max={60000}
                  value={form.subscriptionTimeoutMs}
                  onChange={(event) => patch('subscriptionTimeoutMs', event.target.value)}
                  className="w-44"
                />
              </Field>
            </TabsContent>

            <TabsContent value="resolver" className="space-y-6">
              <section className="space-y-3">
                <div className="flex items-center gap-2">
                  <h3 className="text-sm font-medium">指定域名</h3>
                  <Badge variant="outline">仅 macOS，推荐</Badge>
                </div>
                <p className="text-xs text-muted-foreground">
                  只有下列域名及其子域名经过 HostDNS，其他网络访问不受影响。DNS
                  服务停止时自动撤销，再次启动后恢复。
                </p>
                <Textarea
                  rows={4}
                  aria-label="指定域名，每行一个"
                  placeholder="dev.com&#10;corp.internal"
                  value={form.resolverText}
                  onChange={(event) => patch('resolverText', event.target.value)}
                />
                <div className="flex flex-wrap items-center gap-2">
                  <Button size="sm" disabled={resolverBusy} onClick={handleApplyResolver}>
                    应用域名
                  </Button>
                  {snapshot.resolverDomains.length > 0 ? (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={resolverBusy}
                      onClick={handleRemoveResolver}
                    >
                      全部移除
                    </Button>
                  ) : null}
                  <span className="min-w-0 truncate text-xs text-muted-foreground">
                    {snapshot.resolverDomains.length > 0
                      ? `已应用：${snapshot.resolverDomains.join('、')}`
                      : '尚未应用任何域名'}
                  </span>
                </div>
              </section>

              <Separator />
              <section className="space-y-3">
                <div className="flex items-center gap-2">
                  <h3 className="text-sm font-medium">全部域名</h3>
                  <Badge variant={snapshot.globalTakeoverActive ? 'warning' : 'outline'}>
                    {snapshot.globalTakeoverActive ? '已开启' : '实验功能'}
                  </Badge>
                </div>
                <p className="text-xs text-muted-foreground">
                  把系统 DNS 改为 HostDNS，需要使用 53
                  端口并允许本机使用。关闭、退出或异常中断时会恢复为原来的 DNS
                  {snapshot.dhcpDns.length > 0 ? `（${snapshot.dhcpDns.join('、')}）` : ''}。
                </p>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={takeoverBusy}
                  onClick={() =>
                    void (snapshot.globalTakeoverActive
                      ? handleDisableTakeover()
                      : handleEnableTakeover())
                  }
                >
                  {snapshot.globalTakeoverActive ? '关闭并恢复原 DNS' : '开启'}
                </Button>
              </section>

              <Separator />
              <section className="flex items-center justify-between gap-6">
                <div>
                  <h3 className="text-sm font-medium">网络异常时重置</h3>
                  <p className="mt-0.5 text-xs text-muted-foreground">
                    撤销以上所有改动，恢复系统 DNS
                  </p>
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  className="text-destructive"
                  disabled={takeoverBusy}
                  onClick={() => void handleResetSystemDns()}
                >
                  重置系统 DNS
                </Button>
              </section>
            </TabsContent>
          </ScrollArea>

          <DialogFooter>
            <Button variant="outline" onClick={() => onOpenChange(false)}>
              取消
            </Button>
            <Button disabled={saving} onClick={handleSave}>
              {saving ? '正在保存…' : '保存'}
            </Button>
          </DialogFooter>
          </div>
        </Tabs>
      </DialogContent>
    </Dialog>
  );
}

interface ControlProps {
  id: string;
  'aria-describedby': string | undefined;
}

/** Label, control and hint. The control receives its id, or takes it through a function. */
function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: React.ReactNode | ((control: ControlProps) => React.ReactNode);
}) {
  const id = useId();
  const control: ControlProps = { id, 'aria-describedby': hint ? `${id}-hint` : undefined };
  return (
    <div className="space-y-1.5">
      <Label htmlFor={id} className="block">
        {label}
      </Label>
      {typeof children === 'function' ? children(control) : <Slot {...control}>{children}</Slot>}
      {hint ? (
        <p id={`${id}-hint`} className="text-xs text-muted-foreground">
          {hint}
        </p>
      ) : null}
    </div>
  );
}

function ToggleRow({
  label,
  description,
  checked,
  onCheckedChange,
}: {
  label: string;
  description: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <div className="flex items-center justify-between gap-6 border-t border-border pt-4">
      <Label htmlFor={id} className="flex-1 cursor-pointer">
        {label}
        <span className="mt-0.5 block text-xs font-normal text-muted-foreground">
          {description}
        </span>
      </Label>
      <Switch id={id} checked={checked} onCheckedChange={onCheckedChange} />
    </div>
  );
}
