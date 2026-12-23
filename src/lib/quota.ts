import type { Account } from '../contracts/validators.js';

export type Plan = Account['memberships'][number];
export type TrafficAccount = NonNullable<Account['traffic']>;

export interface TrafficUsageEntry {
  operationId: string;
  revision: number;
  membershipId: string;
  period: string;
  debitedBytes: string;
  createdAt: string;
}

export interface PlanQuotaBreakdown {
  baseTotalBytes: bigint;
  rawTotalUsedBytes: bigint;
  trafficPackUsedCapBytes: bigint;
  baseUsedBytes: bigint;
  baseRemainingBytes: bigint;
  baseUsageFraction: number;
  isBaseExhausted: boolean;
  trafficPackUsedBytes: bigint;
  displayTotalUsedBytes: bigint;
}

export function parseBytes(value: string | number | bigint | null | undefined): bigint {
  if (typeof value === 'bigint') {
    return value > 0n ? value : 0n;
  }
  if (typeof value === 'number') {
    if (!Number.isFinite(value) || value <= 0) return 0n;
    return BigInt(Math.trunc(value));
  }
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (!/^-?\d+$/.test(trimmed)) return 0n;
    const parsed = BigInt(trimmed);
    return parsed > 0n ? parsed : 0n;
  }
  return 0n;
}

export function utcYearMonth(now: Date = new Date()): string {
  const year = String(now.getUTCFullYear()).padStart(4, '0');
  const month = String(now.getUTCMonth() + 1).padStart(2, '0');
  return `${year}-${month}`;
}

export function overagePeriodsByMembership(
  memberships: ReadonlyArray<Pick<Plan, 'membershipId' | 'monthlyTrafficBytes' | 'usedTrafficBytes' | 'usage'>>,
  now: Date = new Date()
): Record<string, string> {
  const result: Record<string, string> = {};
  let fallbackPeriod: string | null = null;

  for (const plan of memberships) {
    const monthly = parseBytes(plan.monthlyTrafficBytes);
    if (monthly <= 0n) continue;
    const rawUsed = parseBytes(plan.usedTrafficBytes ?? plan.usage?.billedTotalBytes);
    if (rawUsed <= monthly) continue;
    const period = plan.usage?.period && plan.usage.period.length > 0
      ? plan.usage.period
      : (fallbackPeriod ??= utcYearMonth(now));
    result[plan.membershipId] = period;
  }

  return result;
}

export function debitedBytesByMembership(
  entries: ReadonlyArray<Pick<TrafficUsageEntry, 'membershipId' | 'period' | 'debitedBytes'>>,
  periodsByMembership: Record<string, string>
): Record<string, bigint> {
  const totals: Record<string, bigint> = {};
  for (const entry of entries) {
    const expectedPeriod = periodsByMembership[entry.membershipId];
    if (!expectedPeriod || entry.period !== expectedPeriod) continue;
    const debited = parseBytes(entry.debitedBytes);
    totals[entry.membershipId] = (totals[entry.membershipId] ?? 0n) + debited;
  }
  return totals;
}

export function currentMonthTrafficPackDebitedBytes(
  debits: Record<string, bigint> | null,
  membershipId: string
): bigint | null {
  if (debits === null) return null;
  return debits[membershipId] ?? 0n;
}

export function trafficAccountUsedBytes(traffic: TrafficAccount | null | undefined): bigint {
  if (!traffic) return 0n;
  const balance = parseBytes(traffic.balanceBytes);
  let entriesTotal = 0n;
  for (const entry of traffic.entries ?? []) {
    if (entry.kind === 'purchase') {
      entriesTotal += parseBytes(entry.deltaBytes);
    }
  }
  const total = entriesTotal > balance ? entriesTotal : balance;
  return total > balance ? total - balance : 0n;
}

export function computePlanQuotaBreakdown(
  plan: Pick<Plan, 'monthlyTrafficBytes' | 'usedTrafficBytes' | 'usage'>,
  options: {
    trafficPackDebitedBytes?: bigint | null;
    trafficAccount?: TrafficAccount | null;
  } = {}
): PlanQuotaBreakdown | null {
  const baseTotalBytes = parseBytes(plan.monthlyTrafficBytes);
  if (baseTotalBytes <= 0n) return null;

  const rawTotalUsedBytes = parseBytes(plan.usedTrafficBytes ?? plan.usage?.billedTotalBytes);
  const trafficPackUsedCapBytes = options.trafficPackDebitedBytes != null
    ? (options.trafficPackDebitedBytes > 0n ? options.trafficPackDebitedBytes : 0n)
    : trafficAccountUsedBytes(options.trafficAccount);

  const baseUsedBytes = rawTotalUsedBytes < baseTotalBytes ? rawTotalUsedBytes : baseTotalBytes;
  const baseRemainingBytes = baseTotalBytes > baseUsedBytes ? baseTotalBytes - baseUsedBytes : 0n;
  const baseUsageFraction = Math.min(
    1,
    Math.max(0, Number((1_000_000n * baseUsedBytes) / baseTotalBytes) / 1_000_000)
  );
  const isBaseExhausted = baseTotalBytes > 0n && baseUsedBytes >= baseTotalBytes;
  const rawOverage = rawTotalUsedBytes > baseTotalBytes ? rawTotalUsedBytes - baseTotalBytes : 0n;
  const trafficPackUsedBytes = rawOverage < trafficPackUsedCapBytes ? rawOverage : trafficPackUsedCapBytes;
  const displayTotalUsedBytes = baseUsedBytes + trafficPackUsedBytes;

  return {
    baseTotalBytes,
    rawTotalUsedBytes,
    trafficPackUsedCapBytes,
    baseUsedBytes,
    baseRemainingBytes,
    baseUsageFraction,
    isBaseExhausted,
    trafficPackUsedBytes,
    displayTotalUsedBytes,
  };
}

export function displayDirections(
  breakdown: Pick<PlanQuotaBreakdown, 'displayTotalUsedBytes'>,
  rawUplink: string | number | bigint | null | undefined,
  rawDownlink: string | number | bigint | null | undefined
): { uplink: bigint; downlink: bigint } {
  const up = parseBytes(rawUplink);
  const down = parseBytes(rawDownlink);
  const rawSum = up + down;
  const displayTotal = breakdown.displayTotalUsedBytes;

  if (rawSum <= displayTotal || rawSum === 0n) {
    return { uplink: up, downlink: down };
  }

  const ratio = Number(displayTotal) / Number(rawSum);
  const scaledUp = BigInt(Math.round(Number(up) * ratio));
  const cappedUp = scaledUp > displayTotal ? displayTotal : (scaledUp < 0n ? 0n : scaledUp);
  const cappedDown = displayTotal > cappedUp ? displayTotal - cappedUp : 0n;
  return { uplink: cappedUp, downlink: cappedDown };
}
