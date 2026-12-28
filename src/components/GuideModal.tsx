import { useEffect, useRef, useState } from 'react';
import { QRCodeSVG } from 'qrcode.react';
import { Check, CircleCheck, Copy, Loader2, TriangleAlert } from 'lucide-react';
import type { ClientProbe, StateSnapshot } from '@/lib/types';
import { cn, copyText } from '@/lib/utils';
import {
  Accordion,
  AccordionContent,
  AccordionItem,
  AccordionTrigger,
} from '@/components/ui/accordion';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { ScrollArea } from '@/components/ui/scroll-area';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';

interface GuideModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  snapshot: StateSnapshot;
  canInstallService: boolean;
  onInstallService: () => void;
  onOpenAccessSettings: () => void;
  onToast: (message: string, tone?: 'info' | 'error' | 'success') => void;
}

const TROUBLESHOOTING = [
  {
    title: '切换环境后，App 还在访问旧地址',
    detail: 'App 可能在复用已建立的连接。断开 Wi-Fi 重连，或强制关闭 App 后重新打开。',
  },
  {
    title: 'Android 设置后没有效果',
    detail: '在“设置 > 网络和互联网 > 私人 DNS”中选择“关闭”，否则查询会绕过本机。',
  },
  {
    title: 'iPhone 设置后没有效果',
    detail: '关闭 Wi-Fi 详情里的“配置代理”，以及 iCloud 设置中的“专用代理”。',
  },
  {
    title: '只有浏览器没有效果',
    detail: '在 Chrome、Edge 或 Firefox 的设置中关闭“安全 DNS”。',
  },
  {
    title: '手机完全无法上网',
    detail:
      '公司或访客 Wi-Fi 可能禁止设备互相访问，换用测试专用 Wi-Fi 或独立路由器。电脑自身开启的热点也可能占用 53 端口。',
  },
];

/** Without a visit after this long, the phone probably cannot reach the computer. */
const NO_VISIT_HINT_MS = 45_000;

type Progress =
  | { stage: 'waiting' }
  | { stage: 'blocked' | 'page' | 'connected'; ip: string };

/** How far the phone got since the dialog was opened. */
function connectionProgress(probes: ClientProbe[], since: number): Progress {
  const recent = (time: number | null) => (time !== null && time >= since ? time : 0);
  const latest = (key: 'dnsOkMs' | 'pageMs' | 'blockedMs') =>
    probes
      .filter((probe) => recent(probe[key]) > 0)
      .sort((a, b) => recent(b[key]) - recent(a[key]))[0];
  const connected = latest('dnsOkMs');
  if (connected) return { stage: 'connected', ip: connected.ip };
  const page = latest('pageMs');
  if (page) return { stage: 'page', ip: page.ip };
  const blocked = latest('blockedMs');
  if (blocked) return { stage: 'blocked', ip: blocked.ip };
  return { stage: 'waiting' };
}

