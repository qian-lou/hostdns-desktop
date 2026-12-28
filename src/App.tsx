import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Copy,
  Loader2,
  Moon,
  RefreshCw,
  Settings,
  Sun,
  TriangleAlert,
} from 'lucide-react';
import { toast } from 'sonner';
import { bridge } from '@/lib/bridge';
import type {
  AppConfig,
  ConnectionInfo,
  CoreEvent,
  LogRecord,
  StateSnapshot,
  SystemServiceInfo,
  TeamEnvironment,
  ThemeMode,
} from '@/lib/types';
import { cn, copyText, downloadText, formatTime, newId } from '@/lib/utils';
import { exportSwitchHosts, parseSwitchHosts } from '@/lib/hosts-format';
import { environmentLine, exportTeamDocument } from '@/lib/team';
import { TopBar } from '@/components/TopBar';
import { Sidebar } from '@/components/Sidebar';
import { ServiceCard } from '@/components/ServiceCard';
import { EditorEmptyHint } from '@/components/EditorEmptyHint';
import { RuleEditor } from '@/components/RuleEditor';
import { LogPanel } from '@/components/LogPanel';
import { GuideModal } from '@/components/GuideModal';
import { SettingsModal, type SettingsTab } from '@/components/SettingsModal';
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { ScrollArea } from '@/components/ui/scroll-area';
import { Separator } from '@/components/ui/separator';
import { Toaster } from '@/components/ui/sonner';
import { TruncatedText } from '@/components/TruncatedText';

const MAX_LOGS = 10_000;
const MAX_SAVE_RETRY_MS = 30_000;
const SIDEBAR_COLLAPSED_KEY = 'hostdns-sidebar-collapsed';
const IS_MAC = typeof navigator !== 'undefined' && navigator.userAgent.includes('Mac');
const SIDEBAR_SHORTCUT_LABEL = IS_MAC ? '⌘B' : 'Ctrl+B';

