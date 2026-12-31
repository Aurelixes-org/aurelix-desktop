import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Check, Shield, ShieldCheck, X, LoaderCircle } from 'lucide-react';
import { catalog, notice, type Label } from '../i18n/catalog';
import { bytes, displayVersion, fmt, useCopy } from '../i18n/format';
import { command, preferences, report, useApp, useTraffic, type Mode, type DesktopState } from '../stores/desktop';

export function BrandMark({ size = 18, badge = false }: { size?: number; badge?: boolean }) {
  const svg = (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
      <g fill="currentColor">
        <path d="M8 54 27 10h8l10 22-11 6-3-8-10 24Z" />
        <path d="m36 43 12-7 8 18H43Z" />
      </g>
    </svg>
  );
  return badge ? <span className="brand-badge">{svg}</span> : svg;
}

export function useAction() {
  const [busy, setBusy] = useState(false);
  const guard = useRef(false);
  return {
    busy,
    run: async (work: () => Promise<unknown>) => {
      if (guard.current) {
        return;
      }
      guard.current = true;
      setBusy(true);
      try {
        await work();
      } catch (e) {
        report(e);
      } finally {
        guard.current = false;
        setBusy(false);
      }
    },
  };
}

export function Page({
  title,
  bar,
  children,
  overlay,
  className = '',
}: {
  title: Label;
  bar?: ReactNode;
  children: ReactNode;
  overlay?: ReactNode;
  className?: string;
}) {
  const { t } = useCopy();
  return (
    <section className={'page ' + className}>
      <header className="page-head">
        <h1>{t[title]}</h1>
        {bar}
      </header>
      <div className="scroll">
        <div className="content">{children}</div>
      </div>
      {overlay}
    </section>
  );
}

export function Panel({ children, className = '' }: { children: ReactNode; className?: string }) {
  return <section className={'panel ' + className}>{children}</section>;
}

export function Empty({ title, detail, icon }: { title: string; detail: string; icon?: ReactNode }) {
  return (
    <div className="empty">
      {icon}
      <strong>{title}</strong>
      <p>{detail}</p>
    </div>
  );
}

export function Segment<T extends string>({
  value,
  items,
  change,
  neutral = false,
  label,
}: {
  value: T;
  items: [T, string][];
  change: (v: T) => void;
  neutral?: boolean;
  label: string;
}) {
  return (
    <div className={'segments' + (neutral ? ' neutral' : '')} role="group" aria-label={label}>
      {items.map(([v, text]) => (
        <button type="button" key={v} aria-pressed={value === v} onClick={() => change(v)}>
          {text}
        </button>
      ))}
    </div>
  );
}

export function Modes() {
  const { t } = useCopy();
  const mode = useApp((s) => s.desktop?.mode ?? 'rule');
  return (
    <Segment<Mode>
      value={mode}
      label={t.menuRoutingModeFormat.replace(/[:：]?\s*%@/, '')}
      items={[
        ['rule', t.proxyModeRule],
        ['global', t.proxyModeGlobal],
        ['direct', t.proxyModeDirect],
      ]}
      change={(nextMode) => {
        void preferences({ mode: nextMode }).catch(report);
      }}
    />
  );
}

export function Toggle({
  label,
  checked,
  disabled = false,
  change,
}: {
  label: string;
  checked: boolean;
  disabled?: boolean;
  change: () => void;
}) {
  return (
    <button
      type="button"
      className="toggle"
      role="switch"
      aria-label={label}
      aria-checked={checked}
      disabled={disabled}
      onClick={change}
    >
      <span className="switch-track"><i /></span>
      {label}
    </button>
  );
}

export function Rates() {
  const { locale } = useCopy();
  const { up, down } = useTraffic();
  return (
    <span className="rates">
      <span>
        ↓
        {' '}
        {bytes(down, locale)}
        /s
      </span>
      <span>
        ↑
        {' '}
        {bytes(up, locale)}
        /s
      </span>
    </span>
  );
}

export function StatusIcon({ running }: { running: boolean }) {
  const Icon = running ? ShieldCheck : Shield;
  return (
    <span className={'shield' + (running ? ' online' : '')}>
      <Icon size={24} />
    </span>
  );
}

