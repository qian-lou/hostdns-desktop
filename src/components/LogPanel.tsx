import { useEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  Pause,
  Play,
  Search,
  Trash2,
} from 'lucide-react';
import type { LogAction, LogRecord } from '@/lib/types';
import { cn, formatElapsed, formatTime } from '@/lib/utils';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { ScrollArea } from '@/components/ui/scroll-area';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Toggle } from '@/components/ui/toggle';
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group';
import { TruncatedText } from '@/components/TruncatedText';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';

interface LogPanelProps {
  logs: LogRecord[];
  droppedLogs: number;
  onClear: () => void;
  /** Shown while nothing has been logged yet. / 尚无任何日志时显示。 */
  emptyState: React.ReactNode;
}

type StatusFilter = 'all' | LogAction;

const ACTION_META: Record<LogAction, { label: string; dot: string; text?: string }> = {
  rule: { label: '规则', dot: 'bg-success' },
  upstream: { label: '转发', dot: 'bg-muted-foreground/50' },
  blocked: { label: '拦截', dot: 'bg-warning', text: 'text-warning' },
  error: { label: '错误', dot: 'bg-destructive', text: 'text-destructive' },
};

const STATUS_OPTIONS: Array<{ value: StatusFilter; label: string }> = [
  { value: 'all', label: '全部' },
  { value: 'rule', label: '规则' },
  { value: 'upstream', label: '转发' },
  { value: 'blocked', label: '拦截' },
  { value: 'error', label: '错误' },
];

const COLUMNS =
  'grid grid-cols-[92px_116px_minmax(120px,1.3fr)_52px_minmax(130px,1.1fr)_minmax(120px,1fr)_56px] items-center gap-3 px-5';

const ROW_HEIGHT = 28;
/** Sticky column header inside the scroll area. / 滚动区内的吸顶表头高度。 */
const HEADER_HEIGHT = 28;

