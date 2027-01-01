import { useEffect, useState } from 'react';
import { ArrowUpRight, ChevronDown, Check, Laptop, RefreshCw, Terminal, Users } from 'lucide-react';
import type { Account, DeviceList } from '../contracts/validators.js';
import { bytes, date, fmt, useCopy } from '../i18n/format';
import { notice } from '../i18n/catalog';
import { displayNode } from '../i18n/displayNode';
import {
  Dialog,
  Empty,
  Modes,
  Page,
  Panel,
  Rates,
  Segment,
  Spinner,
  StatusIcon,
  Toggle,
  Upgrade,
  statusLabel,
  useAction,
} from '../components/common';
import {
  command,
  DEFAULT_PROXY_PORT,
  loadProxies,
  preferences,
  refresh,
  report,
  unbindDevice,
  useAccount,
  useApp,
  useProxies,
} from '../stores/desktop';
import {
  computePlanQuotaBreakdown,
  currentMonthTrafficPackDebitedBytes,
  displayDirections,
  parseBytes,
} from '../lib/quota';

type Plan = Account['memberships'][number];
type BoundDevice = DeviceList['devices'][number];

function isActive(plan: Plan, now: number) {
  const stateOk = plan.serviceState
    ? ['active', 'limited', 'preparing'].includes(plan.serviceState)
    : ['applied', 'partial', 'pending'].includes(plan.status);
  const expiresMs = Date.parse(plan.expiresAt);
  return stateOk && (!Number.isFinite(expiresMs) || expiresMs > now);
}

function isVisibleInPlanList(plan: Plan, now: number) {
  if (['expired', 'cancelled', 'plan-closed', 'user-disabled'].includes(plan.status)) return false;
  if (plan.status === 'quota-exhausted') return Date.parse(plan.expiresAt) > now;
  return isActive(plan, now);
}

function currentPlanName(p: Plan, locale: string) {
  return (locale === 'en' && p.planNameEn) || p.planName;
}

