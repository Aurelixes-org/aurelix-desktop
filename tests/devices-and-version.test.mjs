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
let SettingsView;
let displayVersion;
let unbindDevice;
let useAccount;
let useApp;
let useProxies;
let usePreferences;
let catalog;
let calls;
let accountResponse;
let devicesResponse;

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
      if (command === "account") return accountResponse;
      if (command === "devices") return devicesResponse;
      if (command === "traffic_usage") return [];
      if (command === "autostart") return false;
      return undefined;
    },
  };
  ({ createRoot } = await import("react-dom/client"));
  server = await createServer({ server: { middlewareMode: true, ws: false, watch: null } });
  ({ OverviewView } = await server.ssrLoadModule("/src/views/OverviewView.tsx"));
  ({ SettingsView } = await server.ssrLoadModule("/src/views/SettingsView.tsx"));
  ({ displayVersion } = await server.ssrLoadModule("/src/i18n/format.ts"));
  ({ unbindDevice, useAccount, useApp, useProxies } = await server.ssrLoadModule("/src/stores/desktop.ts"));
  ({ usePreferences } = await server.ssrLoadModule("/src/stores/preferences.ts"));
  ({ catalog } = await server.ssrLoadModule("/src/i18n/catalog.ts"));
});

afterEach(async () => {
  await act(async () => root?.unmount());
});

after(async () => {
  await server?.close();
  await window.happyDOM.close();
});

const PLAN_ID = "00000000-0000-4000-8000-000000000001";
const CURRENT_DEVICE_ID = "00000000-0000-4000-8000-000000000011";
const OTHER_DEVICE_ID = "00000000-0000-4000-8000-000000000012";

function sampleAccount() {
  return {
    user: {
      id: "0123456789abcdef01234567",
      email: "user@example.com",
      status: "active",
    },
    subscription: null,
    deviceLimit: 5,
    memberships: [
      {
        membershipId: PLAN_ID,
        planId: "00000000-0000-4000-8000-000000000002",
        planName: "Pro Plan",
        planNameEn: "Pro Plan",
        planType: "shared",
        subscriptionType: "subscription",
        startsAt: "2025-01-01T00:00:00Z",
        expiresAt: "2099-01-01T00:00:00Z",
        monthlyTrafficBytes: "1000000",
        usedTrafficBytes: "100000",
        status: "applied",
        serviceState: "active",
        deviceLimit: 5,
        boundDeviceCount: 2,
        connectionCode: "00000000-0000-4000-8000-000000000003",
        rotatedAt: null,
        nextRotationAt: null,
      },
    ],
  };
}

function sampleDevices() {
  return [
    {
      id: CURRENT_DEVICE_ID,
      membershipId: PLAN_ID,
      hwid: "a".repeat(64),
      platform: "macos",
      deviceName: "This Laptop",
      osVersion: "Ubuntu 24.04",
      arch: "x86_64",
      appVersion: "0.1.11",
      lastSeenAt: "2026-12-30T10:00:00Z",
      createdAt: "2026-12-01T10:00:00Z",
      isCurrent: true,
    },
    {
      id: OTHER_DEVICE_ID,
      membershipId: PLAN_ID,
      hwid: "b".repeat(64),
      platform: "macos",
      deviceName: "Office Desktop",
      osVersion: "Windows 11",
      arch: "x86_64",
      appVersion: "0.1.11",
      lastSeenAt: "2026-12-29T10:00:00Z",
      createdAt: "2026-12-02T10:00:00Z",
      isCurrent: false,
    },
  ];
}

test("displayVersion strips build number suffixes while keeping semantic version", () => {
  assert.equal(displayVersion("0.1.11 (12)"), "0.1.11");
  assert.equal(displayVersion("v0.1.11+12"), "0.1.11");
  assert.equal(displayVersion("0.1.11+12"), "0.1.11");
  assert.equal(displayVersion("v0.1.11-beta.1+42"), "0.1.11-beta.1");
  assert.equal(displayVersion("0.1.19"), "0.1.19");
  assert.equal(displayVersion("", "0.1.0"), "0.1.0");
});

