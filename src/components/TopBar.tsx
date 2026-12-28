import { useRef } from 'react';
import {
  ArrowDownUp,
  Copy,
  Download,
  FileInput,
  MonitorDown,
  PanelLeft,
  Share2,
  Smartphone,
  Users,
} from 'lucide-react';
import type { AppConfig, StateSnapshot } from '@/lib/types';
import { listEnvironments } from '@/lib/team';
import { cn, formatPercent, formatQps } from '@/lib/utils';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { ScrollArea } from '@/components/ui/scroll-area';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Separator } from '@/components/ui/separator';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';

/** Select items cannot have an empty value. / 下拉选项不能使用空值。 */
const FOLLOW_ACTIVE = 'follow-active';

interface TopBarProps {
  snapshot: StateSnapshot;
  sidebarCollapsed: boolean;
  onExpandSidebar: () => void;
  expandButtonRef?: React.Ref<HTMLButtonElement>;
  toggleShortcutLabel: string;
  onOpenGuide: () => void;
  onUpdateConfig: (updater: (config: AppConfig) => AppConfig) => void;
  onImportSystemHosts: () => void;
  onImportSwitchHostsFile: (file: File) => void;
  onExportSwitchHosts: () => void;
  onExportClipboard: () => void;
  onExportTeamDocument: () => void;
  /** Title and state of the item being edited. / 当前编辑对象的标题与状态。 */
  children: React.ReactNode;
}

export function TopBar({
  snapshot,
  sidebarCollapsed,
  onExpandSidebar,
  expandButtonRef,
  toggleShortcutLabel,
  onOpenGuide,
  onUpdateConfig,
  onImportSystemHosts,
  onImportSwitchHostsFile,
  onExportSwitchHosts,
  onExportClipboard,
  onExportTeamDocument,
  children,
}: TopBarProps) {
  const fileInputRef = useRef<HTMLInputElement>(null);

  return (
    <header
      data-tauri-drag-region
      className={cn(
        'flex h-10 shrink-0 items-center gap-2 border-b border-border pr-2.5 transition-[padding-left] duration-200 ease-out',
        sidebarCollapsed ? 'pl-2.5 overlay-titlebar:pl-22' : 'pl-4',
      )}
    >
      {sidebarCollapsed ? (
        <div className="flex shrink-0 items-center gap-1.5">
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                ref={expandButtonRef}
                variant="ghost"
                size="icon-sm"
                aria-label="展开侧边栏"
                aria-controls="app-sidebar"
                aria-expanded={false}
                onClick={onExpandSidebar}
              >
                <PanelLeft className="h-4 w-4" aria-hidden="true" />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="bottom" align="start">
              展开侧边栏 ({toggleShortcutLabel})
            </TooltipContent>
          </Tooltip>
          <Separator orientation="vertical" className="h-4" />
        </div>
      ) : null}

      <div data-tauri-drag-region className="flex min-w-0 flex-1 items-center gap-2">
        {children}
      </div>

      <div className="flex shrink-0 items-center gap-0.5">
        <DevicesPopover snapshot={snapshot} onUpdateConfig={onUpdateConfig} />

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant="ghost" size="sm" className="px-2">
              <ArrowDownUp className="h-3.5 w-3.5" />
              导入导出
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-56">
            <DropdownMenuLabel>导入为新分组</DropdownMenuLabel>
            <DropdownMenuItem onSelect={onImportSystemHosts}>
              <MonitorDown className="h-3.5 w-3.5 text-muted-foreground" />
              系统 hosts 文件
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => fileInputRef.current?.click()}>
              <FileInput className="h-3.5 w-3.5 text-muted-foreground" />
              SwitchHosts 文件…
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuLabel>导出全部分组</DropdownMenuLabel>
            <DropdownMenuItem onSelect={onExportSwitchHosts}>
              <Download className="h-3.5 w-3.5 text-muted-foreground" />
              下载 SwitchHosts 文件
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={onExportClipboard}>
              <Copy className="h-3.5 w-3.5 text-muted-foreground" />
              复制到剪贴板
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={onExportTeamDocument}>
              <Share2 className="h-3.5 w-3.5 text-muted-foreground" />
              下载团队配置文件
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <Input
          ref={fileInputRef}
          type="file"
          accept=".txt,.hosts,.shosts,text/plain"
          className="hidden"
          onChange={(event) => {
            const file = event.target.files?.[0];
            if (file) onImportSwitchHostsFile(file);
            event.target.value = '';
          }}
        />

        <Button variant="outline" size="sm" onClick={onOpenGuide} className="ml-1">
          <Smartphone className="h-3.5 w-3.5" />
          连接手机
        </Button>
      </div>
    </header>
  );
}