function Hero({ plans }: { plans: Plan[] }) {
  const { t } = useCopy();
  const s = useApp((state) => state.desktop);
  const os = useApp((state) => state.device?.osVersion);
  const groups = useProxies((state) => state.groups);
  const action = useAction();
  const subAction = useAction();
  const copyAction = useAction();
  const [onboarding, setOnboarding] = useState(false);
  const [upgradePrompt, setUpgradePrompt] = useState<'connect' | 'tun' | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(timer);
  }, [copied]);

  const id = plans.find((p) => p.membershipId === s?.activePlanId)?.membershipId ?? plans[0]?.membershipId;
  const selected = groups[0] && (s?.selected[groups[0].name] ?? groups[0].proxies[0]);
  const needsNodeSync = Boolean(id && s?.mode !== 'direct' && !selected);
  const mainBusy = !s || s.busy || action.busy;
  const toggleBusy = mainBusy || subAction.busy;

  function isHelperUpgradeNotice(err: unknown) {
    return (err as { kind?: string } | null)?.kind === 'tunHelperUpgradeRequired';
  }

  async function connect(tun?: boolean) {
    if (!id) return command('connect', { id: null });
    if (needsNodeSync) {
      report({ kind: 'nodesNotSynced' });
      return;
    }
    if (tun === true) await command('helper_install', { install: true });
    if (tun !== undefined) await preferences({ onboarded: true });
    try {
      await command('connect', { id, ...(tun === undefined ? {} : { tun, systemProxy: true }) });
    } catch (err) {
      if (tun === undefined && isHelperUpgradeNotice(err)) {
        setUpgradePrompt('connect');
        return;
      }
      throw err;
    }
  }

  const runMain = (work: () => Promise<unknown>) => {
    void action.run(work);
  };
  const runSub = (work: () => Promise<unknown>) => {
    void subAction.run(work);
  };

  const badgeText = mainBusy
    ? (s?.running ? t.lifecycleStopping : t.lifecycleStarting)
    : (s?.running ? t.overviewOnlineBadge : t.overviewIdleBadge);

  const systemProxyChecked = Boolean(s?.running ? s.systemProxy : s?.preferredSystemProxy);
  const tunChecked = Boolean(s?.running ? s.tun : s?.preferredTun);

  return (
    <Panel className="hero">
      <div className="hero-main">
        <StatusIcon running={s?.running ?? false} />
        <div className="grow">
          <div className="inline">
            <h2>{t[statusLabel(s, false)]}</h2>
            <span className={'badge ' + (s?.running ? 'green' : '')}>{badgeText}</span>
          </div>
          <p>{s?.mode === 'direct' ? t.overviewDirectModeSubtitle : selected ? displayNode(selected) : t.overviewNoNodeSelected}</p>
        </div>
        <button
          className={s?.running ? 'danger' : 'primary'}
          disabled={mainBusy}
          onClick={() => {
            if (!s?.running && needsNodeSync) {
              report({ kind: 'nodesNotSynced' });
              return;
            }
            if (id && !s?.running && !s?.onboarded && !s?.helperInstalled) {
              setOnboarding(true);
              return;
            }
            if (id && !s?.running && s?.preferredTun && s?.helperUpgradeRequired) {
              setUpgradePrompt('connect');
              return;
            }
            runMain(() => (s?.running ? command('disconnect') : connect()));
          }}
        >
          {mainBusy && <Spinner />}
          {s?.running ? t.overviewDisconnect : t.overviewConnect}
        </button>
      </div>
      <div className="hero-row">
        <Modes />
        <Rates />
      </div>
      <div className="hero-row">
        <div className="inline">
          <Toggle
            label={t.overviewSystemProxyLabel}
            checked={systemProxyChecked}
            disabled={toggleBusy}
            change={() => runSub(async () => {
              const enabled = !systemProxyChecked;
              if (enabled && !s?.running && needsNodeSync) {
                report({ kind: 'nodesNotSynced' });
                return;
              }
              await preferences({ systemProxy: enabled });
            })}
          />
          <Toggle
            label={t.overviewTunModeLabel}
            checked={tunChecked}
            disabled={toggleBusy}
            change={() => runSub(async () => {
              const enabled = !tunChecked;
              if (enabled && !s?.running && !id) return connect();
              if (enabled && !s?.running && needsNodeSync) {
                report({ kind: 'nodesNotSynced' });
                return;
              }
              if (enabled && s?.helperUpgradeRequired) {
                setUpgradePrompt('tun');
                return;
              }
              if (enabled && !s?.helperInstalled) await command('helper_install', { install: true });
              try {
                await preferences({ tun: enabled });
              } catch (err) {
                if (enabled && isHelperUpgradeNotice(err)) {
                  setUpgradePrompt('tun');
                  return;
                }
                throw err;
              }
            })}
          />
        </div>
        <button
          className="compact"
          onClick={() => void copyAction.run(async () => {
            const p = s?.port ?? DEFAULT_PROXY_PORT;
            const host = '127.0.0.1:' + p;
            const windows = os?.toLowerCase().includes('windows');
            const text = windows
              ? `$env:HTTP_PROXY="http://${host}"; $env:HTTPS_PROXY="http://${host}"; $env:ALL_PROXY="socks5://${host}"`
              : `export http_proxy=http://${host} https_proxy=http://${host} all_proxy=socks5://${host}`;
            await command('clipboard', { text });
            setCopied(true);
          })}
        >
          {copied ? <Check size={14} /> : <Terminal size={14} />}
          {copied ? t.overviewTerminalProxyCopied : t.overviewTerminalProxyCopy}
        </button>
      </div>
      {onboarding && (
        <Dialog title={t.tunPromptTitle} description={t.tunPromptMessage} close={() => setOnboarding(false)}>
          {([false, true] as const).map((tun) => (
            <button
              key={String(tun)}
              className={tun ? 'primary' : ''}
              onClick={() => {
                setOnboarding(false);
                runMain(() => connect(tun));
              }}
            >
              {tun ? t.tunPromptInstallAndConnect : t.tunPromptUseSystemProxy}
            </button>
          ))}
        </Dialog>
      )}
      {upgradePrompt && (
        <Dialog title={t.tunUpgradeTitle} description={t.tunUpgradeMessage} close={() => setUpgradePrompt(null)}>
          {upgradePrompt === 'connect'
            ? (
                <>
                  <button
                    type="button"
                    onClick={() => {
                      setUpgradePrompt(null);
                      runMain(() => connect(false));
                    }}
                  >
                    {t.tunPromptUseSystemProxy}
                  </button>
                  <button
                    type="button"
                    className="primary"
                    onClick={() => {
                      setUpgradePrompt(null);
                      runMain(() => connect(true));
                    }}
                  >
                    {t.tunUpgradeAndConnect}
                  </button>
                </>
              )
            : (
                <>
                  <button type="button" onClick={() => setUpgradePrompt(null)}>
                    {t.cancel}
                  </button>
                  <button
                    type="button"
                    className="primary"
                    onClick={() => {
                      setUpgradePrompt(null);
                      runSub(async () => {
                        await command('helper_install', { install: true });
                        await preferences({ tun: true });
                      });
                    }}
                  >
                    {t.tunUpgradeAction}
                  </button>
                </>
              )}
        </Dialog>
      )}
    </Panel>
  );
}

