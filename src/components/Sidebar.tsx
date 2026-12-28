import { useMemo, useRef, useState } from 'react';
import {
  CircleAlert,
  Cloud,
  Ellipsis,
  GripVertical,
  Info,
  PanelLeft,
  Plus,
  TriangleAlert,
} from 'lucide-react';
import { BrandLogo } from '@/components/BrandLogo';
import type {
  AppConfig,
  GroupDiagnostics,
  GroupKind,
  RemoteSubscription,
  RuleGroup,
  TeamEnvironment,
} from '@/lib/types';
import { cn, newId } from '@/lib/utils';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { TruncatedText } from '@/components/TruncatedText';
import { Badge } from '@/components/ui/badge';
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group';
import { ScrollArea } from '@/components/ui/scroll-area';
import { Separator } from '@/components/ui/separator';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';

interface SidebarProps {
  config: AppConfig;
  diagnostics: GroupDiagnostics[];
  selectedGroupId: string | null;
  selectedSubscriptionId: string | null;
  selectedTeamEnvId: string | null;
  teamEnvironments: TeamEnvironment[];
  collapsed: boolean;
  onCollapse: () => void;
  collapseButtonRef?: React.Ref<HTMLButtonElement>;
  toggleShortcutLabel: string;
  onSelectGroup: (id: string) => void;
  onSelectSubscription: (id: string) => void;
  onSelectTeamEnvironment: (environment: TeamEnvironment) => void;
  onManageSubscriptions: () => void;
  onUpdateConfig: (updater: (config: AppConfig) => AppConfig) => void;
  header: React.ReactNode;
  footer: React.ReactNode;
}

