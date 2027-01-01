import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { create } from 'zustand';
import {
  clientAccountSummarySchema,
  clientDeviceListSchema,
  type Account,
  type DeviceList,
} from '../contracts/validators.js';
import type { AppNotice } from '../i18n/catalog';
import {
  debitedBytesByMembership,
  overagePeriodsByMembership,
  type TrafficUsageEntry,
} from '../lib/quota';

export const DEFAULT_PROXY_PORT = 7890;

export type Mode = 'rule' | 'global' | 'direct';

export interface DesktopState {
  recoveredProxy?: boolean;
  running: boolean;
  busy: boolean;
  systemProxy: boolean;
  tun: boolean;
  preferredSystemProxy: boolean;
  preferredTun: boolean;
  mode: Mode;
  port: number;
  allowLan: boolean;
  logLevel: string;
  helperInstalled: boolean;
  helperUpgradeRequired?: boolean;
  activePlanId: string | null;
  favorites: Array<{ group: string; node: string }>;
  autoUpdates: boolean;
  selected: Record<string, string>;
  onboarded: boolean;
  debugLog?: boolean;
  activePlanName?: string | null;
}

export interface Device {
  deviceName: string;
  hwid: string;
  arch: string;
  osVersion: string;
  appVersion: string;
}

export interface ProxyNode {
  name: string;
  type: string;
  server: string;
  port: number;
}

export interface ProxyGroup {
  name: string;
  type: string;
  proxies: string[];
  now?: string | undefined;
}

export interface ProxyList {
  proxies: ProxyNode[];
  groups: ProxyGroup[];
}

interface ProxySelection {
  planId: string;
  group: string;
  node: string;
  revision: number;
}

interface ProxySnapshot extends ProxyList {
  planId: string | null;
  selectionRevision: number;
}

interface PendingSelection {
  node: string;
  confirmedNow: string | undefined;
}

export interface Traffic {
  up: number;
  down: number;
}

interface TrafficSample extends Traffic {
  at: number;
}

export interface Connection {
  id: string;
  metadata: {
    host?: string;
    destinationIP?: string;
    destinationPort?: string;
    process?: string;
    processPath?: string;
  };
  rule: string;
  chains: string[];
  upload: number;
  download: number;
}

export interface Connections {
  connections: Connection[] | null;
  uploadTotal: number;
  downloadTotal: number;
}

export interface Log {
  id: number;
  at: number;
  type: string;
  payload: string;
}

export type CustomRuleMatchType =
  | 'DOMAIN-SUFFIX'
  | 'DOMAIN'
  | 'DOMAIN-KEYWORD'
  | 'IP-CIDR'
  | 'IP-CIDR6';

export type CustomRuleAction = 'DIRECT' | 'PROXY' | 'REJECT';

export interface CustomRule {
  id: string;
  matchType: CustomRuleMatchType;
  value: string;
  action: CustomRuleAction;
  isEnabled: boolean;
  createdAt: string;
}

export interface UpdateInfo {
  available: boolean;
  version: string | null;
}

export interface UpdateProgress {
  downloaded: number;
  total: number | null;
}

interface AppStoreState {
  desktop: DesktopState | null;
  error: unknown;
  upgrade: boolean;
  device: Device | null;
  banner: number;
  availableUpdate: UpdateInfo | null;
  updateProgress: UpdateProgress | null;
}

interface AccountStoreState {
  account: Account | null;
  monthlyTrafficPackDebits: Record<string, bigint> | null;
  devices: DeviceList['devices'];
  authenticated: boolean;
  isRestoringSession: boolean;
  isLoadingAccount: boolean;
  accountError: unknown;
}

export const useApp = create<AppStoreState>(() => ({
  desktop: null,
  error: null,
  upgrade: false,
  device: null,
  banner: 0,
  availableUpdate: null,
  updateProgress: null,
}));

export const useAccount = create<AccountStoreState>(() => ({
  account: null,
  monthlyTrafficPackDebits: null,
  devices: [],
  authenticated: false,
  isRestoringSession: isTauri(),
  isLoadingAccount: false,
  accountError: null,
}));

export const useProxies = create<ProxyList & { pings: Record<string, number | null | 'pending'> }>(() => ({
  proxies: [],
  groups: [],
  pings: {},
}));

export const useTraffic = create<Traffic & { history: TrafficSample[] }>(() => ({
  up: 0,
  down: 0,
  history: [],
}));

export const useConnections = create<Connections>(() => ({
  connections: [],
  uploadTotal: 0,
  downloadTotal: 0,
}));