function AccountCard({ account, plans }: { account: Account; plans: Plan[] }) {
  const { t } = useCopy();
  const action = useAction();
  const devices = useAccount((s) => s.devices);
  const device = useApp((s) => s.device);
  const visibleMembershipIds = new Set(plans.map((p) => p.membershipId));
  const boundDeviceCount = new Set(
    devices
      .filter((d) => d.membershipId != null && visibleMembershipIds.has(d.membershipId))
      .map((d) => d.hwid)
  ).size;

  const metadata = [
    [t.accountBoundDevices, boundDeviceCount],
    [t.accountThisDevice, device?.deviceName ?? t.notAvailable],
    [t.accountSubscriptionCredential, account.subscription ? t.accountCredentialActive : t.accountCredentialNotIssued],
  ] as const;

  return (
    <Panel>
      <header className="section-head">
        <h2>{t.accountSectionTitle}</h2>
        <button className="compact" disabled={action.busy} onClick={() => void action.run(refresh)}>
          {action.busy ? <Spinner /> : <RefreshCw size={13} />}
          {' '}
          {action.busy ? t.refreshing : t.refresh}
        </button>
      </header>
      <div className="inline">
        <strong>{account.user.email}</strong>
        <span className={'badge ' + (account.user.status === 'active' ? 'green' : '')}>
          {account.user.status === 'active' ? t.accountStatusActive : t.accountDisabledStatus}
        </span>
      </div>
      <p className="mono">
        {t.accountUserIdPrefix}
        {' · '}
        {account.user.id}
      </p>
      <div className="metadata">
        {metadata.map(([k, v]) => (
          <div key={k}>
            <small>{k}</small>
            <strong>{v}</strong>
          </div>
        ))}
      </div>
    </Panel>
  );
}

type ProgressTone = 'accent' | 'warning' | 'danger';

function QuotaProgressBar({
  fraction,
  hasUsage,
  tone,
  label,
}: {
  fraction: number;
  hasUsage: boolean;
  tone: ProgressTone;
  label: string;
}) {
  const pct = hasUsage ? Math.max(0, Math.min(100, fraction * 100)) : 0;
  return (
    <div
      className={`quota-bar ${tone}`}
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(pct)}
    >
      <div
        className={`quota-bar-fill ${tone}${hasUsage ? ' has-usage' : ''}`}
        style={{ width: hasUsage ? `${pct}%` : '0%' }}
      />
    </div>
  );
}

