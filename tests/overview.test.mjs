import assert from "node:assert/strict";
import { after, afterEach, before, test } from "node:test";
import { Window } from "happy-dom";
import { act, createElement } from "react";
import { createServer } from "vite";

const window = new Window({ url: "http://localhost" });
let server;
let root;
let createRoot;
let OverviewView;
let useAccount;
let useApp;
let useProxies;
let usePreferences;
let catalog;
let notice;
let calls;
let connectError;

before(async () => {
  Object.assign(globalThis, {
    window,
    document: window.document,
    localStorage: window.localStorage,
    IS_REACT_ACT_ENVIRONMENT: true,
  });
  window.__TAURI_INTERNALS__ = {
    invoke: async (command, args) => {
      calls.push([command, args]);
      if (command === "connect" && connectError) throw connectError;
    },
  };
  ({ createRoot } = await import("react-dom/client"));
  server = await createServer({ server: { middlewareMode: true, ws: false, watch: null } });
  ({ OverviewView } = await server.ssrLoadModule("/src/views/OverviewView.tsx"));
  ({ useAccount, useApp, useProxies } = await server.ssrLoadModule("/src/stores/desktop.ts"));
  ({ usePreferences } = await server.ssrLoadModule("/src/stores/preferences.ts"));
  ({ catalog, notice } = await server.ssrLoadModule("/src/i18n/catalog.ts"));
});

afterEach(async () => {
  await act(async () => root?.unmount());
});

after(async () => {
  await server?.close();
  await window.happyDOM.close();
});

function plan(membershipId, fields = {}) {
  return {
    membershipId,
    planName: membershipId,
    startsAt: "2025-01-01T00:00:00Z",
    expiresAt: "2099-01-01T00:00:00Z",
    monthlyTrafficBytes: "1000",
    usedTrafficBytes: "750",
    status: "quota-exhausted",
    serviceState: "paused",
    ...fields,
  };
}

const device = (id, membershipId, hwid) => ({ id, membershipId, hwid, deviceName: id });

async function renderOverview(
  memberships,
  {
    language = "en",
    devices = [],
    activePlanId = null,
    groups = [],
    account = undefined,
    accountError = null,
    isLoadingAccount = false,
    monthlyTrafficPackDebits = null,
  } = {},
) {
  connectError = undefined;
  calls = [];
  usePreferences.setState({ language });
  useAccount.setState({
    account: account === undefined ? { user: { id: "u-1", email: "user@example.com", status: "active" }, memberships } : account,
    monthlyTrafficPackDebits,
    devices,
    authenticated: true,
    isLoadingAccount,
    accountError,
  });
  useApp.setState({ error: null, desktop: { activePlanId, onboarded: true, debugLog: false, selected: {}, mode: "rule" } });
  useProxies.setState({ proxies: [], groups, pings: {} });
  document.body.innerHTML = "<main></main>";
  root = createRoot(document.querySelector("main"));
  await act(async () => root.render(createElement(OverviewView)));
  return catalog[language];
}

function button(label, scope = document) {
  const match = [...scope.querySelectorAll("button")].find(button => button.textContent === label);
  assert.ok(match, `Expected button "${label}"`);
  return match;
}

for (const [language, serviceState, badge] of [
  ["en", "pausing", "QUOTA EXHAUSTED"],
  ["zh-Hans", "paused", "流量已用尽"],
]) {
  test(`quota-exhausted card remains visible and opens pricing in ${language}`, async () => {
    const t = await renderOverview([plan("Exhausted", { serviceState })], {
      language,
      devices: [
        device("first", "Exhausted", "same-machine"),
        device("duplicate", "Exhausted", "same-machine"),
        device("other", "Exhausted", "second-machine"),
        device("legacy", undefined, "legacy-machine"),
        device("hidden", "Other plan", "hidden-machine"),
      ],
    });
    button(`${t.planTabPlans} (1)`);
    button(`${t.planTabTrafficPacks} (0)`);
    const count = [...document.querySelectorAll(".metadata small")].find(label => label.textContent === t.accountBoundDevices);
    assert.equal(count?.nextElementSibling.textContent, "2");
    assert.equal(document.querySelector(".empty"), null);
    const card = document.querySelector("article.plan");
    assert.equal(card.querySelector(".badge.danger").textContent, badge);
    const progress = card.querySelector(".quota-bar.danger");
    assert.ok(progress, "Expected danger progress bar");
    assert.equal(progress.getAttribute("aria-valuenow"), "100");
    assert.equal(card.querySelector("header button").textContent, t.trafficPackBuyAction);

    await act(async () => button(t.trafficPackBuyAction, card).click());
    assert.deepEqual(calls, [["portal", { pricing: true }]]);

    connectError = { kind: "planQuotaExhausted", planName: "Exhausted" };
    await act(async () => button(t.overviewConnect).click());
    assert.deepEqual(calls.at(-1), ["connect", { id: null }]);
    assert.equal(useApp.getState().error, connectError);
    assert.match(notice(language, connectError), /Exhausted/);

    await act(async () => button(t.overviewTunModeLabel).click());
    assert.deepEqual(calls, [
      ["portal", { pricing: true }],
      ["connect", { id: null }],
      ["connect", { id: null }],
    ]);
    assert.match(notice(language, { ...connectError, kind: "autoDisconnectedQuotaExhausted" }), /Exhausted/);
  });
}