export const useLogs = create<{ entries: Log[] }>(() => ({
  entries: [],
}));

export const useRules = create<{ rules: CustomRule[] }>(() => ({
  rules: [],
}));

let logIndex = 0;
let generation = 0;
let refreshSeq = 0;
let deviceSeq = 0;
let trafficUsageSeq = 0;
let refreshInFlight = 0;
let proxySeq = 0;

const pendingSelections = new Map<string, PendingSelection>();
const confirmedSelections = new Map<string, ProxySelection>();
let selectionQueue = Promise.resolve();
let selectionEpoch = 0;

function resetSelections() {
  selectionEpoch++;
  pendingSelections.clear();
  confirmedSelections.clear();
}

export function clearSession() {
  generation++;
  refreshSeq++;
  deviceSeq++;
  trafficUsageSeq++;
  proxySeq++;
  resetSelections();
  useAccount.setState({
    account: null,
    monthlyTrafficPackDebits: null,
    devices: [],
    authenticated: false,
    isRestoringSession: false,
    isLoadingAccount: false,
    accountError: null,
  });
  useProxies.setState({ proxies: [], groups: [], pings: {} });
  useLogs.setState({ entries: [] });
  useConnections.setState({ connections: [], uploadTotal: 0, downloadTotal: 0 });
  useTraffic.setState({ up: 0, down: 0, history: [] });
}

function isDiagEnabled() {
  return useApp.getState().desktop?.debugLog ?? import.meta.env.DEV;
}

function formatDiagArgs(args: unknown[]) {
  return args.map((a) => {
    if (typeof a === 'string') return a;
    if (a instanceof Error) return `${a.name}: ${a.message}`;
    try {
      return JSON.stringify(a);
    } catch {
      return String(a);
    }
  }).join(' ');
}

function forwardDiag(level: 'INFO' | 'WARN' | 'ERROR', scope: string, args: unknown[]) {
  if (!isTauri()) return;
  void invoke('frontend_log', { level, scope, message: formatDiagArgs(args) }).catch(() => {});
}

export function diagInfo(scope: string, ...args: unknown[]) {
  if (isDiagEnabled()) {
    console.info(`[aurelix][${scope}]`, ...args);
    forwardDiag('INFO', scope, args);
  }
}

export function diagWarn(scope: string, ...args: unknown[]) {
  if (isDiagEnabled()) {
    console.warn(`[aurelix][${scope}]`, ...args);
    forwardDiag('WARN', scope, args);
  }
}

export function diagError(scope: string, ...args: unknown[]) {
  if (isDiagEnabled()) {
    console.error(`[aurelix][${scope}]`, ...args);
    forwardDiag('ERROR', scope, args);
  }
}

function isAuthFailure(error: unknown): boolean {
  const kind = (error as AppNotice)?.kind;
  return kind === 'tokenReuseDetected' || kind === 'sessionExpired';
}

export function report(error: unknown) {
  diagError('app', error);
  const kind = (error as AppNotice)?.kind;
  if (isAuthFailure(error)) clearSession();
  if (kind === 'serverError' && (error as AppNotice).statusCode === 426) {
    useApp.setState({ upgrade: true });
  }
  useApp.setState((s) => ({ error, banner: s.banner + 1 }));
}

export async function command<T = void>(name: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(name, args);
  } catch (err) {
    diagError('ipc', name, err);
    throw err;
  }
}

export async function refreshDevices(expectedUserId?: string) {
  const seq = ++deviceSeq;
  const epoch = generation;
  const devices = await command<unknown>('devices');
  if (!clientDeviceListSchema(devices)) {
    diagError('devices', 'clientDeviceListSchema validation failed', clientDeviceListSchema.errors);
    throw { kind: 'serverError', statusCode: 200 };
  }
  if (seq !== deviceSeq || epoch !== generation) return;
  const currentUserId = useAccount.getState().account?.user.id;
  if (!currentUserId || (expectedUserId && currentUserId !== expectedUserId)) return;
  useAccount.setState({ devices: devices.devices });
}

export async function unbindDevice(id: string): Promise<boolean> {
  const device = useAccount.getState().devices.find((d) => d.id === id);
  if (!device?.isCurrent) {
    diagWarn('devices', 'ignoring unbind request for non-current device', id);
    return false;
  }
  await command('unbind_device', { id });
  await refresh();
  return true;
}

