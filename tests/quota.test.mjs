import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { Window } from "happy-dom";
import { createServer } from "vite";

const window = new Window({ url: "http://localhost" });
let server;
let quota;
let desktop;
let calls;
let trafficUsageHandler;

before(async () => {
  Object.assign(globalThis, {
    window,
    document: window.document,
    localStorage: window.localStorage,
  });
  window.__TAURI_INTERNALS__ = {
    invoke: async (command, args) => {
      calls.push([command, args]);
      if (command === "traffic_usage") {
        return trafficUsageHandler ? trafficUsageHandler(args) : [];
      }
      return null;
    },
  };
  server = await createServer({
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, ws: false, watch: null },
  });
  quota = await server.ssrLoadModule("/src/lib/quota.ts");
  desktop = await server.ssrLoadModule("/src/stores/desktop.ts");
});

after(async () => {
  await server?.close();
  await window.happyDOM.close();
});

const THIRTY_GB = 30_000_000_000n;

test("30 GB plan + 30 GB depleted pack clamps 60.06 GB overspill to 60 GB and scales uplink/downlink consistently", () => {
  const plan = {
    monthlyTrafficBytes: String(THIRTY_GB),
    usedTrafficBytes: "60060000000",
    usage: {
      billedUplinkBytes: "10010000000",
      billedDownlinkBytes: "50050000000",
      billedTotalBytes: "60060000000",
      period: "2026-12",
    },
  };
  const depletedPack = {
    balanceBytes: "0",
    revision: 2,
    hasMore: false,
    entries: [
      {
        operationId: "op-30g",
        kind: "purchase",
        deltaBytes: String(THIRTY_GB),
        remainingBytes: "0",
      },
    ],
  };

  const breakdown = quota.computePlanQuotaBreakdown(plan, {
    trafficPackDebitedBytes: THIRTY_GB,
    trafficAccount: depletedPack,
  });

  assert.equal(breakdown.baseTotalBytes, THIRTY_GB);
  assert.equal(breakdown.baseUsedBytes, THIRTY_GB);
  assert.equal(breakdown.baseRemainingBytes, 0n);
  assert.equal(breakdown.isBaseExhausted, true);
  assert.equal(breakdown.baseUsageFraction, 1);
  assert.equal(breakdown.trafficPackUsedBytes, THIRTY_GB);
  assert.equal(breakdown.displayTotalUsedBytes, 60_000_000_000n);

  const directions = quota.displayDirections(
    breakdown,
    plan.usage.billedUplinkBytes,
    plan.usage.billedDownlinkBytes,
  );
  assert.equal(directions.uplink + directions.downlink, breakdown.displayTotalUsedBytes);
  assert.equal(directions.uplink, 10_000_000_000n);
  assert.equal(directions.downlink, 50_000_000_000n);
});

test("cutoff overspill without traffic packs clamps to base plan quota", () => {
  const plan = {
    monthlyTrafficBytes: String(THIRTY_GB),
    usedTrafficBytes: "30060000000",
    usage: {
      billedUplinkBytes: "60000000",
      billedDownlinkBytes: "30000000000",
      billedTotalBytes: "30060000000",
      period: "2026-12",
    },
  };

  const breakdown = quota.computePlanQuotaBreakdown(plan, {
    trafficPackDebitedBytes: null,
    trafficAccount: null,
  });

  assert.equal(breakdown.baseUsedBytes, THIRTY_GB);
  assert.equal(breakdown.trafficPackUsedBytes, 0n);
  assert.equal(breakdown.displayTotalUsedBytes, THIRTY_GB);

  const directions = quota.displayDirections(
    breakdown,
    plan.usage.billedUplinkBytes,
    plan.usage.billedDownlinkBytes,
  );
  assert.equal(directions.uplink + directions.downlink, THIRTY_GB);
});

test("cross-month rollover does not leak previous month depleted traffic pack into new month", () => {
  const janPlanWithGraceOverspill = {
    monthlyTrafficBytes: String(THIRTY_GB),
    usedTrafficBytes: "30060000000",
    usage: {
      billedUplinkBytes: "60000000",
      billedDownlinkBytes: "30000000000",
      billedTotalBytes: "30060000000",
      period: "2027-01",
    },
  };
  const historicalDepletedPack = {
    balanceBytes: "0",
    revision: 5,
    hasMore: false,
    entries: [
      {
        operationId: "op-dec",
        kind: "purchase",
        deltaBytes: String(THIRTY_GB),
        remainingBytes: "0",
      },
    ],
  };

  // Ledger reports 0 debits for 2027-01 (even though Dec 2026 pack is depleted).
  const janEntries = [
    {
      operationId: "op-dec-usage",
      revision: 4,
      membershipId: "m-1",
      period: "2026-12",
      debitedBytes: String(THIRTY_GB),
      createdAt: "2026-12-20T00:00:00Z",
    },
  ];
  const debits = quota.debitedBytesByMembership(janEntries, { "m-1": "2027-01" });
  const janDebited = quota.currentMonthTrafficPackDebitedBytes(debits, "m-1");
  assert.equal(janDebited, 0n);

  const breakdown = quota.computePlanQuotaBreakdown(janPlanWithGraceOverspill, {
    trafficPackDebitedBytes: janDebited,
    trafficAccount: historicalDepletedPack,
  });
  assert.equal(breakdown.baseUsedBytes, THIRTY_GB);
  assert.equal(breakdown.trafficPackUsedBytes, 0n);
  assert.equal(breakdown.displayTotalUsedBytes, THIRTY_GB);
});