export function LogPanel({ logs, droppedLogs, onClear, emptyState }: LogPanelProps) {
  const [keyword, setKeyword] = useState('');
  const [deviceFilter, setDeviceFilter] = useState('all');
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [paused, setPaused] = useState(false);
  const parentRef = useRef<HTMLDivElement>(null);

  const devices = useMemo(() => {
    const set = new Set<string>();
    for (const record of logs) set.add(record.source);
    return Array.from(set).sort();
  }, [logs]);

  const filtered = useMemo(() => {
    const kw = keyword.trim().toLowerCase();
    return logs.filter((record) => {
      if (statusFilter !== 'all' && record.action !== statusFilter) return false;
      if (deviceFilter !== 'all' && record.source !== deviceFilter) return false;
      if (kw) {
        const haystack = [
          record.domain,
          record.detail,
          record.group ?? '',
          record.qtype,
          record.rcode,
          ...record.result,
        ];
        if (!haystack.some((value) => value.toLowerCase().includes(kw))) return false;
      }
      return true;
    });
  }, [logs, keyword, deviceFilter, statusFilter]);

  const virtualizer = useVirtualizer({
    count: filtered.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 18,
    scrollMargin: HEADER_HEIGHT,
  });

  useEffect(() => {
    if (paused || filtered.length === 0) return;
    const id = requestAnimationFrame(() => {
      virtualizer.scrollToIndex(filtered.length - 1, { align: 'end' });
    });
    return () => cancelAnimationFrame(id);
  }, [filtered.length, paused, virtualizer]);

  const empty = logs.length === 0;
  const filtering = keyword.trim() !== '' || deviceFilter !== 'all' || statusFilter !== 'all';
  const resetFilters = () => {
    setKeyword('');
    setDeviceFilter('all');
    setStatusFilter('all');
  };

  return (
    <section aria-label="解析日志" className="flex h-full min-h-0 flex-col">
      <div className="flex h-11 shrink-0 items-center gap-2 pl-5 pr-3">
        <h2 className="text-sm font-semibold">解析日志</h2>
        <span className={cn('text-xs tabular-nums text-muted-foreground', empty && 'hidden')}>
          {filtering
            ? `${filtered.length.toLocaleString()} / ${logs.length.toLocaleString()}`
            : logs.length.toLocaleString()}
        </span>
        {droppedLogs > 0 ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <Badge variant="warning">丢弃 {droppedLogs.toLocaleString()}</Badge>
            </TooltipTrigger>
            <TooltipContent>查询过多，部分日志未记录；DNS 解析不受影响</TooltipContent>
          </Tooltip>
        ) : null}

        <div className={cn('ml-auto flex items-center gap-2', empty && 'hidden')}>
          <ToggleGroup
            type="single"
            aria-label="按结果筛选"
            value={statusFilter}
            onValueChange={(value) => {
              // Clicking the active option reports an empty value. / 再次点击当前项会返回空值。
              if (value) setStatusFilter(value as StatusFilter);
            }}
          >
            {STATUS_OPTIONS.map((option) => (
              <ToggleGroupItem key={option.value} value={option.value}>
                {option.label}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
          <Select value={deviceFilter} onValueChange={setDeviceFilter}>
            <SelectTrigger className="h-7 w-32 text-xs" aria-label="按设备筛选">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">全部设备</SelectItem>
              {devices.map((ip) => (
                <SelectItem key={ip} value={ip} className="font-mono text-xs">
                  {ip}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <div className="relative">
            <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={keyword}
              onChange={(event) => setKeyword(event.target.value)}
              placeholder="搜索域名、IP、分组"
              aria-label="搜索日志"
              className="h-7 w-44 pl-7 text-xs"
            />
          </div>
          <div className="flex items-center">
            <Tooltip>
              <TooltipTrigger asChild>
                <Toggle
                  aria-label="暂停滚动"
                  pressed={paused}
                  onPressedChange={setPaused}
                  className="aria-pressed:bg-warning/14 aria-pressed:text-warning"
                >
                  {paused ? <Play className="h-3.5 w-3.5" /> : <Pause className="h-3.5 w-3.5" />}
                </Toggle>
              </TooltipTrigger>
              <TooltipContent>
                {paused ? '继续跟随最新日志' : '暂停自动滚动，日志仍会记录'}
              </TooltipContent>
            </Tooltip>
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="清空日志"
                  onClick={() => {
                    onClear();
                    resetFilters();
                  }}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </TooltipTrigger>
              <TooltipContent>清空日志</TooltipContent>
            </Tooltip>
          </div>
        </div>
      </div>

      {filtered.length === 0 ? (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center px-6 pb-6 text-center">
          {empty ? (
            emptyState
          ) : (
            <>
              <p className="text-sm font-medium">没有匹配的日志</p>
              <Button variant="outline" size="sm" className="mt-3" onClick={resetFilters}>
                清除筛选
              </Button>
            </>
          )}
        </div>
      ) : (
        <ScrollArea className="flex-1" viewportRef={parentRef} viewportClassName="selectable">
          <div
            className={cn(
              COLUMNS,
              'sticky top-0 z-10 h-7 border-b border-border bg-background text-xs text-muted-foreground',
            )}
          >
            <span>时间</span>
            <span>设备</span>
            <span>域名</span>
            <span>类型</span>
            <span>处理方式</span>
            <span>结果</span>
            <span className="text-right">耗时</span>
          </div>
          <div
            style={{
              height: `${virtualizer.getTotalSize()}px`,
              width: '100%',
              position: 'relative',
            }}
          >
            {virtualizer.getVirtualItems().map((virtualRow) => {
              const record = filtered[virtualRow.index];
              return (
                <LogRow
                  key={record.id}
                  record={record}
                  style={{
                    position: 'absolute',
                    top: 0,
                    left: 0,
                    width: '100%',
                    height: `${virtualRow.size}px`,
                    transform: `translateY(${virtualRow.start - HEADER_HEIGHT}px)`,
                  }}
                />
              );
            })}
          </div>
        </ScrollArea>
      )}
    </section>
  );
}

function LogRow({
  record,
  style,
}: {
  record: LogRecord;
  style: React.CSSProperties;
}) {
  const meta = ACTION_META[record.action];
  const detailText = record.action === 'rule' ? (record.group ?? record.detail) : record.detail;
  const failed = record.rcode !== 'NOERROR' && record.result.length === 0;
  const resultText =
    record.result.length > 0 ? record.result.join(', ') : failed ? record.rcode : '无记录';
  return (
    <div style={style} className={cn(COLUMNS, 'text-xs hover:bg-accent/60')}>
      <span className="font-mono tabular-nums text-muted-foreground">
        {formatTime(record.tsMs)}
      </span>
      <TruncatedText
        className="font-mono text-muted-foreground"
        tip={`${record.source} · ${record.protocol}`}
      >
        {record.source}
      </TruncatedText>
      <TruncatedText className="font-mono">{record.domain}</TruncatedText>
      <span className="font-mono text-muted-foreground">{record.qtype}</span>
      <span className="flex min-w-0 items-center gap-2">
        <span className={cn('h-1.5 w-1.5 shrink-0 rounded-full', meta.dot)} />
        <span className={cn('shrink-0', meta.text)}>{meta.label}</span>
        <TruncatedText className="text-muted-foreground" tip={record.detail || undefined}>
          {detailText}
        </TruncatedText>
      </span>
      <TruncatedText
        className={cn(
          'font-mono',
          failed ? 'text-warning' : record.result.length === 0 && 'text-muted-foreground',
        )}
      >
        {resultText}
      </TruncatedText>
      <span className="text-right font-mono tabular-nums text-muted-foreground">
        {formatElapsed(record.elapsedUs)}
      </span>
    </div>
  );
}