export async function refreshTrafficUsage(account: Account) {
  const seq = ++trafficUsageSeq;
  const epoch = generation;
  const expectedUserId = account.user.id;
  const overagePeriods = overagePeriodsByMembership(account.memberships);
  const periods = Object.values(overagePeriods);

  if (periods.length === 0) {
    if (seq === trafficUsageSeq && epoch === generation && useAccount.getState().account?.user.id === expectedUserId) {
      useAccount.setState({ monthlyTrafficPackDebits: {} });
    }
    return;
  }

  const earliestPeriod = periods.reduce((min, p) => (p < min ? p : min));
  try {
    const entries = await command<TrafficUsageEntry[] | null>('traffic_usage', { earliestPeriod });
    if (seq !== trafficUsageSeq || epoch !== generation) return;
    if (useAccount.getState().account?.user.id !== expectedUserId) return;
    if (entries == null) {
      useAccount.setState({ monthlyTrafficPackDebits: null });
      return;
    }
    useAccount.setState({
      monthlyTrafficPackDebits: debitedBytesByMembership(entries, overagePeriods),
    });
  } catch (err) {
    if (isAuthFailure(err)) {
      report(err);
      return;
    }
    diagWarn('traffic', 'failed to fetch traffic usage ledger, falling back to account summary', err);
    if (seq === trafficUsageSeq && epoch === generation && useAccount.getState().account?.user.id === expectedUserId) {
      useAccount.setState({ monthlyTrafficPackDebits: null });
    }
  }
}

export async function refresh() {
  const ix = ++refreshSeq;
  refreshInFlight++;
  useAccount.setState({ isLoadingAccount: true, accountError: null });
  try {
    const account = await command<unknown>('account');
    if (!clientAccountSummarySchema(account)) {
      diagError('account', 'clientAccountSummarySchema validation failed', clientAccountSummarySchema.errors);
      throw { kind: 'serverError', statusCode: 200 };
    }
    if (ix !== refreshSeq) return;
    const prior = useAccount.getState().account;
    if (prior && prior.user.id !== account.user.id) clearSession();
    useAccount.setState({
      account,
      authenticated: true,
      isRestoringSession: false,
      isLoadingAccount: false,
      accountError: null,
    });
    await Promise.all([refreshDevices(account.user.id), refreshTrafficUsage(account)]);
  } catch (err) {
    if (ix === refreshSeq) {
      useAccount.setState((state) => ({
        isLoadingAccount: false,
        accountError: state.account ? null : err,
      }));
    }
    throw err;
  } finally {
    refreshInFlight = Math.max(0, refreshInFlight - 1);
  }
}

export async function loadProxies() {
  const seq = ++proxySeq;
  const list = await command<ProxySnapshot>('proxies');
  if (seq !== proxySeq) return;
  const groups = list.groups.map((group) => {
    const confirmed = confirmedSelections.get(group.name);
    const now = confirmed?.planId === list.planId && confirmed.revision > list.selectionRevision
      ? confirmed.node
      : group.now;
    const pending = pendingSelections.get(group.name);
    if (pending) pending.confirmedNow = now;
    return { ...group, now: pending?.node ?? now };
  });
  useProxies.setState({ proxies: list.proxies, groups });
}

function updateProxyGroup(group: string, now: string | undefined) {
  useProxies.setState((state) => ({
    groups: state.groups.map((current) => (
      current.name === group && current.now !== now
        ? { ...current, now }
        : current
    )),
  }));
}

function applyProxySelection(selection: ProxySelection) {
  const { planId, group, node, revision } = selection;
  const activePlanId = useApp.getState().desktop?.activePlanId;
  if (planId !== activePlanId || revision <= (confirmedSelections.get(group)?.revision ?? 0)) {
    return;
  }
  confirmedSelections.set(group, selection);
  const pending = pendingSelections.get(group);
  if (pending) {
    pending.confirmedNow = node;
  } else {
    updateProxyGroup(group, node);
  }
}