export function statusLabel(s: DesktopState | null, side = false): Label {
  if (s?.tun) return 'statusTunProtected';
  if (s?.systemProxy) return 'statusProxyActive';
  if (s?.running) return 'statusKernelReady';
  return side ? 'statusDisconnected' : 'overviewNotConnected';
}

export function Dialog({
  title,
  description,
  body,
  children,
  close,
}: {
  title: string;
  description?: string;
  body?: ReactNode;
  children: ReactNode;
  close: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const { t } = useCopy();
  useEffect(() => {
    const d = ref.current;
    d?.showModal();
    return () => d?.close();
  }, []);
  return (
    <dialog
      ref={ref}
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
      aria-label={title}
    >
      <header>
        <h2>{title}</h2>
        <button className="icon" aria-label={t.close} onClick={close}><X size={16} /></button>
      </header>
      {description && <p>{description}</p>}
      {body}
      <footer>{children}</footer>
    </dialog>
  );
}

export function Banner() {
  const { locale, t } = useCopy();
  const error = useApp((s) => s.error);
  const id = useApp((s) => s.banner);
  useEffect(() => {
    if (!error) {
      return;
    }
    const timer = window.setTimeout(() => useApp.setState({ error: null }), 5000);
    return () => clearTimeout(timer);
  }, [error, id]);
  if (!error) return null;
  const kind = (error as { kind?: string }).kind;
  const info = kind === 'recovered' || kind === 'upToDate';
  const text = kind === 'recovered' ? t.recoveredProxyNotice : kind === 'upToDate' ? t.upToDate : notice(locale, error);
  return (
    <aside className={info ? 'info' : ''} role="alert">
      {info && <Check size={16} />}
      <span>{text}</span>
      <button aria-label={t.close} className="icon" onClick={() => useApp.setState({ error: null })}><X size={16} /></button>
    </aside>
  );
}

export function UpdateDialog() {
  const { locale, t } = useCopy();
  const update = useApp((s) => s.availableUpdate);
  const progress = useApp((s) => s.updateProgress);
  const action = useAction();
  const [installError, setInstallError] = useState<unknown>(null);
  if (!update?.available) return null;
  const cleanVersion = displayVersion(update.version);
  const version = cleanVersion ? `v${cleanVersion}` : '';
  const description = fmt(t.updateDialogMessageFormat, version);
  const percent = progress && progress.total && progress.total > 0
    ? Math.min(100, Math.floor((progress.downloaded / progress.total) * 100))
    : null;
  const close = () => {
    if (!action.busy) {
      setInstallError(null);
      useApp.setState({ availableUpdate: null, updateProgress: null });
    }
  };
  const progressText = percent === 100
    ? t.updatePreparing
    : percent !== null
      ? fmt(t.updateDownloadingFormat, percent)
      : progress
        ? fmt(t.updateDownloadingAmountFormat, bytes(progress.downloaded, locale))
        : t.updateDownloading;
  const status = (
    <>
      {action.busy && <progress aria-label={progressText} value={percent ?? undefined} max={100} />}
      {installError != null && <p role="alert">{notice(locale, installError)}</p>}
    </>
  );
  return (
    <Dialog title={t.updateDialogTitle} description={description} body={status} close={close}>
      <button type="button" disabled={action.busy} onClick={close}>{t.updateDialogLater}</button>
      <button
        type="button"
        className="primary"
        disabled={action.busy}
        onClick={() => void action.run(async () => {
          setInstallError(null);
          useApp.setState({ updateProgress: null });
          try {
            await command('install_update');
            useApp.setState({ availableUpdate: null, updateProgress: null });
          } catch (error) {
            setInstallError(error);
          }
        })}
      >
        {action.busy && <Spinner />}
        {action.busy ? progressText : t.updateDialogInstall}
      </button>
    </Dialog>
  );
}

export function Upgrade() {
  const active = useApp((s) => s.upgrade);
  const { t } = useCopy();
  return active ? <div className="upgrade" role="status">{t.updateRequiredPrefix}</div> : null;
}

export function Spinner() {
  return <LoaderCircle className="spin" size={14} aria-hidden />;
}

export function modeText(locale: keyof typeof catalog, mode: Mode) {
  const labels = {
    rule: 'proxyModeRule',
    global: 'proxyModeGlobal',
    direct: 'proxyModeDirect',
  } as const;
  return catalog[locale][labels[mode]];
}