export function GuideModal({
  open,
  onOpenChange,
  snapshot,
  canInstallService,
  onInstallService,
  onOpenAccessSettings,
  onToast,
}: GuideModalProps) {
  const [slow, setSlow] = useState(false);
  const openedAt = useRef(0);
  const wasOpen = useRef(false);
  if (open && !wasOpen.current) openedAt.current = Date.now();
  wasOpen.current = open;

  useEffect(() => {
    setSlow(false);
    if (!open) return;
    const timer = setTimeout(() => setSlow(true), NO_VISIT_HINT_MS);
    return () => clearTimeout(timer);
  }, [open]);

  const diagPort =
    snapshot.service.state === 'running'
      ? snapshot.service.diagPort
      : snapshot.config.diagHttpPort || 5380;
  const lanIp = snapshot.selectedLanIp;
  // By address, so that the page opens before the phone's DNS is changed.
  const url = lanIp ? `http://${lanIp}:${diagPort}/` : null;
  const port = snapshot.config.dnsPort;
  const running = snapshot.service.state === 'running';
  const ready = running && port === 53 && url !== null;
  const progress = connectionProgress(snapshot.probes, openedAt.current);
  const pageDone = progress.stage === 'page' || progress.stage === 'connected';
  const connected = progress.stage === 'connected';

  const copy = async (text: string, message: string) => {
    const ok = await copyText(text);
    onToast(ok ? message : '复制失败', ok ? 'success' : 'error');
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-[640px]">
        <DialogHeader>
          <DialogTitle>连接手机</DialogTitle>
          <DialogDescription>只需修改手机的 Wi-Fi DNS，不用安装 App 或配置 VPN。</DialogDescription>
        </DialogHeader>

        <ScrollArea className="flex-auto" viewportClassName="px-6 pb-6">
          {!ready ? (
            <Alert variant="warning" className="mb-5">
              <TriangleAlert />
              <AlertDescription>
                {canInstallService && (port !== 53 || !running)
                  ? '手机只支持 53 端口。安装系统服务后即可使用，规则会自动保留。'
                  : port !== 53
                    ? `当前使用 ${port} 端口，而手机只支持 53 端口。请先在设置中改回 53。`
                    : !running
                      ? 'DNS 服务未运行。请先启动服务，再连接手机。'
                      : '没有找到局域网地址。请先让电脑连接 Wi-Fi 或有线网络。'}
              </AlertDescription>
              {canInstallService && (port !== 53 || !running) ? (
                <Button size="sm" onClick={onInstallService}>
                  安装系统服务
                </Button>
              ) : null}
            </Alert>
          ) : null}

          <div className="flex items-start gap-8">
            <ol className="min-w-0 flex-1 space-y-5">
              <Step index={1} title="手机连接同一个 Wi-Fi，用相机扫码" done={pageDone}>
                <p className="text-xs text-muted-foreground">
                  也可以在手机浏览器打开{' '}
                  {url ? (
                    <Tooltip>
                      <TooltipTrigger asChild>
                        <Button
                          variant="link"
                          onClick={() => void copy(url, '已复制检查页地址')}
                          className="h-auto whitespace-normal break-all px-0 text-left font-mono text-xs font-normal decoration-muted-foreground/50"
                        >
                          {url}
                        </Button>
                      </TooltipTrigger>
                      <TooltipContent>复制地址</TooltipContent>
                    </Tooltip>
                  ) : (
                    '检查页'
                  )}
                </p>
              </Step>
              <Step index={2} title="把手机的 DNS 改为下面的地址" done={connected}>
                <p className="text-xs text-muted-foreground">
                  在 Wi-Fi 详情中把 DNS 设为“手动”，只保留这个地址
                </p>
                <Button
                  variant="secondary"
                  aria-label="复制 DNS 地址"
                  disabled={!lanIp}
                  onClick={() => lanIp && void copy(lanIp, `已复制 ${lanIp}`)}
                  className="selectable mt-2 h-10 gap-3 px-3.5 font-mono text-base"
                >
                  {lanIp ?? '未找到局域网地址'}
                  {lanIp ? <Copy className="h-3.5 w-3.5 text-muted-foreground" /> : null}
                </Button>
              </Step>
              <Step index={3} title="回到手机上的检查页，等待显示“连接成功”" done={connected} />
            </ol>
            <div className="shrink-0 rounded-lg border border-border bg-white p-3">
              {url ? (
                <QRCodeSVG value={url} size={152} marginSize={0} aria-label="检查页二维码" />
              ) : (
                <div className="h-[152px] w-[152px]" />
              )}
            </div>
          </div>

          {ready ? (
            <div
              role="status"
              className={cn(
                'mt-6 flex items-start gap-2.5 rounded-lg px-3.5 py-3 text-sm',
                connected ? 'bg-success/12' : progress.stage === 'blocked' ? 'bg-warning/12' : 'bg-muted',
              )}
            >
              <ProgressStatus progress={progress} slow={slow} />
              {progress.stage === 'blocked' ? (
                <Button
                  size="sm"
                  variant="outline"
                  className="ml-auto shrink-0"
                  onClick={onOpenAccessSettings}
                >
                  访问控制设置
                </Button>
              ) : null}
            </div>
          ) : null}

          <h3 className="mt-7 text-sm font-semibold">遇到问题</h3>
          <Accordion type="single" collapsible className="mt-2 border-t border-border">
            {TROUBLESHOOTING.map((item) => (
              <AccordionItem key={item.title} value={item.title}>
                <AccordionTrigger>{item.title}</AccordionTrigger>
                <AccordionContent>{item.detail}</AccordionContent>
              </AccordionItem>
            ))}
          </Accordion>
        </ScrollArea>
      </DialogContent>
    </Dialog>
  );
}

function ProgressStatus({ progress, slow }: { progress: Progress; slow: boolean }) {
  const [title, detail] =
    progress.stage === 'connected'
      ? [`${progress.ip} 已连接`, '这台手机的域名解析正在经过 HostDNS。']
      : progress.stage === 'page'
        ? [
            `${progress.ip} 已打开检查页，还差修改 DNS`,
            '改好后会自动识别。没有反应时，请关闭 Android 的“私人 DNS”或 iPhone 的“专用代理”。',
          ]
        : progress.stage === 'blocked'
          ? [`${progress.ip} 被访问控制拒绝`, '把它加入允许的设备后重试。']
          : [
              '等待手机打开检查页',
              slow
                ? '扫码后打不开页面？请确认手机没有使用移动网络，并且电脑防火墙允许 HostDNS。公司或访客 Wi-Fi 也可能禁止设备互相访问。'
                : '扫码后，这里会显示手机的连接进度。',
            ];
  return (
    <>
      {progress.stage === 'connected' ? (
        <CircleCheck className="mt-0.5 h-4 w-4 shrink-0 text-success" />
      ) : progress.stage === 'blocked' ? (
        <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0 text-warning" />
      ) : (
        <Loader2 className="mt-0.5 h-4 w-4 shrink-0 animate-spin text-muted-foreground" />
      )}
      <div className="min-w-0">
        <p className="font-medium">{title}</p>
        <p className="mt-0.5 text-xs text-muted-foreground">{detail}</p>
      </div>
    </>
  );
}

function Step({
  index,
  title,
  done,
  children,
}: {
  index: number;
  title: string;
  done: boolean;
  children?: React.ReactNode;
}) {
  return (
    <li className="flex gap-3">
      <span
        className={cn(
          'inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-medium tabular-nums',
          done && 'bg-success/12 text-success',
        )}
      >
        {done ? <Check className="h-3 w-3" aria-label="已完成" /> : index}
      </span>
      <div className="min-w-0">
        <h3 className="text-sm font-medium">{title}</h3>
        {children}
      </div>
    </li>
  );
}