export function selectProxy(group: string, node: string): Promise<void> | undefined {
  const planId = useApp.getState().desktop?.activePlanId;
  const current = useProxies.getState().groups.find((candidate) => candidate.name === group);
  if (!planId || !current || node === (current.now ?? current.proxies[0])) return;
  const prior = pendingSelections.get(group);
  const pending = { node, confirmedNow: prior ? prior.confirmedNow : current.now };
  pendingSelections.set(group, pending);
  updateProxyGroup(group, node);
  const epoch = selectionEpoch;
  const isCurrentPlan = () => selectionEpoch === epoch && useApp.getState().desktop?.activePlanId === planId;
  const task = selectionQueue.then(async () => {
    if (!isCurrentPlan()) return;
    try {
      const result = await command<ProxySelection>('select_proxy', { planId, group, node });
      if (isCurrentPlan()) applyProxySelection(result);
    } catch (error) {
      if (isCurrentPlan() && pendingSelections.get(group) === pending) report(error);
      throw error;
    } finally {
      if (isCurrentPlan() && pendingSelections.get(group) === pending) {
        pendingSelections.delete(group);
        updateProxyGroup(group, pending.confirmedNow);
      }
    }
  });
  selectionQueue = task.catch((error) => diagWarn('proxy-selection', 'selection request failed', error));
  return task;
}

type PreferenceChanges = Partial<
  Pick<
    DesktopState,
    'mode' | 'port' | 'allowLan' | 'logLevel' | 'systemProxy' | 'tun' | 'autoUpdates' | 'onboarded' | 'debugLog'
  >
>;

export async function preferences(changes: PreferenceChanges) {
  await command('set_preferences', { changes });
}

export async function loadRules() {
  const rules = await command<CustomRule[]>('custom_rules');
  useRules.setState({ rules });
  return rules;
}

export async function addCustomRule(
  rawInput: string,
  preferredMatchType: CustomRuleMatchType | null,
  action: CustomRuleAction
): Promise<CustomRule> {
  const rule = await command<CustomRule>('add_custom_rule', {
    rawInput,
    preferredMatchType,
    action,
  });
  await loadRules().catch(() => {});
  return rule;
}

export async function toggleCustomRule(id: string) {
  const rules = await command<CustomRule[]>('toggle_custom_rule', { id });
  useRules.setState({ rules });
}

export async function updateCustomRuleAction(id: string, action: CustomRuleAction) {
  const rules = await command<CustomRule[]>('update_custom_rule_action', { id, action });
  useRules.setState({ rules });
}

export async function deleteCustomRule(id: string) {
  const rules = await command<CustomRule[]>('delete_custom_rule', { id });
  useRules.setState({ rules });
}

export async function clearCustomRules() {
  const rules = await command<CustomRule[]>('clear_custom_rules');
  useRules.setState({ rules });
}

export async function ping(node: string) {
  if (useProxies.getState().pings[node] === 'pending') return;
  const epoch = generation;
  const set = (v: number | null | 'pending') => {
    if (epoch === generation) {
      useProxies.setState((s) => ({ pings: { ...s.pings, [node]: v } }));
    }
  };
  set('pending');
  try {
    const ms = await command<number>('probe', { node });
    set(Number.isFinite(ms) && ms >= 0 ? ms : null);
  } catch (err) {
    diagWarn('probe', node, err);
    set(null);
  }
}