test("multiple plans in the same month aggregate their own traffic pack debits independently", () => {
  const entries = [
    { operationId: "op-1", revision: 12, membershipId: "m-1", period: "2026-12", debitedBytes: "20000000000", createdAt: "2026-12-20T00:00:00Z" },
    { operationId: "op-2", revision: 10, membershipId: "m-1", period: "2026-12", debitedBytes: "10000000000", createdAt: "2026-12-15T00:00:00Z" },
    { operationId: "op-3", revision: 9, membershipId: "m-2", period: "2026-12", debitedBytes: "5000000000", createdAt: "2026-12-10T00:00:00Z" },
    { operationId: "op-4", revision: 5, membershipId: "m-1", period: "2026-11", debitedBytes: "15000000000", createdAt: "2026-11-28T00:00:00Z" },
  ];
  const debits = quota.debitedBytesByMembership(entries, { "m-1": "2026-12", "m-2": "2026-12" });
  assert.equal(debits["m-1"], 30_000_000_000n);
  assert.equal(debits["m-2"], 5_000_000_000n);

  const plan1 = quota.computePlanQuotaBreakdown(
    { monthlyTrafficBytes: String(THIRTY_GB), usedTrafficBytes: "60060000000" },
    { trafficPackDebitedBytes: quota.currentMonthTrafficPackDebitedBytes(debits, "m-1") },
  );
  const plan2 = quota.computePlanQuotaBreakdown(
    { monthlyTrafficBytes: String(THIRTY_GB), usedTrafficBytes: "35020000000" },
    { trafficPackDebitedBytes: quota.currentMonthTrafficPackDebitedBytes(debits, "m-2") },
  );

  assert.equal(plan1.trafficPackUsedBytes, 30_000_000_000n);
  assert.equal(plan1.displayTotalUsedBytes, 60_000_000_000n);
  assert.equal(plan2.trafficPackUsedBytes, 5_000_000_000n);
  assert.equal(plan2.displayTotalUsedBytes, 35_000_000_000n);
});

test("refreshTrafficUsage skips IPC when no plan exceeds monthly quota and degrades to null on 404 or error", async () => {
  calls = [];
  trafficUsageHandler = null;
  const baseAccount = {
    user: { id: "u-1", email: "user@example.com", status: "active" },
    memberships: [
      {
        membershipId: "m-1",
        monthlyTrafficBytes: String(THIRTY_GB),
        usedTrafficBytes: "10000000000",
        usage: { period: "2026-12", billedTotalBytes: "10000000000" },
      },
    ],
  };
  desktop.useAccount.setState({ account: baseAccount, authenticated: true, monthlyTrafficPackDebits: null });
  await desktop.refreshTrafficUsage(baseAccount);
  assert.deepEqual(calls, []);
  assert.deepEqual(desktop.useAccount.getState().monthlyTrafficPackDebits, {});

  // Overage triggers IPC with earliestPeriod; 404 returns null -> degraded state (null).
  const overageAccount = {
    ...baseAccount,
    memberships: [
      {
        membershipId: "m-1",
        monthlyTrafficBytes: String(THIRTY_GB),
        usedTrafficBytes: "35000000000",
        usage: { period: "2026-12", billedTotalBytes: "35000000000" },
      },
      {
        membershipId: "m-2",
        monthlyTrafficBytes: String(THIRTY_GB),
        usedTrafficBytes: "40000000000",
        usage: { period: "2026-11", billedTotalBytes: "40000000000" },
      },
    ],
  };
  desktop.useAccount.setState({ account: overageAccount, authenticated: true });
  trafficUsageHandler = () => null;
  await desktop.refreshTrafficUsage(overageAccount);
  assert.deepEqual(calls, [["traffic_usage", { earliestPeriod: "2026-11" }]]);
  assert.equal(desktop.useAccount.getState().monthlyTrafficPackDebits, null);

  // Network/server error also degrades gracefully to null without throwing.
  trafficUsageHandler = () => {
    throw { kind: "networkError", detail: "offline" };
  };
  await desktop.refreshTrafficUsage(overageAccount);
  assert.equal(desktop.useAccount.getState().monthlyTrafficPackDebits, null);
});
