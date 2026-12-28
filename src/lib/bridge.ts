import { Channel, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  AppConfig,
  ConnectionInfo,
  CoreEvent,
  LogRecord,
  StateSnapshot,
  SystemServiceInfo,
} from './types';

export interface EventHandlers {
  onEvent: (event: CoreEvent) => void;
}

export interface Bridge {
  getConnection(): Promise<ConnectionInfo>;
  getState(): Promise<StateSnapshot>;
  getLogs(): Promise<LogRecord[]>;
  saveConfig(config: AppConfig): Promise<StateSnapshot>;
  startService(): Promise<StateSnapshot>;
  stopService(): Promise<StateSnapshot>;
  clearLogs(): Promise<void>;
  setLogStream(enabled: boolean): Promise<void>;
  readSystemHosts(): Promise<string>;
  applyResolver(domains: string[]): Promise<StateSnapshot>;
  removeResolver(): Promise<StateSnapshot>;
  fetchSubscription(id: string): Promise<StateSnapshot>;
  acknowledgeSubscriptionDiff(id: string, fetchedAtMs: number): Promise<StateSnapshot>;
  enableGlobalTakeover(): Promise<StateSnapshot>;
  disableGlobalTakeover(): Promise<StateSnapshot>;
  resetSystemDns(): Promise<StateSnapshot>;
  acknowledgeRecovery(): Promise<StateSnapshot>;
  getSystemService(): Promise<SystemServiceInfo>;
  /** Installs the system service, or updates an installed one. */
  installSystemService(): Promise<void>;
  /** Resolves to a notice when something needs the user's attention. */
  uninstallSystemService(): Promise<string | null>;
  subscribeEvents(handlers: EventHandlers): Promise<() => void>;
  onCoreStatus(callback: (info: ConnectionInfo) => void): Promise<() => void>;
  onLogsResumed(callback: () => void): Promise<() => void>;
}

export const isTauriRuntime =
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

function createTauriBridge(): Bridge {
  return {
    getConnection: () => invoke<ConnectionInfo>('get_connection'),
    getState: () => invoke<StateSnapshot>('get_state'),
    getLogs: () => invoke<LogRecord[]>('get_logs'),
    saveConfig: (config) => invoke<StateSnapshot>('save_config', { config }),
    startService: () => invoke<StateSnapshot>('start_service'),
    stopService: () => invoke<StateSnapshot>('stop_service'),
    clearLogs: () => invoke<void>('clear_logs'),
    setLogStream: (enabled) => invoke<void>('set_log_stream', { enabled }),
    readSystemHosts: () => invoke<string>('read_system_hosts'),
    applyResolver: (domains) => invoke<StateSnapshot>('apply_resolver', { domains }),
    removeResolver: () => invoke<StateSnapshot>('remove_resolver'),
    fetchSubscription: (id) => invoke<StateSnapshot>('fetch_subscription', { id }),
    acknowledgeSubscriptionDiff: (id, fetchedAtMs) =>
      invoke<StateSnapshot>('acknowledge_subscription_diff', { id, fetchedAtMs }),
    enableGlobalTakeover: () => invoke<StateSnapshot>('enable_global_takeover'),
    disableGlobalTakeover: () => invoke<StateSnapshot>('disable_global_takeover'),
    resetSystemDns: () => invoke<StateSnapshot>('reset_system_dns'),
    acknowledgeRecovery: () => invoke<StateSnapshot>('acknowledge_recovery'),
    getSystemService: () => invoke<SystemServiceInfo>('get_system_service'),
    installSystemService: () => invoke<void>('install_system_service'),
    uninstallSystemService: () => invoke<string | null>('uninstall_system_service'),
    subscribeEvents: async (handlers) => {
      const channel = new Channel<CoreEvent>();
      channel.onmessage = (event) => handlers.onEvent(event);
      await invoke<void>('subscribe_events', { channel });
      return () => {
        channel.onmessage = () => {};
      };
    },
    onCoreStatus: async (callback) => {
      const unlisten = await listen<ConnectionInfo>('core-status', (event) => {
        callback(event.payload);
      });
      return unlisten;
    },
    onLogsResumed: async (callback) => {
      const unlisten = await listen('logs-resumed', () => callback());
      return unlisten;
    },
  };
}

let bridgePromise: Promise<Bridge> | null = null;

export function getBridge(): Promise<Bridge> {
  if (!bridgePromise) {
    bridgePromise = isTauriRuntime
      ? Promise.resolve(createTauriBridge())
      : import('./mock').then((module) => module.mockBridge);
  }
  return bridgePromise;
}

export const bridge: Bridge = {
  getConnection: async () => (await getBridge()).getConnection(),
  getState: async () => (await getBridge()).getState(),
  getLogs: async () => (await getBridge()).getLogs(),
  saveConfig: async (config) => (await getBridge()).saveConfig(config),
  startService: async () => (await getBridge()).startService(),
  stopService: async () => (await getBridge()).stopService(),
  clearLogs: async () => (await getBridge()).clearLogs(),
  setLogStream: async (enabled) => (await getBridge()).setLogStream(enabled),
  readSystemHosts: async () => (await getBridge()).readSystemHosts(),
  applyResolver: async (domains) => (await getBridge()).applyResolver(domains),
  removeResolver: async () => (await getBridge()).removeResolver(),
  fetchSubscription: async (id) => (await getBridge()).fetchSubscription(id),
  acknowledgeSubscriptionDiff: async (id, fetchedAtMs) =>
    (await getBridge()).acknowledgeSubscriptionDiff(id, fetchedAtMs),
  enableGlobalTakeover: async () => (await getBridge()).enableGlobalTakeover(),
  disableGlobalTakeover: async () => (await getBridge()).disableGlobalTakeover(),
  resetSystemDns: async () => (await getBridge()).resetSystemDns(),
  acknowledgeRecovery: async () => (await getBridge()).acknowledgeRecovery(),
  getSystemService: async () => (await getBridge()).getSystemService(),
  installSystemService: async () => (await getBridge()).installSystemService(),
  uninstallSystemService: async () => (await getBridge()).uninstallSystemService(),
  subscribeEvents: async (handlers) => (await getBridge()).subscribeEvents(handlers),
  onCoreStatus: async (callback) => (await getBridge()).onCoreStatus(callback),
  onLogsResumed: async (callback) => (await getBridge()).onLogsResumed(callback),
};
