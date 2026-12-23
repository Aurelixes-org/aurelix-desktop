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
  { language = "en", devices = [], activePlanId = null, groups = [], account = undefined, accountError = null, isLoadingAccount = false } = {},
) {
  connectError = undefined;
  calls = [];
  usePreferences.setState({ language });
  useAccount.setState({
    account: account === undefined ? { user: { status: "active" }, memberships } : account,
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
    const progress = card.querySelector("progress.danger");
    assert.equal(progress.value, progress.max);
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