function initialTheme(): ThemeMode {
  const stored = localStorage.getItem('hostdns-theme');
  if (stored === 'light' || stored === 'dark') return stored;
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

function initialSidebarCollapsed(): boolean {
  try {
    return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === 'true';
  } catch {
    return false;
  }
}

export default function App() {
  const [snapshot, setSnapshot] = useState<StateSnapshot | null>(null);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [connection, setConnection] = useState<ConnectionInfo>({
    connected: false,
    message: '正在连接 hostdns-core…',
  });
  const [logs, setLogs] = useState<LogRecord[]>([]);
  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(null);
  const [selectedSubscriptionId, setSelectedSubscriptionId] = useState<string | null>(null);
  const [selectedTeamEnvId, setSelectedTeamEnvId] = useState<string | null>(null);
  const [systemService, setSystemService] = useState<SystemServiceInfo | null>(null);
  const [serviceBusy, setServiceBusy] = useState(false);
  const [dismissedDiffKey, setDismissedDiffKey] = useState<string | null>(null);
  const [theme, setTheme] = useState<ThemeMode>(initialTheme);
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(initialSidebarCollapsed);
  const [guideOpen, setGuideOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>('basic');
  const [busy, setBusy] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);
  const [dismissedErrorKey, setDismissedErrorKey] = useState<string | null>(null);
  const [logPercent, setLogPercent] = useState(40);

  const configRef = useRef<AppConfig | null>(null);
  const snapshotRef = useRef<StateSnapshot | null>(null);
  const dirtyRef = useRef(false);
  const editSeqRef = useRef(0);
  const saveFailuresRef = useRef(0);
  const scheduleSaveRef = useRef<(delay: number) => void>(() => {});
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mainRef = useRef<HTMLDivElement>(null);
  const draggingRef = useRef(false);
  const collapseButtonRef = useRef<HTMLButtonElement>(null);
  const expandButtonRef = useRef<HTMLButtonElement>(null);

  const showToast = useCallback(
    (message: string, tone: 'info' | 'success' | 'error' = 'info') => {
      const show = tone === 'error' ? toast.error : tone === 'success' ? toast.success : toast;
      show(message, { duration: tone === 'error' ? 6000 : 3200 });
    },
    [],
  );

  const applySnapshot = useCallback((next: StateSnapshot, forceConfig = false) => {
    snapshotRef.current = next;
    setSnapshot(next);
    if (forceConfig || !dirtyRef.current || !configRef.current) {
      configRef.current = next.config;
      setConfig(next.config);
      if (forceConfig) dirtyRef.current = false;
    }
  }, []);

  const handleCoreEvent = useCallback(
    (event: CoreEvent) => {
      if (event.type === 'logBatch') {
        if (event.records.length === 0) return;
        setLogs((prev) => {
          const next = prev.concat(event.records);
          if (next.length > MAX_LOGS) next.splice(0, next.length - MAX_LOGS);
          return next;
        });
      } else if (event.type === 'state') {
        applySnapshot(event.state);
      } else if (event.type === 'metrics') {
        setSnapshot((prev) =>
          prev
            ? {
                ...prev,
                metrics: event.metrics,
                devices: event.devices,
                droppedLogs: event.droppedLogs ?? prev.droppedLogs,
                probes: event.probes,
              }
            : prev,
        );
      }
    },
    [applySnapshot],
  );

  const refreshAll = useCallback(async () => {
    try {
      const [state, recent] = await Promise.all([bridge.getState(), bridge.getLogs()]);
      applySnapshot(state, !dirtyRef.current);
      setLogs(recent);
      // Reconnected with unsaved edits: save them now. / 重连后立即保存未提交的编辑。
      if (dirtyRef.current) scheduleSaveRef.current(0);
    } catch {
      // Connection status event will surface the error.
    }
  }, [applySnapshot]);

  useEffect(() => {
    let cancelled = false;
    const cleanups: Array<() => void> = [];
    const track = async (subscription: Promise<() => void>) => {
      try {
        const unsubscribe = await subscription;
        if (cancelled) unsubscribe();
        else cleanups.push(unsubscribe);
      } catch {
        // Without this subscription the initial load below still works.
      }
    };
    (async () => {
      // Listen before asking, or a connection made in between would go unnoticed.
      // 先监听再查询，否则两者之间建立的连接会被漏掉。
      await Promise.all([
        track(
          bridge.onCoreStatus((info) => {
            if (cancelled) return;
            setConnection(info);
            if (info.connected) void refreshAll();
          }),
        ),
        track(bridge.subscribeEvents({ onEvent: handleCoreEvent })),
        track(bridge.onLogsResumed(() => void refreshAll())),
      ]);
      if (cancelled) return;
      try {
        const info = await bridge.getConnection();
        if (cancelled) return;
        setConnection(info);
        if (info.connected) await refreshAll();
      } catch (error) {
        if (!cancelled) setConnection({ connected: false, message: String(error) });
      }
    })();
    return () => {
      cancelled = true;
      cleanups.forEach((cleanup) => cleanup());
    };
  }, [applySnapshot, handleCoreEvent, refreshAll]);

  useEffect(() => {
    document.documentElement.classList.toggle('dark', theme === 'dark');
    localStorage.setItem('hostdns-theme', theme);
  }, [theme]);

  useEffect(() => {
    try {
      localStorage.setItem(SIDEBAR_COLLAPSED_KEY, String(sidebarCollapsed));
    } catch {
      // Ignore storage quota or privacy-mode errors. / 忽略存储异常。
    }
  }, [sidebarCollapsed]);

  const setSidebarState = useCallback((nextCollapsed: boolean, restoreFocus = false) => {
    const activeEl = document.activeElement;
    const sidebarEl = document.getElementById('app-sidebar');
    const shouldFocusExpand =
      nextCollapsed && (restoreFocus || Boolean(sidebarEl && activeEl && sidebarEl.contains(activeEl)));
    const shouldFocusCollapse =
      !nextCollapsed && (restoreFocus || activeEl === expandButtonRef.current);

    setSidebarCollapsed(nextCollapsed);

    if (shouldFocusExpand) {
      requestAnimationFrame(() => expandButtonRef.current?.focus());
    } else if (shouldFocusCollapse) {
      requestAnimationFrame(() => collapseButtonRef.current?.focus());
    }
  }, []);

  useEffect(() => {
    if (!config) return;
    setSelectedSubscriptionId((prev) => {
      if (prev && config.subscriptions.some((sub) => sub.id === prev)) return prev;
      // Someone who only uses the team's rules has nothing else to show.
      return config.groups.length === 0 ? (config.subscriptions[0]?.id ?? null) : null;
    });
    setSelectedGroupId((prev) => {
      if (prev && config.groups.some((group) => group.id === prev)) return prev;
      if (
        selectedSubscriptionId &&
        config.subscriptions.some((sub) => sub.id === selectedSubscriptionId)
      ) {
        return null;
      }
      // The active environment may belong to the team instead.
      const own = [config.activeEnvGroup, config.activeGeneralGroups[0]].find((id) =>
        config.groups.some((group) => group.id === id),
      );
      return own ?? config.groups[0]?.id ?? null;
    });
  }, [config, selectedSubscriptionId]);

  useEffect(() => {
    return () => {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    };
  }, []);

  /** Save the latest local config; edits stay local and are retried until saved. */
  const flushConfig = useCallback(async () => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const next = configRef.current;
    if (!next || !dirtyRef.current) return;
    const seq = editSeqRef.current;
    setSaving(true);
    try {
      const result = await bridge.saveConfig(next);
      saveFailuresRef.current = 0;
      if (editSeqRef.current !== seq) return;
      setSaveFailed(false);
      setSaving(false);
      applySnapshot(result, true);
    } catch (error) {
      if (editSeqRef.current !== seq) return;
      const failures = saveFailuresRef.current;
      saveFailuresRef.current = failures + 1;
      setSaving(false);
      setSaveFailed(true);
      if (failures === 0) {
        showToast(`自动保存失败，将自动重试：${String(error)}`, 'error');
      }
      scheduleSaveRef.current(Math.min(MAX_SAVE_RETRY_MS, 2000 * 2 ** failures));
    }
  }, [applySnapshot, showToast]);

  const scheduleSave = useCallback(
    (delay: number) => {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => void flushConfig(), delay);
    },
    [flushConfig],
  );
  scheduleSaveRef.current = scheduleSave;

  const updateConfig = useCallback(
    (updater: (cfg: AppConfig) => AppConfig, delay = 150) => {
      const current = configRef.current;
      if (!current) return;
      const next = updater(current);
      configRef.current = next;
      setConfig(next);
      dirtyRef.current = true;
      editSeqRef.current += 1;
      saveFailuresRef.current = 0;
      setSaving(true);
      scheduleSave(delay);
    },
    [scheduleSave],
  );

  /**
   * Save settings on top of the latest local config. Unlike automatic saving, a
   * failure undoes the change so the dialog can report it.
   */
  const saveSettings = useCallback(
    async (updater: (cfg: AppConfig) => AppConfig) => {
      const previous = configRef.current;
      if (!previous) return false;
      const hadUnsavedEdits = dirtyRef.current;
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const next = updater(previous);
      configRef.current = next;
      setConfig(next);
      dirtyRef.current = true;
      editSeqRef.current += 1;
      const seq = editSeqRef.current;
      setSaving(true);
      try {
        const result = await bridge.saveConfig(next);
        saveFailuresRef.current = 0;
        if (editSeqRef.current === seq) {
          setSaveFailed(false);
          setSaving(false);
          applySnapshot(result, true);
        }
        return true;
      } catch (error) {
        showToast(`保存设置失败：${String(error)}`, 'error');
        if (editSeqRef.current === seq) {
          configRef.current = previous;
          setConfig(previous);
          dirtyRef.current = hadUnsavedEdits;
          setSaving(false);
          if (hadUnsavedEdits) scheduleSave(2000);
        }
        return false;
      }
    },
    [applySnapshot, scheduleSave, showToast],
  );

  const handleStartService = useCallback(async () => {
    setBusy(true);
    try {
      const result = await bridge.startService();
      applySnapshot(result);
      showToast('DNS 服务已启动', 'success');
    } catch (error) {
      showToast(`启动失败：${String(error)}`, 'error');
      try {
        const state = await bridge.getState();
        applySnapshot(state);
      } catch {
        // ignore
      }
    } finally {
      setBusy(false);
    }
  }, [applySnapshot, showToast]);

  const handleStopService = useCallback(async () => {
    setBusy(true);
    try {
      const result = await bridge.stopService();
      applySnapshot(result);
      showToast('DNS 服务已停止', 'info');
    } catch (error) {
      showToast(`停止失败：${String(error)}`, 'error');
    } finally {
      setBusy(false);
    }
  }, [applySnapshot, showToast]);

  const handleEditorChange = useCallback(
    (content: string) => {
      if (!selectedGroupId) return;
      updateConfig(
        (cfg) => ({
          ...cfg,
          groups: cfg.groups.map((group) =>
            group.id === selectedGroupId ? { ...group, content } : group,
          ),
        }),
        300,
      );
    },
    [selectedGroupId, updateConfig],
  );

  const handleImportSystemHosts = useCallback(async () => {
    try {
      const content = await bridge.readSystemHosts();
      const id = newId('gen');
      updateConfig(
        (cfg) => {
          const existing = new Set(cfg.groups.map((group) => group.name));
          let name = '系统 Hosts';
          let suffix = 2;
          while (existing.has(name)) {
            name = `系统 Hosts (${suffix})`;
            suffix += 1;
          }
          return {
            ...cfg,
            groups: [
              ...cfg.groups,
              { id, name, kind: 'general', enabled: true, content },
            ],
            activeGeneralGroups: [...cfg.activeGeneralGroups, id],
          };
        },
        50,
      );
      setSelectedGroupId(id);
      showToast('已把系统 hosts 导入为通用规则', 'success');
    } catch (error) {
      showToast(`导入系统 hosts 失败：${String(error)}`, 'error');
    }
  }, [showToast, updateConfig]);

  const handleImportSwitchHostsFile = useCallback(
    async (file: File) => {
      try {
        const text = await file.text();
        const imported = parseSwitchHosts(text);
        if (imported.length === 0) {
          showToast('文件中没有可导入的规则', 'error');
          return;
        }
        const created = imported.map((item, index) => ({
          id: newId('gen'),
          name: item.name || `导入分组 ${index + 1}`,
          kind: 'general' as const,
          enabled: true,
          content: item.content,
        }));
        updateConfig(
          (cfg) => ({
            ...cfg,
            groups: [...cfg.groups, ...created],
            activeGeneralGroups: [...cfg.activeGeneralGroups, ...created.map((group) => group.id)],
          }),
          50,
        );
        setSelectedGroupId(created[0].id);
        showToast(`已导入 ${created.length} 个分组`, 'success');
      } catch (error) {
        showToast(`导入 SwitchHosts 文件失败：${String(error)}`, 'error');
      }
    },
    [showToast, updateConfig],
  );

  const handleExportSwitchHosts = useCallback(() => {
    if (!config) return;
    downloadText('hostdns-switchhosts.hosts', exportSwitchHosts(config.groups));
    showToast('已导出 SwitchHosts 文件', 'success');
  }, [config, showToast]);

  const handleExportClipboard = useCallback(async () => {
    if (!config) return;
    const ok = await copyText(exportSwitchHosts(config.groups));
    showToast(ok ? '已复制 SwitchHosts 格式到剪贴板' : '复制失败', ok ? 'success' : 'error');
  }, [config, showToast]);

  const handleExportTeamDocument = useCallback(() => {
    if (!config) return;
    downloadText('hostdns-team.txt', exportTeamDocument(config));
    showToast('已导出团队配置文件', 'success');
  }, [config, showToast]);

  const refreshSystemService = useCallback(async () => {
    try {
      setSystemService(await bridge.getSystemService());
    } catch {
      // Without this information the service section stays hidden.
    }
  }, []);

  useEffect(() => {
    void refreshSystemService();
  }, [connection.connected, refreshSystemService]);

  const changeSystemService = useCallback(
    async (change: () => Promise<string>, failure: string) => {
      setServiceBusy(true);
      try {
        // The rules are copied from disk, so save pending edits first.
        await flushConfig();
        if (dirtyRef.current && snapshotRef.current) throw new Error('有修改尚未保存，请稍后重试');
        showToast(await change(), 'success');
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        showToast(`${failure}：${message}`, 'error');
      } finally {
        await refreshSystemService();
        await refreshAll();
        setServiceBusy(false);
      }
    },
    [flushConfig, refreshAll, refreshSystemService, showToast],
  );

  const handleInstallService = useCallback(
    () =>
      void changeSystemService(async () => {
        await bridge.installSystemService();
        return '系统服务已就绪，手机可以连接了';
      }, '安装系统服务失败'),
    [changeSystemService],
  );

  const handleUninstallService = useCallback(
    () =>
      void changeSystemService(
        async () => (await bridge.uninstallSystemService()) ?? '系统服务已卸载，规则已保留',
        '卸载系统服务失败',
      ),
    [changeSystemService],
  );

  const handleApplyResolver = useCallback(
    async (domains: string[]) => {
      try {
        const result = await bridge.applyResolver(domains);
        applySnapshot(result);
        showToast('已应用指定域名', 'success');
      } catch (error) {
        showToast(`应用域名失败：${String(error)}`, 'error');
      }
    },
    [applySnapshot, showToast],
  );

  const handleRemoveResolver = useCallback(async () => {
    try {
      const result = await bridge.removeResolver();
      applySnapshot(result);
      showToast('已移除指定域名', 'success');
    } catch (error) {
      showToast(`移除域名失败：${String(error)}`, 'error');
    }
  }, [applySnapshot, showToast]);

  const applySubscriptionSnapshot = useCallback(
    (result: StateSnapshot) => {
      if (dirtyRef.current && configRef.current) {
        const merged = { ...configRef.current, subscriptions: result.config.subscriptions };
        configRef.current = merged;
        setConfig(merged);
        snapshotRef.current = result;
        setSnapshot(result);
      } else {
        applySnapshot(result, true);
      }
    },
    [applySnapshot],
  );

  const handleSelectGroup = useCallback((id: string) => {
    setSelectedGroupId(id);
    setSelectedSubscriptionId(null);
    setSelectedTeamEnvId(null);
  }, []);

  const handleSelectSubscription = useCallback((id: string) => {
    setSelectedSubscriptionId(id);
    setSelectedTeamEnvId(null);
  }, []);

  const handleSelectTeamEnvironment = useCallback((environment: TeamEnvironment) => {
    setSelectedSubscriptionId(environment.subscriptionId);
    setSelectedTeamEnvId(environment.id);
  }, []);

  const handleManageSubscriptions = useCallback(() => {
    setSettingsTab('subscriptions');
    setSettingsOpen(true);
  }, []);

  const handleFetchSubscription = useCallback(
    async (id: string) => {
      try {
        const result = await bridge.fetchSubscription(id);
        applySubscriptionSnapshot(result);
        const sub = result.config.subscriptions.find((item) => item.id === id);
        if (sub?.pendingDiff) {
          showToast('订阅有新内容，确认后生效', 'success');
        } else {
          showToast('订阅已是最新', 'success');
        }
      } catch (error) {
        showToast(`更新订阅失败：${String(error)}`, 'error');
        try {
          const state = await bridge.getState();
          applySubscriptionSnapshot(state);
        } catch {
          // ignore
        }
      }
    },
    [applySubscriptionSnapshot, showToast],
  );

  const handleAcknowledgeSubscriptionDiff = useCallback(
    async (id: string, fetchedAtMs: number) => {
      try {
        const result = await bridge.acknowledgeSubscriptionDiff(id, fetchedAtMs);
        applySubscriptionSnapshot(result);
        showToast('变更已确认，规则已生效', 'success');
      } catch (error) {
        showToast(`确认变更失败：${String(error)}`, 'error');
      }
    },
    [applySubscriptionSnapshot, showToast],
  );

  const handleEnableGlobalTakeover = useCallback(async () => {
    try {
      const result = await bridge.enableGlobalTakeover();
      applySnapshot(result);
      showToast('本机全部域名已改用 HostDNS', 'success');
    } catch (error) {
      showToast(`开启失败：${String(error)}`, 'error');
    }
  }, [applySnapshot, showToast]);

  const handleDisableGlobalTakeover = useCallback(async () => {
    try {
      const result = await bridge.disableGlobalTakeover();
      applySnapshot(result);
      showToast('已恢复原来的 DNS', 'success');
    } catch (error) {
      showToast(`恢复原 DNS 失败：${String(error)}`, 'error');
    }
  }, [applySnapshot, showToast]);

  const handleResetSystemDns = useCallback(async () => {
    try {
      const result = await bridge.resetSystemDns();
      applySnapshot(result);
      showToast('已重置系统 DNS', 'success');
    } catch (error) {
      showToast(`重置系统 DNS 失败：${String(error)}`, 'error');
    }
  }, [applySnapshot, showToast]);

  const handleAcknowledgeRecovery = useCallback(async () => {
    try {
      const result = await bridge.acknowledgeRecovery();
      applySnapshot(result);
    } catch (error) {
      showToast(`操作失败：${String(error)}`, 'error');
    }
  }, [applySnapshot, showToast]);

  const handleClearLogs = useCallback(async () => {
    try {
      await bridge.clearLogs();
      setLogs([]);
    } catch (error) {
      showToast(`清空日志失败：${String(error)}`, 'error');
    }
  }, [showToast]);

  const handleUiConfig = useCallback(
    (updater: (cfg: AppConfig) => AppConfig) => updateConfig(updater, 120),
    [updateConfig],
  );

  const handleActivateSelected = useCallback(() => {
    handleUiConfig((cfg) => {
      const group = cfg.groups.find((item) => item.id === selectedGroupId);
      if (!group) return cfg;
      const groups = cfg.groups.map((item) =>
        item.id === group.id ? { ...item, enabled: true } : item,
      );
      if (group.kind === 'environment') return { ...cfg, groups, activeEnvGroup: group.id };
      return {
        ...cfg,
        groups,
        activeGeneralGroups: cfg.activeGeneralGroups.includes(group.id)
          ? cfg.activeGeneralGroups
          : [...cfg.activeGeneralGroups, group.id],
      };
    });
  }, [handleUiConfig, selectedGroupId]);

  const handleCopyTestCommand = useCallback(
    async (command: string) => {
      const ok = await copyText(command);
      showToast(ok ? '已复制命令' : '复制失败', ok ? 'success' : 'error');
    },
    [showToast],
  );

  const selectedGroup = useMemo(
    () => config?.groups.find((group) => group.id === selectedGroupId) ?? null,
    [config, selectedGroupId],
  );
  const selectedSubscription = useMemo(
    () =>
      config?.subscriptions.find((sub) => sub.id === selectedSubscriptionId) ?? null,
    [config, selectedSubscriptionId],
  );
  const teamEnvironments = useMemo(
    () =>
      (snapshot?.teamEnvironments ?? []).filter((environment) =>
        config?.subscriptions.some(
          (sub) => sub.id === environment.subscriptionId && sub.enabled,
        ),
      ),
    [config, snapshot],
  );
  const selectedTeamEnv = selectedSubscription
    ? (teamEnvironments.find((environment) => environment.id === selectedTeamEnvId) ?? null)
    : null;
  const selectedDiagnostics = useMemo(
    () =>
      snapshot?.diagnostics.find(
        (diag) => diag.groupId === (selectedSubscription?.id ?? selectedGroupId),
      ),
    [snapshot, selectedGroupId, selectedSubscription],
  );
  const pendingDiffSub = useMemo(() => {
    if (!config) return null;
    const pending = config.subscriptions.filter((item) => item.pendingDiff);
    const sub = pending.find((item) => item.id === selectedSubscriptionId) ?? pending[0];
    if (!sub || !sub.pendingDiff) return null;
    const key = `${sub.id}:${sub.pendingDiff.fetchedAtMs}`;
    if (dismissedDiffKey === key) return null;
    return { sub, diff: sub.pendingDiff, key };
  }, [config, dismissedDiffKey, selectedSubscriptionId]);

  const serviceError = snapshot?.service.state === 'error' ? snapshot.service : null;
  const errorKey = serviceError ? serviceError.message : null;
  const errorDialogOpen = Boolean(serviceError) && dismissedErrorKey !== errorKey;
  const hasOpenModal =
    guideOpen || settingsOpen || errorDialogOpen || Boolean(pendingDiffSub);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (hasOpenModal || event.isComposing || event.defaultPrevented) return;
      const matchesModifier = IS_MAC
        ? event.metaKey && !event.ctrlKey
        : event.ctrlKey && !event.metaKey;
      if (
        matchesModifier &&
        !event.altKey &&
        !event.shiftKey &&
        event.key.toLowerCase() === 'b'
      ) {
        event.preventDefault();
        setSidebarState(!sidebarCollapsed);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [hasOpenModal, setSidebarState, sidebarCollapsed]);

  const onDividerPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    draggingRef.current = true;
    event.currentTarget.setPointerCapture(event.pointerId);
  };
  const onDividerPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!draggingRef.current || !mainRef.current) return;
    const rect = mainRef.current.getBoundingClientRect();
    const percent = ((rect.bottom - event.clientY) / rect.height) * 100;
    setLogPercent(Math.min(72, Math.max(18, percent)));
  };
  const onDividerPointerUp = (event: React.PointerEvent<HTMLDivElement>) => {
    draggingRef.current = false;
    event.currentTarget.releasePointerCapture(event.pointerId);
  };

  if (!snapshot || !config) {
    return (
      <TooltipProvider delayDuration={200}>
        <div
          data-tauri-drag-region
          className="flex h-full items-center justify-center p-6"
        >
          <div className="flex max-w-sm flex-col items-center text-center">
            <Loader2 className="h-5 w-5 animate-spin text-muted-foreground" />
            <h1 className="mt-4 text-xl font-semibold">
              {connection.connected ? '正在加载' : '正在连接核心服务'}
            </h1>
            <p className="selectable mt-1.5 break-words text-sm text-muted-foreground">
              {connection.message ?? '通常只需要几秒'}
            </p>
            <Button variant="outline" className="mt-4" onClick={() => void refreshAll()}>
              重试
            </Button>
          </div>
        </div>
      </TooltipProvider>
    );
  }

  const canInstallService = Boolean(systemService?.canInstall && !systemService.installed);
  const coreOutdated = Boolean(
    connection.connected &&
      systemService &&
      (snapshot.coreVersion !== systemService.appVersion ||
        snapshot.ipcVersion !== systemService.ipcVersion),
  );
  const serviceOutdated = coreOutdated && Boolean(systemService?.installed);
  // Another program on the port would stop the service just the same.
  const installSolvesError = canInstallService && (serviceError?.conflicts ?? []).length === 0;

  const running = connection.connected && snapshot.service.state === 'running';
  const selectedActive = Boolean(
    selectedGroup?.enabled &&
      (selectedGroup.kind === 'environment'
        ? config.activeEnvGroup === selectedGroup.id
        : config.activeGeneralGroups.includes(selectedGroup.id)),
  );
  // Phones have no way to enter a DNS port. / 手机无法填写 DNS 端口。
  const phoneReady = config.dnsPort === 53;
  const testHost = snapshot.selectedLanIp ?? '127.0.0.1';
  const testPort = config.dnsPort === 53 ? '' : ` -p ${config.dnsPort}`;
  const testCommand = `dig @${testHost}${testPort} example.com`;
  const editorErrors = selectedDiagnostics?.errors.length ?? 0;
  const editorConflicts = selectedDiagnostics?.conflicts.length ?? 0;
  const editorExceptions = selectedDiagnostics?.exceptions.length ?? 0;
  const currentPort = config.dnsPort;
  const suggestedPort = currentPort === 15353 ? 15354 : 15353;

  return (
    <TooltipProvider delayDuration={200}>
      <div className="flex h-full bg-background text-foreground">
        <Sidebar
          config={config}
          diagnostics={snapshot.diagnostics}
          selectedGroupId={selectedSubscription ? null : selectedGroupId}
          selectedSubscriptionId={selectedSubscriptionId}
          selectedTeamEnvId={selectedTeamEnv?.id ?? null}
          teamEnvironments={teamEnvironments}
          collapsed={sidebarCollapsed}
          onCollapse={() => setSidebarState(true)}
          collapseButtonRef={collapseButtonRef}
          toggleShortcutLabel={SIDEBAR_SHORTCUT_LABEL}
          onSelectGroup={handleSelectGroup}
          onSelectSubscription={handleSelectSubscription}
          onSelectTeamEnvironment={handleSelectTeamEnvironment}
          onManageSubscriptions={handleManageSubscriptions}
          onUpdateConfig={handleUiConfig}
          header={
            <ServiceCard
              snapshot={snapshot}
              connection={connection}
              busy={busy}
              onStart={() => void handleStartService()}
              onStop={() => void handleStopService()}
              onUpdateConfig={handleUiConfig}
              onToast={showToast}
            />
          }
          footer={
            <>
              <Button
                variant="ghost"
                className="flex-1 justify-start px-2.5"
                onClick={() => {
                  setSettingsTab('basic');
                  setSettingsOpen(true);
                }}
              >
                <Settings className="h-3.5 w-3.5" />
                设置
              </Button>
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    variant="ghost"
                    size="icon"
                    aria-label={theme === 'dark' ? '切换到浅色' : '切换到深色'}
                    onClick={() => setTheme((value) => (value === 'dark' ? 'light' : 'dark'))}
                  >
                    {theme === 'dark' ? (
                      <Sun className="h-3.5 w-3.5" />
                    ) : (
                      <Moon className="h-3.5 w-3.5" />
                    )}
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{theme === 'dark' ? '切换到浅色' : '切换到深色'}</TooltipContent>
              </Tooltip>
            </>
          }
        />

        <main ref={mainRef} className="flex min-h-0 min-w-0 flex-1 flex-col">
          <TopBar
            snapshot={snapshot}
            sidebarCollapsed={sidebarCollapsed}
            onExpandSidebar={() => setSidebarState(false)}
            expandButtonRef={expandButtonRef}
            toggleShortcutLabel={SIDEBAR_SHORTCUT_LABEL}
            onOpenGuide={() => setGuideOpen(true)}
            onUpdateConfig={handleUiConfig}
            onImportSystemHosts={() => void handleImportSystemHosts()}
            onImportSwitchHostsFile={(file) => void handleImportSwitchHostsFile(file)}
            onExportSwitchHosts={handleExportSwitchHosts}
            onExportClipboard={() => void handleExportClipboard()}
            onExportTeamDocument={handleExportTeamDocument}
          >
            {selectedSubscription ? (
              <>
                <h1
                  data-tauri-drag-region
                  className="truncate text-[14px] font-semibold leading-5 tracking-[-0.01em]"
                >
                  {selectedTeamEnv?.name ?? selectedSubscription.name}
                </h1>
                <Badge variant="secondary">只读</Badge>
                {selectedTeamEnv && config.activeEnvGroup !== selectedTeamEnv.id ? (
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() =>
                      handleUiConfig((cfg) => ({ ...cfg, activeEnvGroup: selectedTeamEnv.id }))
                    }
                  >
                    切换到此环境
                  </Button>
                ) : null}
                {selectedSubscription.pendingDiff ? (
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => setDismissedDiffKey(null)}
                  >
                    查看待确认的变更
                  </Button>
                ) : null}
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => void handleFetchSubscription(selectedSubscription.id)}
                >
                  <RefreshCw className="h-3 w-3" />
                  立即更新
                </Button>
                <span className="truncate text-xs text-muted-foreground">
                  {selectedSubscription.lastSuccessMs
                    ? `${formatTime(selectedSubscription.lastSuccessMs).slice(0, 8)} 更新`
                    : '尚未更新'}
                </span>
              </>
            ) : selectedGroup ? (
              <>
                <h1
                  data-tauri-drag-region
                  className="truncate text-[14px] font-semibold leading-5 tracking-[-0.01em]"
                >
                  {selectedGroup.name}
                </h1>
                {selectedActive ? null : (
                  <Button size="sm" variant="outline" onClick={handleActivateSelected}>
                    {selectedGroup.kind === 'environment' ? '切换到此环境' : '启用'}
                  </Button>
                )}
                <span
                  role="status"
                  className={cn(
                    'shrink-0 text-xs text-muted-foreground',
                    saveFailed && !saving && 'text-destructive',
                  )}
                >
                  {saving
                    ? '正在保存…'
                    : saveFailed
                      ? '保存失败，将自动重试'
                      : selectedActive
                        ? '正在使用，已保存'
                        : '已保存'}
                </span>
              </>
            ) : null}
            {editorErrors > 0 ? (
              <Badge variant="destructive">{editorErrors} 行有误</Badge>
            ) : null}
            {editorConflicts > 0 ? (
              <Badge variant="warning">{editorConflicts} 条被覆盖</Badge>
            ) : null}
            {editorExceptions > 0 ? (
              <Badge variant="warning">{editorExceptions} 条有例外</Badge>
            ) : null}
          </TopBar>

          {coreOutdated ? (
            <Notice
              tone="warning"
              action={
                serviceOutdated ? (
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={serviceBusy}
                    onClick={handleInstallService}
                  >
                    更新服务
                  </Button>
                ) : undefined
              }
            >
              {serviceOutdated
                ? '系统服务与当前应用版本不一致，部分功能可能不可用'
                : '核心程序与当前应用版本不一致，请退出 HostDNS 后重新打开'}
            </Notice>
          ) : null}
          {!connection.connected ? (
            <Notice tone={serviceBusy ? 'warning' : 'destructive'}>
              {connection.message ?? '与核心服务的连接已断开，正在自动重连…'}
            </Notice>
          ) : null}
          {snapshot.globalTakeoverActive ? (
            <Notice
              tone="warning"
              action={
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => void handleDisableGlobalTakeover()}
                >
                  恢复原 DNS
                </Button>
              }
            >
              本机的全部域名解析正在经过 HostDNS
            </Notice>
          ) : null}
          {snapshot.dnsRecoveryNotice ? (
            <Notice
              tone="warning"
              action={
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => void handleAcknowledgeRecovery()}
                >
                  知道了
                </Button>
              }
            >
              {snapshot.dnsRecoveryNotice}
            </Notice>
          ) : null}
          {serviceError ? (
            <Notice
              tone="destructive"
              action={
                <>
                  {installSolvesError ? (
                    <Button size="sm" disabled={serviceBusy} onClick={handleInstallService}>
                      安装系统服务
                    </Button>
                  ) : null}
                  <Button size="sm" variant="outline" onClick={() => void handleStartService()}>
                    重试
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => updateConfig((cfg) => ({ ...cfg, dnsPort: suggestedPort }), 0)}
                  >
                    改用端口 {suggestedPort}
                  </Button>
                </>
              }
            >
              {serviceError.message}
            </Notice>
          ) : null}

          <section aria-label="规则" className="relative min-h-0 flex-1">
            {selectedSubscription ? (
              <RuleEditor
                groupId={`sub:${selectedSubscription.id}`}
                content={selectedSubscription.content}
                diagnostics={selectedDiagnostics}
                onChange={() => {}}
                readOnly
                revealLine={
                  selectedTeamEnv
                    ? environmentLine(selectedSubscription.content, selectedTeamEnv.name)
                    : undefined
                }
              />
            ) : selectedGroup ? (
              <>
                <RuleEditor
                  groupId={selectedGroup.id}
                  content={selectedGroup.content}
                  diagnostics={selectedDiagnostics}
                  onChange={handleEditorChange}
                />
                {selectedGroup.content === '' ? (
                  <EditorEmptyHint
                    onInsert={(rule) => handleEditorChange(`${rule}\n`)}
                    onImport={() => void handleImportSystemHosts()}
                  />
                ) : null}
              </>
            ) : (
              <div className="flex h-full flex-col items-center justify-center px-6 text-center">
                <p className="text-xl font-semibold">创建一个环境，开始管理域名解析</p>
                <p className="mt-1.5 max-w-sm text-sm text-muted-foreground">
                  每个环境是一组 hosts 规则。切换环境后，电脑和已连接的手机会一起生效。
                </p>
                <Button
                  variant="outline"
                  className="mt-4"
                  onClick={() => void handleImportSystemHosts()}
                >
                  从系统 hosts 文件导入
                </Button>
              </div>
            )}
          </section>

          <Separator
            decorative={false}
            aria-label="调整日志高度"
            aria-valuenow={Math.round(logPercent)}
            aria-valuemin={18}
            aria-valuemax={72}
            tabIndex={0}
            onPointerDown={onDividerPointerDown}
            onPointerMove={onDividerPointerMove}
            onPointerUp={onDividerPointerUp}
            onKeyDown={(event) => {
              const step = event.key === 'ArrowUp' ? 4 : event.key === 'ArrowDown' ? -4 : 0;
              if (step === 0) return;
              event.preventDefault();
              setLogPercent((value) => Math.min(72, Math.max(18, value + step)));
            }}
            className="relative z-10 cursor-row-resize outline-none transition-colors before:absolute before:inset-x-0 before:-inset-y-1 before:content-[''] hover:bg-brand focus-visible:bg-brand active:bg-brand"
          />

          <div style={{ height: `${logPercent}%` }} className="min-h-[150px] shrink-0">
            <LogPanel
              logs={logs}
              droppedLogs={snapshot.droppedLogs}
              onClear={() => void handleClearLogs()}
              emptyState={
                running ? (
                  <>
                    <p className="text-lg font-semibold">等待第一条查询</p>
                    <p className="mt-1 max-w-md text-balance text-xs text-muted-foreground">
                      {phoneReady
                        ? '连接手机后打开任意网页，或在终端运行下面的命令，解析记录会实时出现。'
                        : `在终端运行下面的命令试一试。当前使用 ${config.dnsPort} 端口，${canInstallService ? '安装系统服务后手机才能连接' : '手机需要 53 端口才能连接'}。`}
                    </p>
                    <div className="mt-3 flex items-center gap-2">
                      <Button
                        size="sm"
                        variant="secondary"
                        aria-label={`复制命令 ${testCommand}`}
                        onClick={() => void handleCopyTestCommand(testCommand)}
                        className="selectable gap-2 font-mono font-normal"
                      >
                        {testCommand}
                        <Copy className="h-3 w-3 text-muted-foreground" />
                      </Button>
                      {phoneReady ? (
                        <Button size="sm" variant="outline" onClick={() => setGuideOpen(true)}>
                          连接手机
                        </Button>
                      ) : canInstallService ? (
                        <Button
                          size="sm"
                          variant="outline"
                          disabled={serviceBusy}
                          onClick={handleInstallService}
                        >
                          安装系统服务
                        </Button>
                      ) : (
                        <Button
                          size="sm"
                          variant="outline"
                          onClick={() => {
                            setSettingsTab('basic');
                            setSettingsOpen(true);
                          }}
                        >
                          修改端口
                        </Button>
                      )}
                    </div>
                  </>
                ) : (
                  <>
                    <p className="text-lg font-semibold">DNS 服务未运行</p>
                    <p className="mt-1 text-xs text-muted-foreground">
                      启动后，这里会实时显示每一次域名解析
                    </p>
                    <Button
                      size="sm"
                      className="mt-3"
                      disabled={!connection.connected || busy}
                      onClick={() => void handleStartService()}
                    >
                      启动 DNS 服务
                    </Button>
                  </>
                )
              }
            />
          </div>
        </main>

        <GuideModal
          open={guideOpen}
          onOpenChange={setGuideOpen}
          snapshot={snapshot}
          canInstallService={canInstallService && !serviceBusy}
          onInstallService={handleInstallService}
          onOpenAccessSettings={() => {
            setGuideOpen(false);
            setSettingsTab('security');
            setSettingsOpen(true);
          }}
          onToast={showToast}
        />
        <SettingsModal
          open={settingsOpen}
          onOpenChange={setSettingsOpen}
          snapshot={snapshot}
          initialTab={settingsTab}
          systemService={systemService}
          serviceOutdated={serviceOutdated}
          serviceBusy={serviceBusy}
          onInstallService={() => {
            // The form would be stale afterwards. / 完成后表单内容会过期。
            setSettingsOpen(false);
            handleInstallService();
          }}
          onUninstallService={() => {
            setSettingsOpen(false);
            handleUninstallService();
          }}
          onSave={async (next) => {
            const ok = await saveSettings(next);
            if (ok) showToast('设置已保存', 'success');
            return ok;
          }}
          onApplyResolver={handleApplyResolver}
          onRemoveResolver={handleRemoveResolver}
          onFetchSubscription={handleFetchSubscription}
          onEnableGlobalTakeover={handleEnableGlobalTakeover}
          onDisableGlobalTakeover={handleDisableGlobalTakeover}
          onResetSystemDns={handleResetSystemDns}
          onToast={showToast}
        />

        <Dialog
          open={Boolean(pendingDiffSub)}
          onOpenChange={(open) => {
            if (!open && pendingDiffSub) setDismissedDiffKey(pendingDiffSub.key);
          }}
        >
          <DialogContent className="max-w-xl">
            <DialogHeader>
              <DialogTitle>确认「{pendingDiffSub?.sub.name ?? ''}」的变更</DialogTitle>
              <DialogDescription>
                {pendingDiffSub?.diff.firstFetch
                  ? '首次获取这份订阅，确认后规则才会生效。'
                  : '确认前会继续使用上次确认的内容。'}
              </DialogDescription>
            </DialogHeader>
            {pendingDiffSub ? (
              <div className="space-y-2.5 px-6 pb-5">
                <div className="flex items-center gap-3 text-xs">
                  <span className="shrink-0 text-success">
                    新增 {pendingDiffSub.diff.added.length} 行
                  </span>
                  <span className="shrink-0 text-destructive">
                    删除 {pendingDiffSub.diff.removed.length} 行
                  </span>
                  <TruncatedText className="ml-auto font-mono text-muted-foreground">
                    {pendingDiffSub.sub.url}
                  </TruncatedText>
                </div>
                <ScrollArea
                  horizontal
                  className="max-h-[min(20rem,50vh)] rounded-md border border-border"
                  viewportClassName="selectable py-1 font-mono text-xs leading-6"
                >
                  {[
                    ...pendingDiffSub.diff.removed.map((line) => ({ line, added: false })),
                    ...pendingDiffSub.diff.added.map((line) => ({ line, added: true })),
                  ].map(({ line, added }, index) => (
                    <div
                      key={index}
                      className={cn(
                        'flex gap-3 whitespace-pre px-3',
                        added ? 'bg-success/10' : 'bg-destructive/10',
                      )}
                    >
                      <span className={added ? 'text-success' : 'text-destructive'}>
                        {added ? '+' : '-'}
                      </span>
                      {line}
                    </div>
                  ))}
                </ScrollArea>
              </div>
            ) : null}
            <DialogFooter>
              <Button
                variant="outline"
                onClick={() => pendingDiffSub && setDismissedDiffKey(pendingDiffSub.key)}
              >
                稍后处理
              </Button>
              <Button
                onClick={() =>
                  pendingDiffSub &&
                  void handleAcknowledgeSubscriptionDiff(
                    pendingDiffSub.sub.id,
                    pendingDiffSub.diff.fetchedAtMs,
                  )
                }
              >
                确认并生效
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>

        <Dialog
          open={errorDialogOpen}
          onOpenChange={(open) => {
            if (!open && errorKey) setDismissedErrorKey(errorKey);
          }}
        >
          <DialogContent className="max-w-md">
            <DialogHeader>
              <DialogTitle>DNS 服务无法启动</DialogTitle>
              <DialogDescription className="selectable">{serviceError?.message}</DialogDescription>
            </DialogHeader>
            <ScrollArea className="flex-auto" viewportClassName="px-6 pb-5">
              <div className="space-y-3">
                {(serviceError?.conflicts ?? []).map((conflict, index) => (
                  <Card key={index} className="selectable border-transparent bg-muted px-3 py-2.5">
                    <div className="flex items-baseline justify-between gap-3">
                      <span className="truncate font-medium">
                        {conflict.processName ?? '未知程序'}
                      </span>
                      <span className="shrink-0 font-mono text-xs text-muted-foreground">
                        {conflict.protocol} {conflict.port}
                        {conflict.pid ? ` · PID ${conflict.pid}` : ''}
                      </span>
                    </div>
                    <p className="mt-0.5 text-xs text-muted-foreground">{conflict.message}</p>
                  </Card>
                ))}
                <p className="text-sm text-muted-foreground">
                  {installSolvesError
                    ? `安装系统服务后可以使用 53 端口，规则会自动保留。只在这台电脑上使用时，也可以改用端口 ${suggestedPort}。`
                    : `处理后重试；或改用端口 ${suggestedPort}，但手机无法连接非 53 端口。`}
                </p>
              </div>
            </ScrollArea>
            <DialogFooter>
              <Button
                variant="outline"
                onClick={() => errorKey && setDismissedErrorKey(errorKey)}
              >
                关闭
              </Button>
              <Button
                variant="outline"
                onClick={() => {
                  if (errorKey) setDismissedErrorKey(errorKey);
                  void handleStartService();
                }}
              >
                重试
              </Button>
              <Button
                variant={installSolvesError ? 'outline' : 'default'}
                onClick={() => {
                  if (errorKey) setDismissedErrorKey(errorKey);
                  updateConfig((cfg) => ({ ...cfg, dnsPort: suggestedPort }), 0);
                }}
              >
                改用端口 {suggestedPort}
              </Button>
              {installSolvesError ? (
                <Button
                  disabled={serviceBusy}
                  onClick={() => {
                    if (errorKey) setDismissedErrorKey(errorKey);
                    handleInstallService();
                  }}
                >
                  安装系统服务
                </Button>
              ) : null}
            </DialogFooter>
          </DialogContent>
        </Dialog>

        <Toaster theme={theme} />
      </div>
    </TooltipProvider>
  );
}

function Notice({
  tone,
  action,
  children,
}: {
  tone: 'warning' | 'destructive';
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <Alert
      variant={tone}
      className="min-h-10 shrink-0 rounded-none border-b border-border py-1.5 pl-5"
    >
      <TriangleAlert />
      <AlertDescription className="flex">
        {typeof children === 'string' ? <TruncatedText>{children}</TruncatedText> : children}
      </AlertDescription>
      {action ? <div className="flex shrink-0 gap-1.5">{action}</div> : null}
    </Alert>
  );
}