test("legacy exhausted memberships remain visible without becoming connection targets", async () => {
  const t = await renderOverview([
    plan("Exhausted", { serviceState: undefined }),
    plan("Connectable", { status: "applied", serviceState: "active" }),
  ], {
    activePlanId: "Exhausted",
    groups: [{ name: "Proxy", type: "select", proxies: ["HK-01"] }],
  });
  button(`${t.planTabPlans} (2)`);
  const cards = [...document.querySelectorAll("article.plan")];
  assert.equal(cards.length, 2);
  assert.equal(cards[1].querySelector("header button").textContent, t.planSyncAndApply);
  await act(async () => button(t.overviewConnect).click());
  assert.deepEqual(calls, [["connect", { id: "Connectable" }]]);
});

test("connect prompts user to sync nodes when active plan has no synced nodes", async () => {
  const t = await renderOverview([
    plan("Connectable", { status: "applied", serviceState: "active" }),
  ], { language: "zh-Hans", activePlanId: null, groups: [] });
  await act(async () => button(t.overviewConnect).click());
  assert.deepEqual(calls, []);
  assert.deepEqual(useApp.getState().error, { kind: "nodesNotSynced" });
  assert.match(notice("zh-Hans", useApp.getState().error), /同步并应用/);
});

test("overview shows retry action instead of spinning forever when initial account fetch fails", async () => {
  const t = await renderOverview([], {
    language: "zh-Hans",
    account: null,
    accountError: { kind: "networkError", detail: "" },
    isLoadingAccount: false,
  });
  const retryBtn = [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === t.refresh);
  assert.ok(retryBtn, "Expected retry refresh button when account load failed");
});

test("expired and terminal memberships stay hidden", async () => {
  const t = await renderOverview([
    plan("Past quota exhaustion", { expiresAt: "2025-01-02T00:00:00Z" }),
    plan("Expired", { status: "expired", serviceState: "expired" }),
    plan("Cancelled", { status: "cancelled", serviceState: "cancelled" }),
    plan("Closed", { status: "plan-closed" }),
    plan("Disabled", { status: "user-disabled" }),
  ]);
  button(`${t.planTabPlans} (0)`);
  assert.equal(document.querySelector("article.plan"), null);
  assert.equal(document.querySelector(".empty strong").textContent, t.planEmptyTitle);
});