export function Sidebar({
  config,
  diagnostics,
  selectedGroupId,
  selectedSubscriptionId,
  selectedTeamEnvId,
  teamEnvironments,
  collapsed,
  onCollapse,
  collapseButtonRef,
  toggleShortcutLabel,
  onSelectGroup,
  onSelectSubscription,
  onSelectTeamEnvironment,
  onManageSubscriptions,
  onUpdateConfig,
  header,
  footer,
}: SidebarProps) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingName, setEditingName] = useState('');
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const pendingRenameRef = useRef<string | null>(null);

  const diagByGroup = useMemo(() => {
    const map = new Map<string, GroupDiagnostics>();
    for (const diag of diagnostics) map.set(diag.groupId, diag);
    return map;
  }, [diagnostics]);

  const envGroups = useMemo(
    () => config.groups.filter((group) => group.kind === 'environment'),
    [config.groups],
  );

  const activeGeneral = useMemo(
    () =>
      config.activeGeneralGroups
        .map((id) => config.groups.find((group) => group.id === id))
        .filter((group): group is RuleGroup => Boolean(group)),
    [config.activeGeneralGroups, config.groups],
  );

  const inactiveGeneral = useMemo(
    () =>
      config.groups.filter(
        (group) => group.kind === 'general' && !config.activeGeneralGroups.includes(group.id),
      ),
    [config.groups, config.activeGeneralGroups],
  );

  const startRename = (group: RuleGroup) => {
    setEditingId(group.id);
    setEditingName(group.name);
  };

  const commitRename = () => {
    if (!editingId) return;
    const name = editingName.trim();
    if (name) {
      onUpdateConfig((cfg) => ({
        ...cfg,
        groups: cfg.groups.map((group) =>
          group.id === editingId ? { ...group, name } : group,
        ),
      }));
    }
    setEditingId(null);
  };

  const addGroup = (kind: GroupKind) => {
    const id = newId(kind === 'environment' ? 'env' : 'gen');
    const name = kind === 'environment' ? '新环境' : '新通用规则';
    onUpdateConfig((cfg) => {
      const group: RuleGroup = { id, name, kind, enabled: true, content: '' };
      if (kind === 'environment') {
        return { ...cfg, groups: [...cfg.groups, group], activeEnvGroup: id };
      }
      return {
        ...cfg,
        groups: [...cfg.groups, group],
        activeGeneralGroups: [...cfg.activeGeneralGroups, id],
      };
    });
    onSelectGroup(id);
    setEditingId(id);
    setEditingName(name);
  };

  const deleteGroup = (id: string) => {
    onUpdateConfig((cfg) => ({
      ...cfg,
      groups: cfg.groups.filter((group) => group.id !== id),
      activeEnvGroup: cfg.activeEnvGroup === id ? null : cfg.activeEnvGroup,
      activeGeneralGroups: cfg.activeGeneralGroups.filter((groupId) => groupId !== id),
    }));
    if (selectedGroupId === id) {
      const remaining = config.groups.filter((group) => group.id !== id);
      onSelectGroup(remaining[0]?.id ?? '');
    }
    setDeletingId(null);
  };

  /** Environments are exclusive; choosing the active one again turns it off. */
  const toggleEnvironment = (id: string) => {
    onUpdateConfig((cfg) => {
      const active = isGroupActive(cfg, id);
      return {
        ...cfg,
        activeEnvGroup: active ? null : id,
        groups: active ? cfg.groups : enableGroup(cfg.groups, id),
      };
    });
  };

  const toggleGeneral = (id: string, on: boolean) => {
    onUpdateConfig((cfg) => {
      // Keep the position so that turning it back on restores its priority.
      // 保留位置，重新启用时恢复原来的优先级。
      if (!on) {
        return {
          ...cfg,
          groups: cfg.groups.map((group) =>
            group.id === id ? { ...group, enabled: false } : group,
          ),
        };
      }
      return {
        ...cfg,
        activeGeneralGroups: cfg.activeGeneralGroups.includes(id)
          ? cfg.activeGeneralGroups
          : [...cfg.activeGeneralGroups, id],
        groups: enableGroup(cfg.groups, id),
      };
    });
  };

  const reorderGeneral = (from: number, to: number) => {
    if (from === to) return;
    onUpdateConfig((cfg) => {
      const next = [...cfg.activeGeneralGroups];
      const [moved] = next.splice(from, 1);
      next.splice(to, 0, moved);
      return { ...cfg, activeGeneralGroups: next };
    });
  };

  const toggleSubscription = (id: string, enabled: boolean) => {
    onUpdateConfig((cfg) => ({
      ...cfg,
      subscriptions: cfg.subscriptions.map((sub) =>
        sub.id === id ? { ...sub, enabled } : sub,
      ),
    }));
  };

  const renderSubscriptionRow = (sub: RemoteSubscription) => {
    const diag = diagByGroup.get(sub.id);
    return (
      <Row
        key={sub.id}
        selected={selectedSubscriptionId === sub.id && !selectedTeamEnvId}
        dimmed={!sub.enabled}
        leading={<Cloud className="h-3.5 w-3.5 text-muted-foreground" />}
        name={sub.name}
        onSelect={() => onSelectSubscription(sub.id)}
      >
        {sub.pendingDiff ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <Badge variant="warning" className="relative z-10">
                待确认
              </Badge>
            </TooltipTrigger>
            <TooltipContent>
              新增 {sub.pendingDiff.added.length} 行，删除 {sub.pendingDiff.removed.length}{' '}
              行，确认后生效
            </TooltipContent>
          </Tooltip>
        ) : null}
        <Issues
          errors={diag?.errors.length ?? 0}
          conflicts={diag?.conflicts.length ?? 0}
          exceptions={diag?.exceptions.length ?? 0}
          failure={sub.lastError}
        />
        <Switch
          checked={sub.enabled}
          onCheckedChange={(checked) => toggleSubscription(sub.id, checked)}
          aria-label={`启用「${sub.name}」`}
          className="relative z-10"
        />
      </Row>
    );
  };

  const renderEnvironmentRadio = (id: string, name: string, active: boolean) => (
    <Tooltip>
      <TooltipTrigger asChild>
        <RadioGroupItem
          value={id}
          aria-label={`使用「${name}」`}
          // Choosing another item goes through onValueChange. / 选择其他项由 onValueChange 处理。
          onClick={() => active && toggleEnvironment(id)}
          // Arrow keys only move focus; Space switches, since switching affects every device.
          // 方向键只移动焦点，按空格才切换，避免误切影响所有设备。
          onFocus={(event) => event.preventDefault()}
          className="relative z-10"
        />
      </TooltipTrigger>
      <TooltipContent side="right">
        {active ? '正在使用，再次点击停用' : '切换到此环境'}
      </TooltipContent>
    </Tooltip>
  );

  const renderTeamEnvironmentRow = (environment: TeamEnvironment) => (
    <Row
      key={environment.id}
      selected={selectedTeamEnvId === environment.id}
      name={environment.name}
      onSelect={() => onSelectTeamEnvironment(environment)}
      leading={renderEnvironmentRadio(
        environment.id,
        environment.name,
        config.activeEnvGroup === environment.id,
      )}
    >
      <Tooltip>
        <TooltipTrigger asChild>
          <span
            aria-label={`来自「${environment.subscriptionName}」`}
            className="relative z-10 shrink-0 text-muted-foreground"
          >
            <Cloud className="h-3.5 w-3.5" />
          </span>
        </TooltipTrigger>
        <TooltipContent side="right">来自「{environment.subscriptionName}」</TooltipContent>
      </Tooltip>
    </Row>
  );

  const renderRow = (group: RuleGroup, index?: number) => {
    const diag = diagByGroup.get(group.id);
    const isEnv = group.kind === 'environment';
    const active = isGroupActive(config, group.id);
    const errors = diag?.errors.length ?? 0;
    const conflicts = diag?.conflicts.length ?? 0;
    const draggable = index !== undefined && activeGeneral.length > 1;
    const issues = (
      <Issues
        errors={errors}
        conflicts={conflicts}
        exceptions={diag?.exceptions.length ?? 0}
      />
    );

    if (editingId === group.id) {
      return (
        <div key={group.id} className="flex h-8 items-center px-1">
          <Input
            autoFocus
            value={editingName}
            aria-label="分组名称"
            onFocus={(event) => event.target.select()}
            onChange={(event) => setEditingName(event.target.value)}
            onBlur={commitRename}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if (event.key === 'Enter') commitRename();
              if (event.key === 'Escape') setEditingId(null);
            }}
            className="h-7 px-2"
          />
        </div>
      );
    }

    return (
      <Row
        key={group.id}
        selected={selectedGroupId === group.id}
        dimmed={!active && !isEnv}
        dragging={index !== undefined && dragIndex === index}
        onSelect={() => onSelectGroup(group.id)}
        onRename={() => startRename(group)}
        name={group.name}
        drag={
          draggable
            ? {
                draggable: true,
                onDragStart: (event) => {
                  setDragIndex(index);
                  event.dataTransfer.effectAllowed = 'move';
                  event.dataTransfer.setData('text/plain', group.id);
                },
                onDragOver: (event) => {
                  if (dragIndex !== null) event.preventDefault();
                },
                onDrop: (event) => {
                  event.preventDefault();
                  if (dragIndex !== null) reorderGeneral(dragIndex, index);
                  setDragIndex(null);
                },
                onDragEnd: () => setDragIndex(null),
              }
            : undefined
        }
        leading={
          isEnv ? (
            renderEnvironmentRadio(group.id, group.name, active)
          ) : index !== undefined ? (
            <>
              <span
                className={cn(
                  'text-xs tabular-nums text-muted-foreground',
                  draggable && 'group-hover:hidden',
                )}
              >
                {index + 1}
              </span>
              {draggable ? (
                <GripVertical className="hidden h-3.5 w-3.5 cursor-grab text-muted-foreground group-hover:block" />
              ) : null}
            </>
          ) : null
        }
      >
        {isEnv ? issues : null}
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label={`「${group.name}」的更多操作`}
              className="relative z-10 shrink-0 opacity-0 focus-visible:opacity-100 group-hover:opacity-100 data-[state=open]:opacity-100"
            >
              <Ellipsis className="h-3.5 w-3.5" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent
            align="start"
            className="min-w-36"
            onCloseAutoFocus={(event) => {
              // Rename only after the menu has released focus. / 菜单释放焦点后再进入重命名。
              if (pendingRenameRef.current !== group.id) return;
              pendingRenameRef.current = null;
              event.preventDefault();
              startRename(group);
            }}
          >
            <DropdownMenuItem
              onSelect={() => {
                pendingRenameRef.current = group.id;
              }}
            >
              重命名
            </DropdownMenuItem>
            {draggable ? (
              <>
                <DropdownMenuItem
                  disabled={index === 0}
                  onSelect={() => reorderGeneral(index, index - 1)}
                >
                  提高优先级
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={index === activeGeneral.length - 1}
                  onSelect={() => reorderGeneral(index, index + 1)}
                >
                  降低优先级
                </DropdownMenuItem>
              </>
            ) : null}
            <DropdownMenuSeparator />
            <DropdownMenuItem
              className="text-destructive"
              onSelect={() => setDeletingId(group.id)}
            >
              删除…
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        {isEnv ? null : issues}
        {isEnv ? null : (
          <Switch
            checked={active}
            onCheckedChange={(checked) => toggleGeneral(group.id, checked)}
            aria-label={`启用「${group.name}」`}
            className="relative z-10"
          />
        )}
      </Row>
    );
  };

  const activeEnvId =
    [...envGroups, ...teamEnvironments].find((env) => isGroupActive(config, env.id))?.id ?? '';
  const deletingGroup = config.groups.find((group) => group.id === deletingId);

  return (
    <aside
      id="app-sidebar"
      aria-hidden={collapsed || undefined}
      inert={collapsed}
      className={cn(
        'shrink-0 overflow-hidden bg-sidebar transition-[width,border-color] duration-200 ease-out',
        collapsed ? 'w-0 border-r-0' : 'w-[248px] border-r border-border',
      )}
    >
      <div className="flex h-full w-[248px] flex-col">
        <div
          data-tauri-drag-region
          className="flex h-10 shrink-0 items-center justify-between gap-2 pl-4 pr-2 overlay-titlebar:pl-22"
        >
          <div
            data-tauri-drag-region
            className="flex min-w-0 items-center gap-2 text-[14px] font-semibold tracking-[-0.01em]"
          >
            <BrandLogo className="pointer-events-none h-[18px] w-[18px]" />
            <span data-tauri-drag-region className="truncate">
              HostDNS
            </span>
          </div>
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                ref={collapseButtonRef}
                variant="ghost"
                size="icon-sm"
                aria-label="收起侧边栏"
                aria-controls="app-sidebar"
                aria-expanded={!collapsed}
                onClick={onCollapse}
                className="shrink-0"
              >
                <PanelLeft className="h-4 w-4" aria-hidden="true" />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="bottom" align="end">
              收起侧边栏 ({toggleShortcutLabel})
            </TooltipContent>
          </Tooltip>
        </div>
        <div className="px-3 pb-2">{header}</div>

      <ScrollArea className="flex-1">
        <nav aria-label="规则来源" className="px-3 pb-4">
        <SectionHeader title="环境" action="新建环境" onAction={() => addGroup('environment')} />
        <RadioGroup
          aria-label="当前环境"
          className="gap-px"
          value={activeEnvId}
          onValueChange={toggleEnvironment}
        >
          {envGroups.map((group) => renderRow(group))}
          {teamEnvironments.map(renderTeamEnvironmentRow)}
        </RadioGroup>
        {envGroups.length + teamEnvironments.length === 0 ? (
          <EmptyRow onClick={() => addGroup('environment')}>新建第一个环境</EmptyRow>
        ) : null}

        <SectionHeader
          title="通用规则"
          hint="在所有环境下都生效。同一域名命中多条时，依次采用：自己的环境、通用规则（按序号）、团队下发的环境、订阅中的共享规则、上游 DNS。精确域名始终优先于泛域名。"
          action="新建通用规则"
          onAction={() => addGroup('general')}
        />
        <div className="space-y-px">
          {activeGeneral.map((group, index) => renderRow(group, index))}
          {inactiveGeneral.map((group) => renderRow(group))}
        </div>
        {activeGeneral.length + inactiveGeneral.length === 0 ? (
          <EmptyRow onClick={() => addGroup('general')}>添加各环境共用的规则</EmptyRow>
        ) : null}

        <SectionHeader title="远程订阅" action="管理订阅" onAction={onManageSubscriptions} />
        <div className="space-y-px">{config.subscriptions.map(renderSubscriptionRow)}</div>
        {config.subscriptions.length === 0 ? (
          <EmptyRow onClick={onManageSubscriptions}>添加团队的规则或整套环境</EmptyRow>
        ) : null}
        </nav>
      </ScrollArea>

      <Separator />
      <div className="flex shrink-0 items-center gap-1 p-2">{footer}</div>

      <AlertDialog
        open={deletingId !== null}
        onOpenChange={(open) => !open && setDeletingId(null)}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除「{deletingGroup?.name ?? ''}」？</AlertDialogTitle>
            <AlertDialogDescription>其中的规则会一并删除，且无法恢复。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction onClick={() => deletingId && deleteGroup(deletingId)}>
              删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      </div>
    </aside>
  );
}

