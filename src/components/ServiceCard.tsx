import { Check, ChevronDown, Copy, Loader2 } from 'lucide-react';
import type { AppConfig, ConnectionInfo, StateSnapshot } from '@/lib/types';
import { cn, copyText } from '@/lib/utils';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Separator } from '@/components/ui/separator';
import { Switch } from '@/components/ui/switch';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';

interface ServiceCardProps {
  snapshot: StateSnapshot;
  connection: ConnectionInfo;
  busy: boolean;
  onStart: () => void;
  onStop: () => void;
  onUpdateConfig: (updater: (config: AppConfig) => AppConfig) => void;
  onToast: (message: string, tone?: 'info' | 'error' | 'success') => void;
}

/** DNS service state, its switch, and the address other devices should use. */
export function ServiceCard({
  snapshot,
  connection,
  busy,
  onStart,
  onStop,
  onUpdateConfig,
  onToast,
}: ServiceCardProps) {
  const { service, selectedLanIp } = snapshot;
  const running = connection.connected && service.state === 'running';
  const failed = !connection.connected || service.state === 'error';
  const lanInterfaces = snapshot.interfaces.filter((iface) => iface.isLan);

  const title = !connection.connected
    ? '核心未连接'
    : running
      ? 'DNS 运行中'
      : service.state === 'error'
        ? 'DNS 启动失败'
        : 'DNS 已停止';
  const detail = !connection.connected
    ? (connection.message ?? '正在重新连接…')
    : service.state === 'running'
      ? `监听 ${service.bindIps.join('、')}，端口 ${service.port}`
      : service.state === 'error'
        ? service.message
        : '打开开关后开始解析';

  const copyIp = async () => {
    if (!selectedLanIp) return;
    const ok = await copyText(selectedLanIp);
    onToast(ok ? `已复制 ${selectedLanIp}` : '复制失败', ok ? 'success' : 'error');
  };

  return (
    <Card className="bg-background">
      <div className="flex items-center gap-2 py-2.5 pl-3 pr-2.5">
        <Tooltip>
          <TooltipTrigger asChild>
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <span
                className={cn(
                  'h-2 w-2 shrink-0 rounded-full',
                  running
                    ? 'bg-success ring-3 ring-success/20'
                    : failed
                      ? 'bg-destructive ring-3 ring-destructive/20'
                      : 'bg-muted-foreground/50',
                )}
              />
              <span role="status" className="truncate text-sm font-medium">
                {title}
              </span>
            </div>
          </TooltipTrigger>
          <TooltipContent side="right">{detail}</TooltipContent>
        </Tooltip>
        {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin text-muted-foreground" /> : null}
        <Switch
          checked={running}
          disabled={!connection.connected || busy}
          onCheckedChange={(checked) => (checked ? onStart() : onStop())}
          aria-label="DNS 服务"
        />
      </div>

      <Separator />
      <div className="flex h-8 items-center px-1">
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              variant="ghost"
              className="h-6 min-w-0 flex-1 justify-start gap-1 rounded px-2 font-normal text-foreground"
            >
            <span className="truncate font-mono text-xs">
              {selectedLanIp ?? '未找到局域网地址'}
              {selectedLanIp && snapshot.config.dnsPort !== 53 ? (
                <span className="text-muted-foreground">:{snapshot.config.dnsPort}</span>
              ) : null}
            </span>
            <ChevronDown className="h-3 w-3 shrink-0 text-muted-foreground" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="w-60">
            <DropdownMenuLabel>局域网网卡</DropdownMenuLabel>
            {lanInterfaces.length === 0 ? (
              <DropdownMenuItem disabled>没有可用的局域网网卡</DropdownMenuItem>
            ) : (
              lanInterfaces.map((iface) => (
                <DropdownMenuItem
                  key={`${iface.name}-${iface.ip}`}
                  onSelect={() => onUpdateConfig((cfg) => ({ ...cfg, preferredLanIp: iface.ip }))}
                >
                  <Check
                    className={cn('h-3.5 w-3.5', iface.ip !== selectedLanIp && 'opacity-0')}
                  />
                  <span className="font-mono text-xs">{iface.ip}</span>
                  <span className="ml-auto text-xs text-muted-foreground">{iface.name}</span>
                </DropdownMenuItem>
              ))
            )}
          </DropdownMenuContent>
        </DropdownMenu>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label="复制局域网地址"
              disabled={!selectedLanIp}
              onClick={() => void copyIp()}
            >
              <Copy className="h-3.5 w-3.5" />
            </Button>
          </TooltipTrigger>
          <TooltipContent>
            {snapshot.config.dnsPort === 53
              ? '复制地址，填入手机的 Wi-Fi DNS'
              : '复制地址。手机需要 53 端口才能连接'}
          </TooltipContent>
        </Tooltip>
      </div>
    </Card>
  );
}
