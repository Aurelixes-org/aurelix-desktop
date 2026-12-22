import { BrandMark, Spinner, Upgrade } from '../components/common';
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { catalog } from '../i18n/catalog';
import { useLocale, usePreferences } from '../stores/preferences';

function Horizon() {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current;
    const ctx = canvas?.getContext('2d');
    if (!ctx || !canvas) return;
    let frame = 0;
    const render = (time: number) => {
      const w = canvas.clientWidth,
        h = canvas.clientHeight;
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      ctx.clearRect(0, 0, w, h);
      const y = h * 0.82 + h * 0.008 * Math.sin(time / 4500);
      const grad = ctx.createRadialGradient(
        w * 0.5,
        y,
        0,
        w * 0.5,
        y,
        w * 0.69
      );
      grad.addColorStop(0, 'rgba(194,239,116,.16)');
      grad.addColorStop(1, 'rgba(194,239,116,0)');
      ctx.fillStyle = grad;
      ctx.fillRect(0, 0, w, h);
      ctx.strokeStyle = 'rgba(194,239,116,.19)';
      ctx.beginPath();
      ctx.ellipse(
        w * 0.5,
        y + h * 0.55,
        w * 0.85,
        h * 0.61,
        0,
        Math.PI,
        Math.PI * 2
      );
      ctx.stroke();
      if (!matchMedia('(prefers-reduced-motion: reduce)').matches)
        frame = requestAnimationFrame(render);
    };
    render(0);
    return () => cancelAnimationFrame(frame);
  }, []);
  return <canvas aria-hidden ref={ref} />;
}
export function LoginView({
  refresh,
  report,
  hwid,
}: {
  refresh: () => Promise<void>;
  report: (e: unknown) => void;
  hwid: string;
}) {
  const locale = useLocale(),
    t = catalog[locale],
    setLanguage = usePreferences((s) => s.setLanguage);
  const [busy, setBusy] = useState(false);
  return (
    <main className="login">
      <Horizon />
      <button
        className="language"
        onClick={() => setLanguage(locale === 'en' ? 'zh-Hans' : 'en')}
      >
        {t.languageToggleShort}
      </button>
      <section className="card">
        <BrandMark size={28} badge />
        <h1>{t.loginWelcomeTitle}</h1>
        <p>{t.loginSubtitle}</p>
        <Upgrade />
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (busy) return;
            const data = new FormData(e.currentTarget);
            setBusy(true);
            try {
              await invoke('password_login', {
                email: data.get('email'),
                password: data.get('password'),
              });
              await refresh();
            } catch (err) {
              report(err);
            } finally {
              setBusy(false);
            }
          }}
        >
          <label>
            {t.loginEmailLabel}
            <input
              type="email"
              name="email"
              required
              autoComplete="username"
              placeholder={t.loginEmailPlaceholder}
            />
          </label>
          <label>
            {t.loginPasswordLabel}
            <input
              type="password"
              name="password"
              required
              maxLength={128}
              autoComplete="current-password"
            />
          </label>
          <button className="primary" disabled={busy}>
            {busy && <Spinner />}
            {busy ? t.loginSigningIn : t.loginSignIn}
          </button>
        </form>
        <div className="divider">{t.loginOrDivider}</div>
        <div className="providers">
          {(['google', 'github'] as const).map((provider) => (
            <button
              key={provider}
              onClick={() => invoke('oauth', { provider }).catch(report)}
            >
              {provider === 'google'
                ? t.loginContinueGoogle
                : t.loginContinueGitHub}
            </button>
          ))}
        </div>
        <p>
          {t.loginNoAccountPrompt}
          {' '}
          <button
            className="link"
            onClick={() => invoke('portal', { pricing: false }).catch(report)}
          >
            {t.loginRegisterAction}
          </button>
        </p>
        {hwid && (
          <small>
            {t.loginFooterDevicePrefix}
            {' '}
            ·
            {' '}
            {hwid.slice(0, 12)}
          </small>
        )}
      </section>
    </main>
  );
}