function isGroupActive(config: AppConfig, id: string): boolean {
  const group = config.groups.find((item) => item.id === id);
  // Not one of the user's groups: an environment delivered by the team.
  if (!group) return config.activeEnvGroup === id;
  if (!group.enabled) return false;
  return group.kind === 'environment'
    ? config.activeEnvGroup === id
    : config.activeGeneralGroups.includes(id);
}

function enableGroup(groups: RuleGroup[], id: string): RuleGroup[] {
  return groups.map((group) => (group.id === id ? { ...group, enabled: true } : group));
}

function SectionHeader({
  title,
  hint,
  action,
  onAction,
}: {
  title: string;
  hint?: string;
  action: string;
  onAction: () => void;
}) {
  return (
    <div className="mt-4 flex h-7 items-center gap-1 pl-2 pr-1">
      <h2 className="text-xs font-medium text-muted-foreground">{title}</h2>
      {hint ? (
        <Tooltip>
          <TooltipTrigger asChild>
            <Button variant="ghost" size="icon-xs" aria-label="匹配优先级说明" className="h-5 w-5">
              <Info className="h-3 w-3" />
            </Button>
          </TooltipTrigger>
          <TooltipContent side="right" className="leading-5">
            {hint}
          </TooltipContent>
        </Tooltip>
      ) : null}
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label={action}
            onClick={onAction}
            className="ml-auto"
          >
            <Plus className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent>{action}</TooltipContent>
      </Tooltip>
    </div>
  );
}