function DevicesPopover({
  snapshot,
  onUpdateConfig,
}: Pick<TopBarProps, 'snapshot' | 'onUpdateConfig'>) {
  const { metrics, devices, config } = snapshot;
  const environments = listEnvironments(config, snapshot.teamEnvironments);
  const activeEnvName = environments.find((env) => env.id === config.activeEnvGroup)?.name;
  // Devices that opened the check page or were rejected, but cannot resolve here yet.
  const waiting = snapshot.probes.filter(
    (probe) => !probe.dnsOkMs && !devices.some((device) => device.ip === probe.ip),
  );
  const bindings = config.deviceEnvBindings ?? [];

  const bindDeviceEnv = (ip: string, envGroupId: string) => {
    onUpdateConfig((cfg) => {
      const others = (cfg.deviceEnvBindings ?? []).filter((binding) => binding.ip !== ip);
      return {
        ...cfg,
        deviceEnvBindings: envGroupId ? [...others, { ip, envGroupId }] : others,
      };
    });
  };

  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="ghost" size="sm" className="px-2">
          <Users className="h-3.5 w-3.5" />
          设备
          <span className="tabular-nums">{metrics.activeDevices}</span>
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-[360px] p-0">
        <dl className="grid grid-cols-4 px-4 py-3">
          <Metric label="每秒查询" value={formatQps(metrics.qps)} />
          <Metric label="规则命中" value={formatPercent(metrics.hitRate)} />
          <Metric label="累计查询" value={metrics.totalQueries.toLocaleString()} />
          <Metric label="已拦截" value={metrics.blocked.toLocaleString()} />
        </dl>
        <Separator />
        {devices.length + waiting.length === 0 ? (
          <div className="px-4 py-6 text-center">
            <p className="text-sm font-medium">还没有设备接入</p>
            <p className="mt-1 text-xs text-muted-foreground">
              手机的 DNS 指向本机后，会自动出现在这里
            </p>
          </div>
        ) : (
          <>
            <ScrollArea className="max-h-72">
              <ul className="p-1.5">
              {waiting.map((probe) => (
                <li key={probe.ip} className="px-2.5 py-2">
                  <div className="selectable font-mono text-xs">{probe.ip}</div>
                  <div className="text-xs text-warning">
                    {probe.blockedMs
                      ? '查询被访问控制拒绝，可在设置中允许这台设备'
                      : '已打开检查页，DNS 还没有指向这台电脑'}
                  </div>
                </li>
              ))}
              {devices.map((device) => {
                const binding = bindings.find((item) => item.ip === device.ip);
                const bound = environments.find((env) => env.id === binding?.envGroupId);
                return (
                  <li key={device.ip} className="flex items-center gap-3 rounded-md px-2.5 py-2">
                    <div className="min-w-0 flex-1">
                      <div className="selectable font-mono text-xs">{device.ip}</div>
                      <div className="truncate text-xs text-muted-foreground">
                        {device.queryCount.toLocaleString()} 次
                        {device.lastDomain ? `，最近 ${device.lastDomain}` : ''}
                      </div>
                    </div>
                    <Select
                      value={bound ? bound.id : FOLLOW_ACTIVE}
                      onValueChange={(value) =>
                        bindDeviceEnv(device.ip, value === FOLLOW_ACTIVE ? '' : value)
                      }
                    >
                      <SelectTrigger
                        className="h-7 w-36 shrink-0 text-xs"
                        aria-label={`${device.ip} 使用的环境`}
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent align="end">
                        <SelectItem value={FOLLOW_ACTIVE}>
                          跟随当前（{activeEnvName ?? '无'}）
                        </SelectItem>
                        {environments.map((env) => (
                          <SelectItem key={env.id} value={env.id}>
                            {env.name}
                            {env.team ? `（${env.team}）` : env.enabled ? '' : '（已停用）'}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </li>
                );
              })}
              </ul>
            </ScrollArea>
            <Separator />
            <p className="px-4 py-2.5 text-xs text-muted-foreground">
              可以为单台设备指定环境。设备按 IP 识别，IP 变化后需要重新指定
            </p>
          </>
        )}
      </PopoverContent>
    </Popover>
  );
}

function Metric({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex min-w-0 flex-col-reverse">
      <dt className="truncate text-xs text-muted-foreground">{label}</dt>
      <dd className="truncate text-[15px] font-semibold leading-6 tabular-nums">{value}</dd>
    </div>
  );
}