test("SettingsView displays semantic version without build number suffix", async () => {
  calls = [];
  usePreferences.setState({ language: "en" });
  useAccount.setState({ account: sampleAccount(), devices: [], authenticated: true });
  useApp.setState({
    error: null,
    desktop: { activePlanId: PLAN_ID, onboarded: true, debugLog: false, selected: {}, mode: "rule", port: 7890 },
    device: {
      deviceName: "This Laptop",
      hwid: "a".repeat(64),
      arch: "x86_64",
      osVersion: "Ubuntu 24.04",
      appVersion: "0.1.11+12",
    },
  });

  document.body.innerHTML = "<main></main>";
  root = createRoot(document.querySelector("main"));
  await act(async () => root.render(createElement(SettingsView)));

  const versionEl = [...document.querySelectorAll("strong.mono")].find((el) => el.textContent.startsWith("Aurelix "));
  assert.ok(versionEl, "Expected version element in SettingsView");
  assert.equal(versionEl.textContent, "Aurelix v0.1.11");
});

test("unbindDevice ignores non-current and unknown devices, and unbinds current device", async () => {
  calls = [];
  const account = sampleAccount();
  const devices = sampleDevices();
  accountResponse = account;
  devicesResponse = { devices: devices.filter((d) => d.id !== CURRENT_DEVICE_ID) };

  useAccount.setState({
    account,
    devices,
    authenticated: true,
    isLoadingAccount: false,
    accountError: null,
  });

  // Non-current device must be ignored without invoking unbind_device
  const ignoredOther = await unbindDevice(OTHER_DEVICE_ID);
  assert.equal(ignoredOther, false);
  assert.deepEqual(calls, []);

  // Unknown device ID must also be ignored
  const ignoredUnknown = await unbindDevice("00000000-0000-4000-8000-000000000999");
  assert.equal(ignoredUnknown, false);
  assert.deepEqual(calls, []);

  // Current device can still be unbound normally
  const unboundCurrent = await unbindDevice(CURRENT_DEVICE_ID);
  assert.equal(unboundCurrent, true);
  assert.deepEqual(calls[0], ["unbind_device", { id: CURRENT_DEVICE_ID }]);
  assert.equal(calls[1][0], "account");
  assert.equal(calls[2][0], "devices");
});

test("OverviewView only shows unbind button for the current device", async () => {
  calls = [];
  const account = sampleAccount();
  const devices = sampleDevices();
  accountResponse = account;
  devicesResponse = { devices: devices.filter((d) => d.id !== CURRENT_DEVICE_ID) };

  usePreferences.setState({ language: "en" });
  useAccount.setState({
    account,
    devices,
    authenticated: true,
    isLoadingAccount: false,
    accountError: null,
    monthlyTrafficPackDebits: {},
  });
  useApp.setState({
    error: null,
    desktop: { activePlanId: PLAN_ID, onboarded: true, debugLog: false, selected: {}, mode: "rule" },
  });
  useProxies.setState({ proxies: [], groups: [], pings: {} });

  document.body.innerHTML = "<main></main>";
  root = createRoot(document.querySelector("main"));
  await act(async () => root.render(createElement(OverviewView)));

  const t = catalog.en;
  const expandBtn = document.querySelector(".plan-devices button.expand");
  assert.ok(expandBtn, "Expected expand devices button");
  await act(async () => expandBtn.click());

  const rows = [...document.querySelectorAll(".device-row")];
  assert.equal(rows.length, 2);

  // Current device row has the unbind button
  const currentRow = rows.find((r) => r.textContent.includes("This Laptop"));
  const otherRow = rows.find((r) => r.textContent.includes("Office Desktop"));
  assert.ok(currentRow);
  assert.ok(otherRow);

  const currentBtn = currentRow.querySelector("button");
  assert.ok(currentBtn, "Expected unbind button on current device row");
  assert.equal(currentBtn.textContent, t.unbindDevice);
  assert.equal(otherRow.querySelector("button"), null, "Non-current device row must not render unbind button");

  // Clicking unbind on current device opens confirmation dialog and triggers unbind_device
  await act(async () => currentBtn.click());
  const dialog = document.querySelector("dialog");
  assert.ok(dialog, "Expected confirmation dialog for current device");
  assert.match(dialog.textContent, new RegExp(t.unbindCurrentConfirmTitle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));

  const confirmBtn = [...dialog.querySelectorAll("button")].find((b) => b.textContent === t.unbindDevice);
  assert.ok(confirmBtn, "Expected confirm unbind button");
  await act(async () => confirmBtn.click());

  assert.deepEqual(calls[0], ["unbind_device", { id: CURRENT_DEVICE_ID }]);
});