function EmptyRow({ onClick, children }: { onClick: () => void; children: React.ReactNode }) {
  return (
    <Button
      variant="ghost"
      onClick={onClick}
      className="w-full justify-start gap-2 px-2 font-normal"
    >
      <span className="inline-flex w-4 shrink-0 justify-center">
        <Plus className="h-3.5 w-3.5" />
      </span>
      {children}
    </Button>
  );
}

/** A list row whose whole area selects the item while trailing controls stay separate. */
function Row({
  selected,
  dimmed = false,
  dragging = false,
  leading,
  name,
  onSelect,
  onRename,
  drag,
  children,
}: {
  selected: boolean;
  dimmed?: boolean;
  dragging?: boolean;
  leading: React.ReactNode;
  name: string;
  onSelect: () => void;
  onRename?: () => void;
  drag?: React.HTMLAttributes<HTMLDivElement> & { draggable: boolean };
  children: React.ReactNode;
}) {
  return (
    <div
      {...drag}
      className={cn(
        'group relative flex h-8 items-center gap-2 rounded-md px-2 transition-colors',
        selected ? 'bg-accent' : 'hover:bg-accent/60',
        dragging && 'opacity-40',
      )}
    >
      <span className="inline-flex w-4 shrink-0 justify-center">{leading}</span>
      <Button
        variant="ghost"
        aria-current={selected || undefined}
        onClick={onSelect}
        onDoubleClick={onRename}
        className={cn(
          'h-full min-w-0 flex-1 justify-start px-0 font-normal text-foreground after:absolute after:inset-0 after:rounded-md hover:bg-transparent focus-visible:ring-0 focus-visible:after:ring-2 focus-visible:after:ring-ring',
          selected && 'font-medium',
          dimmed && !selected && 'text-muted-foreground',
        )}
      >
        <TruncatedText>{name}</TruncatedText>
      </Button>
      {children}
    </div>
  );
}

function Issues({
  errors,
  conflicts,
  exceptions,
  failure,
}: {
  errors: number;
  conflicts: number;
  exceptions: number;
  failure?: string | null;
}) {
  const messages = [
    failure ? `更新失败：${failure}` : null,
    errors > 0 ? `${errors} 行格式有误，已跳过` : null,
    conflicts > 0 ? `${conflicts} 条规则被更高优先级覆盖` : null,
    exceptions > 0 ? `${exceptions} 条泛域名规则有例外域名` : null,
  ].filter(Boolean);
  if (messages.length === 0) return null;
  const severe = Boolean(failure) || errors > 0;
  const Icon = severe ? CircleAlert : TriangleAlert;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          aria-label={messages.join('；')}
          className={cn('relative z-10 shrink-0', severe ? 'text-destructive' : 'text-warning')}
        >
          <Icon className="h-3.5 w-3.5" />
        </span>
      </TooltipTrigger>
      <TooltipContent side="right">
        {messages.map((message) => (
          <div key={message}>{message}</div>
        ))}
      </TooltipContent>
    </Tooltip>
  );
}