function Devices({ plan }: { plan: Plan }) {
  const { t, locale } = useCopy();
  const [open, setOpen] = useState(false);
  const [target, setTarget] = useState<BoundDevice | null>(null);
  const action = useAction();
  const devices = useAccount((s) => s.devices).filter((d) => d.membershipId === plan.membershipId);
  const count = plan.boundDeviceCount ?? devices.length;

  return (
    <div className="plan-devices">
      <button className="expand" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Users size={14} />
        {plan.deviceLimit
          ? fmt(t.planDevicesLimitFormat, count, plan.deviceLimit)
          : fmt(t.planDevicesUnlimitedFormat, count)}
        <ChevronDown className={open ? 'rotated' : ''} size={14} />
      </button>
      {open && (devices.length === 0
        ? <p>{t.planDevicesEmpty}</p>
        : devices.map((d) => (
            <div className="device-row" key={d.id}>
              <Laptop size={16} />
              <div className="grow">
                <strong>{d.deviceName}</strong>
                {' '}
                {d.isCurrent && <small className="badge green">{t.accountThisDevice}</small>}
                <p>{fmt(t.settingsLastSeenFormat, date(d.lastSeenAt, locale, true))}</p>
              </div>
              {d.isCurrent && (
                <button className="danger compact" disabled={action.busy} onClick={() => setTarget(d)}>
                  {t.unbindDevice}
                </button>
              )}
            </div>
          )))}
      {target?.isCurrent && (
        <Dialog
          title={t.unbindCurrentConfirmTitle}
          description={t.unbindCurrentConfirmMessage}
          close={() => setTarget(null)}
        >
          <button onClick={() => setTarget(null)}>{t.cancel}</button>
          <button
            disabled={action.busy}
            className="danger"
            onClick={() => void action.run(async () => {
              const unbound = await unbindDevice(target.id);
              if (unbound) setTarget(null);
            })}
          >
            {t.unbindDevice}
          </button>
        </Dialog>
      )}
    </div>
  );
}