test("plan card shows base quota bar, clickable traffic pack breakdown, zero-usage width 0, and warning when pack has balance", async () => {
  const thirtyGB = "30000000000";
  const account = {
    user: { id: "u-1", email: "user@example.com", status: "active" },
    memberships: [
      plan("m-pack", {
        planName: "Free Plan",
        status: "applied",
        serviceState: "active",
        monthlyTrafficBytes: thirtyGB,
        usedTrafficBytes: "40000000000",
        usage: {
          rawUplinkBytes: "10000000000",
          rawDownlinkBytes: "30000000000",
          rawTotalBytes: "40000000000",
          billedUplinkBytes: "10000000000",
          billedDownlinkBytes: "30000000000",
          billedTotalBytes: "40000000000",
          collectedAt: "2026-12-20T00:00:00Z",
          complete: true,
          stale: false,
          period: "2026-12",
        },
      }),
      plan("m-zero", {
        planName: "Fresh Plan",
        status: "applied",
        serviceState: "active",
        monthlyTrafficBytes: thirtyGB,
        usedTrafficBytes: "0",
      }),
    ],
    traffic: {
      balanceBytes: "20000000000",
      revision: 3,
      hasMore: false,
      entries: [
        {
          operationId: "op-pack-1",
          userId: "u-1",
          revision: 1,
          kind: "purchase",
          deltaBytes: thirtyGB,
          balanceAfterBytes: thirtyGB,
          orderId: null,
          membershipId: null,
          period: null,
          settledOverflowBytes: null,
          waivedBytes: "0",
          createdAt: "2026-12-01T00:00:00Z",
          remainingBytes: "20000000000",
        },
        {
          operationId: "op-pack-depleted",
          userId: "u-1",
          revision: 2,
          kind: "purchase",
          deltaBytes: thirtyGB,
          balanceAfterBytes: thirtyGB,
          orderId: null,
          membershipId: null,
          period: null,
          settledOverflowBytes: null,
          waivedBytes: "0",
          createdAt: "2026-11-01T00:00:00Z",
          remainingBytes: "0",
        },
      ],
    },
  };

  const t = await renderOverview(account.memberships, {
    language: "zh-Hans",
    account,
    monthlyTrafficPackDebits: { "m-pack": 10_000_000_000n },
  });

  const cards = [...document.querySelectorAll("article.plan")];
  assert.equal(cards.length, 2);

  // Base full + remaining traffic pack reserve => warning bar (amber), not danger.
  assert.ok(cards[0].querySelector(".quota-bar.warning"));
  assert.equal(cards[0].querySelector(".quota-bar.danger"), null);
  assert.equal(cards[0].querySelector(".quota-title").textContent, t.planBaseTrafficLabel);
  assert.match(cards[0].querySelector(".quota-stats").textContent, /30.*30.*已用尽/);

  // Breakdown link is visible and clicking switches to Traffic Packs tab.
  const breakdownBtn = cards[0].querySelector(".quota-breakdown-link");
  assert.ok(breakdownBtn, "Expected clickable breakdown button");
  assert.match(breakdownBtn.textContent, /套餐.*30.*流量包.*10/);

  // Zero-usage card renders fill width 0% without has-usage class.
  const zeroFill = cards[1].querySelector(".quota-bar-fill");
  assert.equal(zeroFill.style.width, "0%");
  assert.equal(zeroFill.classList.contains("has-usage"), false);
  assert.equal(cards[1].querySelector(".quota-breakdown-link"), null);

  // Clicking breakdown opens Traffic Packs tab with unified danger styling for depleted pack.
  await act(async () => breakdownBtn.click());
  const packCards = [...document.querySelectorAll("article.plan")];
  assert.equal(packCards.length, 2);
  const depletedCard = packCards[1];
  assert.ok(depletedCard.querySelector(".badge.danger"), "Depleted pack badge must use danger");
  assert.equal(depletedCard.querySelector(".badge.danger").textContent, t.trafficPackDepletedBadge);
  assert.ok(depletedCard.querySelector(".quota-bar.danger"), "Depleted pack progress bar must use danger");
  assert.ok(depletedCard.querySelector(".pack-remaining.depleted"), "Depleted pack header remaining text must use danger");
  assert.ok(depletedCard.querySelector(".pack-remaining-depleted"), "Depleted pack footer remaining text must use danger");
});

test("connect prompts one-click network service upgrade dialog when helper is outdated", async () => {
  const t = await renderOverview([
    plan("Connectable", { status: "applied", serviceState: "active" }),
  ], {
    language: "zh-Hans",
    activePlanId: "Connectable",
    groups: [{ name: "Proxy", type: "select", proxies: ["HK-01"] }],
  });

  connectError = { kind: "tunHelperUpgradeRequired" };
  await act(async () => button(t.overviewConnect).click());

  const dialog = document.querySelector("dialog");
  assert.ok(dialog, "Expected upgrade dialog when connect reports tunHelperUpgradeRequired");
  assert.match(dialog.textContent, new RegExp(t.tunUpgradeTitle));
  assert.equal(useApp.getState().error, null, "Upgrade dialog should not also emit an error banner");

  connectError = undefined;
  await act(async () => button(t.tunUpgradeAndConnect, dialog).click());
  assert.deepEqual(calls.slice(-3), [
    ["helper_install", { install: true }],
    ["set_preferences", { changes: { onboarded: true } }],
    ["connect", { id: "Connectable", tun: true, systemProxy: true }],
  ]);
});
