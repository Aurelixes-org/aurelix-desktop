import { useEffect, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { Check, Copy, LogOut, RefreshCw } from 'lucide-react';
import { Dialog, Page, Panel, Segment, Spinner, Toggle, useAction } from '../components/common';
import { displayVersion, fmt, useCopy } from '../i18n/format';
import {
  clearSession,
  command,
  DEFAULT_PROXY_PORT,
  diagWarn,
  preferences,
  report,
  useAccount,
  useApp,
  type UpdateInfo,
} from '../stores/desktop';
import { usePreferences } from '../stores/preferences';

export function SettingsView() {
  const { t } = useCopy();
  const desktop = useApp((s) => s.desktop);
  const device = useApp((s) => s.device);
  const account = useAccount((s) => s.account);
  const language = usePreferences((s) => s.language);
  const setLanguage = usePreferences((s) => s.setLanguage);
  const theme = usePreferences((s) => s.theme);
  const setTheme = usePreferences((s) => s.setTheme);

  const [portInput, setPortInput] = useState(String(desktop?.port ?? DEFAULT_PROXY_PORT));
  const [autostart, setAutostart] = useState(false);
  const [copiedHwid, setCopiedHwid] = useState(false);
  const [upgradePrompt, setUpgradePrompt] = useState(false);
  const action = useAction();
  const updateAction = useAction();

  useEffect(() => {
    if (desktop?.port) setPortInput(String(desktop.port));
  }, [desktop?.port]);

  useEffect(() => {
    if (!isTauri()) return;
    void command<boolean>('autostart')
      .then((enabled) => setAutostart(Boolean(enabled)))
      .catch((err) => diagWarn('settings', 'autostart status check failed', err));
  }, []);

  useEffect(() => {
    if (!copiedHwid) return;
    const timer = window.setTimeout(() => setCopiedHwid(false), 2000);
    return () => window.clearTimeout(timer);
  }, [copiedHwid]);

  async function applyPort() {
    const parsed = Number(portInput.trim());
    if (!Number.isInteger(parsed) || parsed < 1024 || parsed > 65535) {
      report({ kind: 'invalidPortRange' });
      return;
    }
    await preferences({ port: parsed });
  }

  async function toggleAutostart() {
    const next = !autostart;
    const applied = await command<boolean>('autostart', { enabled: next });
    setAutostart(Boolean(applied));
  }

  async function toggleTun() {
    const enabled = !(desktop?.running ? desktop.tun : desktop?.preferredTun);
    if (enabled && desktop?.helperUpgradeRequired) {
      setUpgradePrompt(true);
      return;
    }
    if (enabled && !desktop?.helperInstalled) {
      await command('helper_install', { install: true });
    }
    try {
      await preferences({ tun: enabled });
    } catch (err) {
      if (enabled && (err as { kind?: string } | null)?.kind === 'tunHelperUpgradeRequired') {
        setUpgradePrompt(true);
        return;
      }
      throw err;
    }
  }

  async function handleSignOut() {
    await command('sign_out');
    clearSession();
  }

  async function handleCheckUpdates() {
    const res = await command<UpdateInfo | null>('check_update');
    if (res?.available) {
      useApp.setState({
        availableUpdate: res,
        updateProgress: null,
      });
    } else {
      report({ kind: 'upToDate' });
    }
  }

  const busy = Boolean(desktop?.busy || action.busy);
  const tunChecked = Boolean(
    desktop?.running ? desktop.tun : desktop?.preferredTun
  );
  const deviceMeta = [device?.deviceName, device?.arch, device?.osVersion]
    .filter(Boolean)
    .join(' · ');

  return (
    <Page title="navSettings" className="settings-page">
      <Panel>
        <h2 className="section-label">{t.settingsGeneralSection}</h2>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsLanguageTitle}</strong>
          </div>
          <Segment
            neutral
            label={t.settingsLanguageTitle}
            value={language}
            items={[
              ['system', t.languageSystem],
              ['zh-Hans', t.languageZh],
              ['en', t.languageEn],
            ]}
            change={setLanguage}
          />
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsAppearanceTitle}</strong>
          </div>
          <Segment
            neutral
            label={t.settingsAppearanceTitle}
            value={theme}
            items={[
              ['system', t.appearanceSystem],
              ['dark', t.appearanceDark],
              ['light', t.appearanceLight],
            ]}
            change={setTheme}
          />
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsLaunchAtLoginTitle}</strong>
          </div>
          <Toggle
            label={t.settingsLaunchAtLoginTitle}
            checked={autostart}
            disabled={busy}
            change={() => void action.run(toggleAutostart)}
          />
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsMixedPortTitle}</strong>
          </div>
          <div className="inline">
            <input
              type="number"
              className="port-input mono"
              min={1024}
              max={65535}
              value={portInput}
              onChange={(e) => setPortInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') void action.run(applyPort);
              }}
            />
            <button
              type="button"
              className="compact"
              disabled={busy || portInput.trim() === String(desktop?.port ?? DEFAULT_PROXY_PORT)}
              onClick={() => void action.run(applyPort)}
            >
              {t.apply}
            </button>
          </div>
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsAllowLanTitle}</strong>
          </div>
          <Toggle
            label={t.settingsAllowLanTitle}
            checked={Boolean(desktop?.allowLan)}
            disabled={busy}
            change={() =>
              void action.run(() =>
                preferences({ allowLan: !desktop?.allowLan }))}
          />
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsLogLevelTitle}</strong>
          </div>
          <select
            className="select-input"
            aria-label={t.settingsLogLevelTitle}
            value={desktop?.logLevel ?? 'info'}
            disabled={busy}
            onChange={(e) =>
              void action.run(() => preferences({ logLevel: e.target.value }))}
          >
            <option value="debug">{t.debug}</option>
            <option value="info">{t.info}</option>
            <option value="warning">{t.warning}</option>
            <option value="error">{t.error}</option>
            <option value="silent">{t.quiet}</option>
          </select>
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsDebugLogTitle}</strong>
            <p>{t.settingsDebugLogSubtitle}</p>
          </div>
          <Toggle
            label={t.settingsDebugLogTitle}
            checked={Boolean(desktop?.debugLog ?? import.meta.env.DEV)}
            disabled={busy}
            change={() =>
              void action.run(() =>
                preferences({ debugLog: !(desktop?.debugLog ?? import.meta.env.DEV) }))}
          />
        </div>
      </Panel>

      <Panel>
        <h2 className="section-label">{t.settingsTunSection}</h2>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsTunToggleTitle}</strong>
            <p>{t.settingsTunToggleSubtitle}</p>
          </div>
          <Toggle
            label={t.settingsTunToggleTitle}
            checked={tunChecked}
            disabled={busy}
            change={() => void action.run(toggleTun)}
          />
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <div className="inline">
              <strong>{t.settingsHelperDaemonFormat}</strong>
              <span
                className={
                  'badge ' + (
                    desktop?.helperUpgradeRequired
                      ? 'warning'
                      : desktop?.helperInstalled
                        ? 'green'
                        : ''
                  )
                }
              >
                {desktop?.helperUpgradeRequired
                  ? t.helperStateUpgradeRequired
                  : desktop?.helperInstalled
                    ? t.helperStateEnabled
                    : t.helperStateNotRegistered}
              </span>
            </div>
            <p>{t.settingsHelperDaemonSubtitle}</p>
          </div>
          <button
            type="button"
            className={
              desktop?.helperUpgradeRequired || !desktop?.helperInstalled
                ? 'primary compact'
                : 'danger compact'
            }
            disabled={busy}
            onClick={() =>
              void action.run(() =>
                command('helper_install', {
                  install: Boolean(desktop?.helperUpgradeRequired || !desktop?.helperInstalled),
                }))}
          >
            {action.busy && <Spinner />}
            <span>
              {desktop?.helperUpgradeRequired
                ? t.settingsHelperUpgrade
                : desktop?.helperInstalled
                  ? t.settingsHelperUninstall
                  : t.settingsHelperInstall}
            </span>
          </button>
        </div>
      </Panel>

      <Panel>
        <h2 className="section-label">{t.settingsAccountDeviceSection}</h2>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsHWIDTitle}</strong>
            <p className="mono hwid-value">{device?.hwid ?? t.notAvailable}</p>
            {deviceMeta && <p>{deviceMeta}</p>}
          </div>
          <button
            type="button"
            className="compact"
            disabled={!device?.hwid}
            onClick={() =>
              void action.run(async () => {
                if (!device?.hwid) return;
                await command('clipboard', { text: device.hwid });
                setCopiedHwid(true);
              })}
          >
            {copiedHwid ? <Check size={13} /> : <Copy size={13} />}
            <span>{copiedHwid ? t.copied : t.copy}</span>
          </button>
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong>
              {fmt(
                t.settingsSignedInAsFormat,
                account?.user.email ?? t.notAvailable
              )}
            </strong>
          </div>
          <button
            type="button"
            className="danger compact"
            disabled={busy}
            onClick={() => void action.run(handleSignOut)}
          >
            <LogOut size={13} />
            <span>{t.signOut}</span>
          </button>
        </div>
      </Panel>

      <Panel>
        <h2 className="section-label">{t.settingsUpdatesSection}</h2>

        <div className="setting-row">
          <div className="setting-info">
            <strong>{t.settingsAutoUpdatesTitle}</strong>
          </div>
          <Toggle
            label={t.settingsAutoUpdatesTitle}
            checked={Boolean(desktop?.autoUpdates)}
            disabled={busy}
            change={() =>
              void action.run(() =>
                preferences({ autoUpdates: !desktop?.autoUpdates }))}
          />
        </div>

        <div className="setting-row">
          <div className="setting-info">
            <strong className="mono">
              {fmt(
                t.settingsVersionFormat,
                `v${displayVersion(device?.appVersion, '0.1.0')}`
              )}
            </strong>
          </div>
          <button
            type="button"
            className="compact"
            disabled={updateAction.busy}
            onClick={() => void updateAction.run(handleCheckUpdates)}
          >
            {updateAction.busy ? <Spinner /> : <RefreshCw size={13} />}
            <span>{t.settingsCheckUpdates}</span>
          </button>
        </div>
      </Panel>
      {upgradePrompt && (
        <Dialog title={t.tunUpgradeTitle} description={t.tunUpgradeMessage} close={() => setUpgradePrompt(false)}>
          <button type="button" onClick={() => setUpgradePrompt(false)}>
            {t.cancel}
          </button>
          <button
            type="button"
            className="primary"
            onClick={() => {
              setUpgradePrompt(false);
              void action.run(async () => {
                await command('helper_install', { install: true });
                await preferences({ tun: true });
              });
            }}
          >
            {t.tunUpgradeAction}
          </button>
        </Dialog>
      )}
    </Page>
  );
}