function PlanCard({
  plan,
  trafficAccount,
  trafficPackDebitedBytes,
  onOpenTrafficPacks,
}: {
  plan: Plan;
  trafficAccount: Account['traffic'] | null | undefined;
  trafficPackDebitedBytes: bigint | null;
  onOpenTrafficPacks: () => void;
}) {
  const { t, locale } = useCopy();
  const activeId = useApp((s) => s.desktop?.activePlanId);
  const action = useAction();
  const [done, setDone] = useState(false);

  useEffect(() => {
    if (!done) return;
    const timer = setTimeout(() => setDone(false), 1800);
    return () => clearTimeout(timer);
  }, [done]);

  const synced = activeId === plan.membershipId;
  const quotaExhausted = plan.status === 'quota-exhausted';
  const quota = computePlanQuotaBreakdown(plan, {
    trafficPackDebitedBytes,
    trafficAccount,
  });
  const hasTrafficPackReserve = parseBytes(trafficAccount?.balanceBytes) > 0n;

  const baseFillTone: ProgressTone = quota
    ? (quotaExhausted || (quota.isBaseExhausted && !hasTrafficPackReserve)
        ? 'danger'
        : (quota.isBaseExhausted || quota.baseUsageFraction > 0.85 ? 'warning' : 'accent'))
    : 'accent';
  const baseExhaustedTone: 'danger' | 'warning' = (quotaExhausted || !hasTrafficPackReserve)
    ? 'danger'
    : 'warning';

  const summary = [
    plan.planType && (plan.planType === 'dedicated' ? t.planTypeDedicated : t.planTypeShared),
    plan.subscriptionType && (plan.subscriptionType === 'subscription' ? t.planSubTypeSubscription : t.planSubTypeOneTime),
    `${t.planStartPrefix} ${date(plan.startsAt, locale)}`,
    `${t.planExpiresPrefix} ${date(plan.expiresAt, locale)}`,
  ].filter(Boolean).join(' · ');

  return (
    <article className="plan">
      <header className="row">
        <div className="inline wrap">
          <strong>{currentPlanName(plan, locale)}</strong>
          <span className={quotaExhausted ? 'badge danger' : 'badge green'}>
            {quotaExhausted ? t.planStateQuotaExhausted : t.planStateActive}
          </span>
          {synced && <span className="badge">{t.planSyncedBadge}</span>}
        </div>
        {quotaExhausted
          ? (
              <button
                disabled={action.busy}
                className="primary compact"
                onClick={() => void action.run(() => command('portal', { pricing: true }))}
              >
                <ArrowUpRight size={13} />
                {t.trafficPackBuyAction}
              </button>
            )
          : (
              <button
                disabled={action.busy}
                className="compact"
                onClick={() => void action.run(async () => {
                  await command('sync_plan', { id: plan.membershipId });
                  await Promise.all([loadProxies(), refresh()]);
                  setDone(true);
                })}
              >
                {action.busy ? <Spinner /> : done ? <Check size={13} /> : <RefreshCw size={13} />}
                {action.busy ? t.planSyncing : done ? t.planSyncDone : synced ? t.planResyncConfig : t.planSyncAndApply}
              </button>
            )}
      </header>
      <p>{summary}</p>
      {quota
        ? (
            <div className="quota-section">
              <div className="row quota-header">
                <span className="quota-title">{t.planBaseTrafficLabel}</span>
                <span className="quota-stats mono">
                  <span className={quota.isBaseExhausted ? `quota-stat-${baseExhaustedTone}` : 'quota-stat-primary'}>
                    {fmt(t.planUsedFormat, bytes(quota.baseUsedBytes, locale), bytes(quota.baseTotalBytes, locale))}
                  </span>
                  <span className="quota-sep" aria-hidden="true">·</span>
                  <span className={quota.isBaseExhausted ? `quota-stat-${baseExhaustedTone}` : 'quota-stat-muted'}>
                    {quota.isBaseExhausted
                      ? t.planQuotaDepletedLabel
                      : fmt(t.planRemainingFormat, bytes(quota.baseRemainingBytes, locale))}
                  </span>
                </span>
              </div>
              <QuotaProgressBar
                fraction={quotaExhausted ? 1 : quota.baseUsageFraction}
                hasUsage={quotaExhausted || quota.baseUsedBytes > 0n}
                tone={baseFillTone}
                label={t.planBaseTrafficLabel}
              />
              <div className="row sub mono quota-footer">
                <span className={`quota-total${locale === 'zh-Hans' ? ' compact-gap' : ''}`}>
                  <span>{fmt(t.planTotalUsedFormat, bytes(quota.displayTotalUsedBytes, locale))}</span>
                  {quota.trafficPackUsedBytes > 0n && (
                    <button
                      type="button"
                      className="quota-breakdown-link"
                      title={t.planTabTrafficPacks}
                      onClick={onOpenTrafficPacks}
                    >
                      {fmt(
                        t.planTotalBreakdownFormat,
                        bytes(quota.baseUsedBytes, locale),
                        bytes(quota.trafficPackUsedBytes, locale)
                      )}
                    </button>
                  )}
                </span>
                {plan.usage && (() => {
                  const directions = displayDirections(
                    quota,
                    plan.usage.billedUplinkBytes,
                    plan.usage.billedDownlinkBytes
                  );
                  return (
                    <span>
                      ↑
                      {' '}
                      {bytes(directions.uplink, locale)}
                      {'\u3000↓ '}
                      {bytes(directions.downlink, locale)}
                    </span>
                  );
                })()}
              </div>
            </div>
          )
        : (
            <div className="row sub mono">
              <span>
                {fmt(
                  t.planUsedFormat,
                  bytes(parseBytes(plan.usedTrafficBytes ?? plan.usage?.billedTotalBytes), locale),
                  t.unlimited
                )}
              </span>
              {plan.usage && (
                <span>
                  ↑
                  {' '}
                  {bytes(plan.usage.billedUplinkBytes, locale)}
                  {'\u3000↓ '}
                  {bytes(plan.usage.billedDownlinkBytes, locale)}
                </span>
              )}
            </div>
          )}
      <Devices plan={plan} />
    </article>
  );
}