export function startDesktopListeners() {
  let closed = false;
  const cleanups: UnlistenFn[] = [];

  function register<T>(event: string, cb: (payload: T) => void) {
    void listen<T>(event, ({ payload }) => {
      if (!closed) cb(payload);
    }).then((stop) => {
      if (closed) {
        stop();
      } else {
        cleanups.push(stop);
      }
    }).catch(report);
  }

  let stateReceived = false;
  let recovered = false;

  function applyDesktop(desktop: DesktopState) {
    if (desktop.recoveredProxy && !recovered) {
      recovered = true;
      report({ kind: 'recovered' });
    }
    const prior = useApp.getState().desktop;
    if (prior && desktop.activePlanId !== prior.activePlanId) {
      resetSelections();
      proxySeq++;
      useProxies.setState({ groups: [], proxies: [], pings: {} });
    }
    useApp.setState({ desktop });
    if (!desktop.running) {
      useTraffic.setState({ up: 0, down: 0, history: [] });
      useConnections.setState({ connections: [], uploadTotal: 0, downloadTotal: 0 });
    }
    const planOrRunChanged = prior && (desktop.activePlanId !== prior.activePlanId || desktop.running !== prior.running);
    if (planOrRunChanged && useAccount.getState().authenticated) {
      void loadProxies().catch(report);
    }
  }

  register<DesktopState>('state-changed', (s) => {
    stateReceived = true;
    applyDesktop(s);
  });

  register<Traffic>('traffic-tick', ({ up, down }) => {
    const sample = { up, down, at: Date.now() };
    useTraffic.setState((prev) => ({
      up,
      down,
      history: [...prev.history.slice(-59), sample],
    }));
  });

  register<Omit<Log, 'at' | 'id'>>('log-entry', (entry) => {
    useLogs.setState((s) => ({
      entries: [...s.entries.slice(-999), { ...entry, at: Date.now(), id: ++logIndex }],
    }));
  });

  register<unknown>('account-updated', (value) => {
    const current = useAccount.getState();
    if (
      clientAccountSummarySchema(value)
      && current.authenticated
      && (!current.account || value.user.id === current.account.user.id)
    ) {
      useAccount.setState({ account: value, isLoadingAccount: false, accountError: null });
      if (refreshInFlight === 0) {
        void refreshTrafficUsage(value);
        if (!useApp.getState().desktop?.running) {
          void refreshDevices(value.user.id).catch((err) => {
            if (isAuthFailure(err)) {
              report(err);
            } else {
              diagWarn('devices', 'background device refresh failed', err);
            }
          });
        }
      }
    }
  });

  register<unknown>('devices-updated', (value) => {
    if (clientDeviceListSchema(value) && useAccount.getState().authenticated) {
      useAccount.setState({ devices: value.devices });
    }
  });

  register('proxies-updated', () => {
    if (useAccount.getState().authenticated) {
      void loadProxies().catch(report);
    }
  });

  register<ProxySelection>('proxy-selected', applyProxySelection);
  register<CustomRule[]>('rules-updated', (rules) => {
    useRules.setState({ rules });
  });
  register<AppNotice>('notice', report);
  register<AppNotice>('session-ended', report);

  register<UpdateInfo>('update-available', (info) => {
    if (info?.available) {
      useApp.setState({ availableUpdate: info, updateProgress: null });
    }
  });

  register<UpdateProgress>('update-progress', (progress) => {
    useApp.setState({ updateProgress: progress });
  });

  register<AppNotice | null>('deep-link-auth', (err) => {
    if (err) {
      report(err);
    } else {
      void refresh().catch(report);
    }
  });

  void command<Device>('device').then((device) => {
    if (!closed) useApp.setState({ device });
  }).catch(report);

  void command<DesktopState>('desktop_state').then((s) => {
    if (!closed && !stateReceived) applyDesktop(s);
  }).catch(report);

  async function loadInitialAccount() {
    const retryDelaysMs = [0, 2000, 5000, 10000];
    for (let attempt = 0; attempt < retryDelaysMs.length; attempt++) {
      const state = useAccount.getState();
      if (closed || !state.authenticated || state.account) return;
      const delay = retryDelaysMs[attempt];
      if (delay > 0) {
        await new Promise((resolve) => window.setTimeout(resolve, delay));
      }
      const latest = useAccount.getState();
      if (closed || !latest.authenticated || latest.account) return;
      try {
        await refresh();
        return;
      } catch (e) {
        const kind = (e as AppNotice)?.kind;
        if (closed || kind === 'sessionExpired' || kind === 'tokenReuseDetected') return;
        diagWarn('account', `initial account load failed (attempt ${attempt + 1}/${retryDelaysMs.length})`, e);
        if (attempt === retryDelaysMs.length - 1) {
          report(e);
        }
      }
    }
  }

  void command<boolean>('has_session')
    .catch((err) => {
      diagWarn('auth', 'has_session check failed', err);
      return false;
    })
    .then((hasLocal) => {
      if (closed) return;
      if (hasLocal) {
        useAccount.setState({
          authenticated: true,
          isRestoringSession: false,
          isLoadingAccount: true,
          accountError: null,
        });
        void loadInitialAccount();
      } else {
        useAccount.setState({
          authenticated: false,
          isRestoringSession: false,
          isLoadingAccount: false,
          accountError: null,
        });
      }
    });

  const onFocus = () => {
    const state = useAccount.getState();
    if (!closed && state.authenticated && !state.account && !state.isLoadingAccount) {
      void refresh().catch((err) => {
        const kind = (err as AppNotice)?.kind;
        if (!closed && kind !== 'sessionExpired' && kind !== 'tokenReuseDetected') {
          report(err);
        }
      });
    }
  };
  const onError = (e: ErrorEvent) => {
    diagError('window', e.message, e.error);
  };
  const onRejection = (e: PromiseRejectionEvent) => {
    diagError('promise', e.reason);
  };

  window.addEventListener('focus', onFocus);
  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onRejection);
  cleanups.push(() => {
    window.removeEventListener('focus', onFocus);
    window.removeEventListener('error', onError);
    window.removeEventListener('unhandledrejection', onRejection);
  });

  return () => {
    closed = true;
    for (const stop of cleanups) stop();
  };
}
