import { createRoot } from 'react-dom/client';
import { useEffect } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { catalog } from './i18n/catalog';
import { useLocale, usePreferences } from './stores/preferences';
import { command, diagWarn, refresh, report, startDesktopListeners, useAccount, useApp } from './stores/desktop';
import { LoginView } from './views/LoginView';
import { MainLayout } from './views/MainLayout';
import { Banner, BrandMark, Spinner, UpdateDialog } from './components/common';
import './styles/vantage-tokens.css';
import './styles/app.css';
import './styles/desktop.css';

function RestoreSplash() {
  const locale = useLocale();
  const t = catalog[locale];
  return (
    <main className="restore-splash">
      <BrandMark size={28} badge />
      <div className="restore-status">
        <Spinner />
        <span>{t.restoringSession}</span>
      </div>
    </main>
  );
}

function App() {
  const locale = useLocale();
  const theme = usePreferences((s) => s.theme);
  const hwid = useApp((s) => s.device?.hwid ?? '');
  const authenticated = useAccount((s) => s.authenticated);
  const isRestoringSession = useAccount((s) => s.isRestoringSession);

  useEffect(() => {
    if (isTauri()) {
      return startDesktopListeners();
    }
  }, []);

  useEffect(() => {
    document.documentElement.lang = locale;
    if (isTauri()) {
      void command('tray_labels', { labels: catalog[locale] }).catch(report);
    }
  }, [locale]);

  useEffect(() => {
    const media = matchMedia('(prefers-color-scheme: light)');
    const apply = () => {
      document.documentElement.dataset.theme = theme === 'system'
        ? (media.matches ? 'light' : 'dark')
        : theme;
    };
    apply();
    media.addEventListener('change', apply);
    if (isTauri()) {
      void getCurrentWindow()
        .setTheme(theme === 'system' ? null : theme)
        .catch((err) => diagWarn('window', 'setTheme failed', err));
    }
    return () => media.removeEventListener('change', apply);
  }, [theme]);

  useEffect(() => {
    const quit = (e: KeyboardEvent) => {
      if (isTauri() && e.ctrlKey && e.key.toLowerCase() === 'q') {
        e.preventDefault();
        void command('quit').catch(report);
      }
    };
    window.addEventListener('keydown', quit);
    return () => window.removeEventListener('keydown', quit);
  }, []);

  return (
    <>
      <Banner />
      <UpdateDialog />
      {isRestoringSession
        ? <RestoreSplash />
        : authenticated
          ? <MainLayout />
          : <LoginView refresh={refresh} report={report} hwid={hwid} />}
    </>
  );
}

createRoot(document.getElementById('root')!).render(<App />);