function Plans({ account, plans }: { account: Account; plans: Plan[] }) {
  const { t, locale } = useCopy();
  const [tab, setTab] = useState<'plans' | 'packs'>('plans');
  const monthlyTrafficPackDebits = useAccount((s) => s.monthlyTrafficPackDebits);
  const packs = account.traffic?.entries?.filter((p) => p.kind === 'purchase') ?? [];
  const balance = parseBytes(account.traffic?.balanceBytes);

  return (
    <Panel>
      <div className="row">
        <Segment
          value={tab}
          label={t.planSectionTitle}
          items={[
            ['plans', `${t.planTabPlans} (${plans.length})`],
            ['packs', `${t.planTabTrafficPacks} (${packs.length})`],
          ]}
          change={setTab}
        />
        <button className="compact" onClick={() => void command('portal', { pricing: true }).catch(report)}>
          {tab === 'plans' ? t.planBuyAction : t.trafficPackBuyAction}
        </button>
      </div>
      {tab === 'plans'
        ? (
            plans.length
              ? plans.map((plan) => (
                  <PlanCard
                    key={plan.membershipId}
                    plan={plan}
                    trafficAccount={account.traffic}
                    trafficPackDebitedBytes={currentMonthTrafficPackDebitedBytes(
                      monthlyTrafficPackDebits,
                      plan.membershipId
                    )}
                    onOpenTrafficPacks={() => setTab('packs')}
                  />
                ))
              : <Empty title={t.planEmptyTitle} detail={t.planEmptySubtitle} />
          )
        : (
            <>
              <p className="mono">{fmt(t.trafficPackTotalRemainingFormat, bytes(balance, locale))}</p>
              {packs.length
                ? packs.map((p) => {
                    const total = parseBytes(p.deltaBytes);
                    const remaining = parseBytes(p.remainingBytes);
                    const used = total > remaining ? total - remaining : 0n;
                    const isAvailable = remaining > 0n;
                    const usageFraction = total > 0n
                      ? Math.min(1, Math.max(0, Number((1_000_000n * used) / total) / 1_000_000))
                      : 0;
                    const packTone: ProgressTone = !isAvailable
                      ? 'danger'
                      : (usageFraction > 0.85 ? 'warning' : 'accent');
                    return (
                      <article className="plan" key={p.operationId}>
                        <div className="row">
                          <div className="inline">
                            <strong>{fmt(t.trafficPackItemTitleFormat, bytes(total, locale))}</strong>
                            <span className={`badge ${isAvailable ? 'green' : 'danger'}`}>
                              {isAvailable ? t.trafficPackAvailableBadge : t.trafficPackDepletedBadge}
                            </span>
                          </div>
                          <span className={`mono pack-remaining ${isAvailable ? 'available' : 'depleted'}`}>
                            {fmt(t.planRemainingFormat, bytes(remaining, locale))}
                          </span>
                        </div>
                        <p>
                          {t.trafficPackPurchasedPrefix}
                          {' · '}
                          {date(p.createdAt, locale)}
                        </p>
                        <div className="quota-section">
                          <QuotaProgressBar
                            fraction={usageFraction}
                            hasUsage={used > 0n}
                            tone={packTone}
                            label={t.planTabTrafficPacks}
                          />
                          <div className="row sub mono">
                            <span>{fmt(t.planUsedFormat, bytes(used, locale), bytes(total, locale))}</span>
                            <span className={isAvailable ? undefined : 'pack-remaining-depleted'}>
                              {fmt(t.planRemainingFormat, bytes(remaining, locale))}
                            </span>
                          </div>
                        </div>
                      </article>
                    );
                  })
                : <Empty title={t.trafficPackEmptyTitle} detail={t.trafficPackEmptySubtitle} />}
            </>
          )}
    </Panel>
  );
}

export function OverviewView() {
  const { locale, t } = useCopy();
  const account = useAccount((s) => s.account);
  const isLoadingAccount = useAccount((s) => s.isLoadingAccount);
  const accountError = useAccount((s) => s.accountError);
  const retryAction = useAction();

  if (!account) {
    const loading = isLoadingAccount || retryAction.busy || !accountError;
    return (
      <Page title="navOverview">
        <Upgrade />
        <Hero plans={[]} />
        <Panel>
          <div className="row">
            <div className="inline">
              {loading && <Spinner />}
              <span>{loading ? t.loading : notice(locale, accountError)}</span>
            </div>
            {!loading && (
              <button
                type="button"
                className="compact"
                onClick={() => void retryAction.run(refresh)}
              >
                <RefreshCw size={13} />
                {' '}
                {t.refresh}
              </button>
            )}
          </div>
        </Panel>
      </Page>
    );
  }
  const now = Date.now();
  const activePlans = account.memberships.filter((plan) => isActive(plan, now));
  const visiblePlans = account.memberships.filter((plan) => isVisibleInPlanList(plan, now));
  return (
    <Page title="navOverview">
      <Upgrade />
      <Hero plans={activePlans} />
      <AccountCard account={account} plans={visiblePlans} />
      <Plans account={account} plans={visiblePlans} />
    </Page>
  );
}
