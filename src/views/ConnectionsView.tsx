import { useEffect, useId, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent, type PointerEvent } from 'react';
import { createPortal } from 'react-dom';
import { isTauri } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { ArrowLeftRight, Check, GitBranch, Pause, Play, Search, Trash2, X } from 'lucide-react';
import { Empty, Page, Panel } from '../components/common';
import { displayNode } from '../i18n/displayNode';
import { bytes, fmt, useCopy } from '../i18n/format';
import { isValidIPv6 } from '../lib/rules';
import {
  addCustomRule,
  command,
  report,
  useApp,
  useConnections,
  useTraffic,
  type Connection,
  type Connections,
  type CustomRuleAction,
  type CustomRuleMatchType,
} from '../stores/desktop';

const ROW_HEIGHT = 56;
const OVERSCAN = 6;
const CHART_WIDTH = 250;
const CHART_HEIGHT = 56;
const CHART_PADDING = 6;
const CHART_PLOT_WIDTH = CHART_WIDTH - 2 * CHART_PADDING;
const CHART_BASELINE = CHART_HEIGHT - CHART_PADDING;
const sampleTime = new Intl.DateTimeFormat(undefined, {
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  hourCycle: 'h23',
  numberingSystem: 'latn',
});

function connectionHost(conn: Connection): string {
  const host = conn.metadata.host || conn.metadata.destinationIP || '—';
  return conn.metadata.destinationPort
    ? `${host}:${conn.metadata.destinationPort}`
    : host;
}

function TrafficSparklineHeader({
  activeCount,
  downloadTotal,
  uploadTotal,
}: {
  activeCount: number;
  downloadTotal: number;
  uploadTotal: number;
}) {
  const { t, locale } = useCopy();
  const { up, down, history } = useTraffic();
  const gradientId = useId();
  const [hover, setHover] = useState<{ fraction: number; top: number; right: number } | null>(null);

  useEffect(() => {
    const clearHover = () => setHover(null);
    window.addEventListener('resize', clearHover);
    return () => window.removeEventListener('resize', clearHover);
  }, []);

  const hasLine = history.length >= 2;
  const maxValue = Math.max(1024, ...history.map((sample) => Math.max(sample.up, sample.down)));
  const pointX = (index: number) => CHART_PADDING + index * CHART_PLOT_WIDTH / Math.max(1, history.length - 1);
  const pointY = (rate: number) => CHART_BASELINE - Math.max(0, rate) / maxValue * (CHART_BASELINE - CHART_PADDING);
  const downPoints = history.map((sample, index) => `${pointX(index)},${pointY(sample.down)}`).join(' ');
  const upPoints = history.map((sample, index) => `${pointX(index)},${pointY(sample.up)}`).join(' ');
  const areaBase = `${CHART_WIDTH - CHART_PADDING},${CHART_BASELINE} ${CHART_PADDING},${CHART_BASELINE}`;
  const hoveredIndex = hover && hasLine ? Math.round(hover.fraction * (history.length - 1)) : 0;
  const sample = hover && hasLine ? history[hoveredIndex] : undefined;

  function trackPointer(event: PointerEvent<SVGSVGElement>) {
    if (event.pointerType === 'touch') return;
    const rect = event.currentTarget.getBoundingClientRect();
    const x = (event.clientX - rect.left) * CHART_WIDTH / rect.width;
    setHover({
      fraction: Math.min(1, Math.max(0, (x - CHART_PADDING) / CHART_PLOT_WIDTH)),
      top: rect.top - 4,
      right: window.innerWidth - rect.right,
    });
  }

  return (
    <Panel className="sparkline-header">
      <div className="sparkline-metrics">
        <div className="metric-block">
          <small>{t.connectionsDownloadLabel}</small>
          <strong className="mono down">
            {bytes(down, locale)}
            /s
          </strong>
        </div>
        <div className="metric-block">
          <small>{t.connectionsUploadLabel}</small>
          <strong className="mono up">
            {bytes(up, locale)}
            /s
          </strong>
        </div>
        <div className="inline wrap">
          <span className="badge mono">
            {fmt(t.connectionsActiveCountFormat, activeCount)}
          </span>
          <span className="badge mono info">
            {fmt(t.connectionsTotalDownFormat, bytes(downloadTotal, locale))}
          </span>
          <span className="badge mono accent">
            {fmt(t.connectionsTotalUpFormat, bytes(uploadTotal, locale))}
          </span>
        </div>
      </div>
      <svg
        className="sparkline-svg"
        viewBox={`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`}
        aria-hidden="true"
        onPointerEnter={trackPointer}
        onPointerMove={trackPointer}
        onPointerLeave={() => setHover(null)}
        onPointerCancel={() => setHover(null)}
      >
        <defs>
          <linearGradient id={`${gradientId}-down`} className="spark-down" x2="0" y2="1" gradientUnits="objectBoundingBox">
            <stop stopColor="currentColor" stopOpacity="0.16" />
            <stop offset="1" stopColor="currentColor" stopOpacity="0" />
          </linearGradient>
          <linearGradient id={`${gradientId}-up`} className="spark-up" x2="0" y2="1" gradientUnits="objectBoundingBox">
            <stop stopColor="currentColor" stopOpacity="0.12" />
            <stop offset="1" stopColor="currentColor" stopOpacity="0" />
          </linearGradient>
        </defs>
        <line className="sparkline-grid" x1={CHART_PADDING} x2={CHART_WIDTH - CHART_PADDING} y1={CHART_HEIGHT / 2} y2={CHART_HEIGHT / 2} />
        {hasLine && (
          <>
            <polygon points={`${downPoints} ${areaBase}`} fill={`url(#${gradientId}-down)`} />
            <polygon points={`${upPoints} ${areaBase}`} fill={`url(#${gradientId}-up)`} />
            <polyline className="spark-down" points={downPoints} />
            <polyline className="spark-up" points={upPoints} />
          </>
        )}
        {sample && (
          <g className="sparkline-hover" transform={`translate(${pointX(hoveredIndex)} 0)`}>
            <line className="sparkline-crosshair" y1={CHART_PADDING - 2} y2={CHART_BASELINE + 2} />
            <circle className="spark-down" cy={pointY(sample.down)} r={sample.down === sample.up ? 4.5 : 2.75} />
            <circle className="spark-up" cy={pointY(sample.up)} r={sample.down === sample.up ? 1.75 : 2.75} />
          </g>
        )}
      </svg>
      {hover && sample && createPortal(
        <div className="sparkline-tooltip mono" style={{ top: hover.top, right: hover.right }}>
          <time dateTime={new Date(sample.at).toISOString()}>{sampleTime.format(sample.at)}</time>
          <span className="spark-down">
            ↓
            {' '}
            {bytes(sample.down, locale)}
            /s
          </span>
          <span className="spark-up">
            ↑
            {' '}
            {bytes(sample.up, locale)}
            /s
          </span>
        </div>,
        document.body
      )}
    </Panel>
  );
}

export function ConnectionsView() {
  const { t, locale } = useCopy();
  const running = useApp((s) => Boolean(s.desktop?.running));
  const data = useConnections();
  const [query, setQuery] = useState('');
  const [paused, setPaused] = useState(false);
  const [frozen, setFrozen] = useState<Connections | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(420);
  const [feedback, setFeedback] = useState<string | null>(null);
  const [menu, setMenu] = useState<{
    host: string | null;
    ip: string | null;
    left: number;
    top: number;
  } | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!feedback) return;
    const timer = window.setTimeout(() => setFeedback(null), 3500);
    return () => window.clearTimeout(timer);
  }, [feedback]);

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onDown = (e: MouseEvent) => {
      if (!menuRef.current?.contains(e.target as Node)) close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', close);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', close);
    };
  }, [menu]);

  const actionLabels: Record<CustomRuleAction, string> = {
    DIRECT: t.rulesActionDirect,
    PROXY: t.rulesActionProxy,
    REJECT: t.rulesActionReject,
  };

  function openQuickMenu(conn: Connection, x: number, y: number) {
    const host = conn.metadata.host?.trim() || null;
    const ip = conn.metadata.destinationIP?.trim() || null;
    if (!host && !ip) return;
    const menuWidth = 220;
    const menuHeight = (host ? 116 : 0) + (ip ? 116 : 0) + 16;
    const left = Math.min(Math.max(8, x), Math.max(8, window.innerWidth - menuWidth - 8));
    const top = Math.min(Math.max(8, y), Math.max(8, window.innerHeight - menuHeight - 8));
    setMenu({ host, ip, left, top });
  }

  function openQuickMenuFromButton(conn: Connection, e: ReactMouseEvent<HTMLButtonElement>) {
    e.stopPropagation();
    const rect = e.currentTarget.getBoundingClientRect();
    openQuickMenu(conn, rect.right - 220, rect.bottom + 4);
  }

  async function applyQuickRule(
    rawInput: string,
    matchType: CustomRuleMatchType,
    action: CustomRuleAction
  ) {
    setMenu(null);
    try {
      const rule = await addCustomRule(rawInput, matchType, action);
      setFeedback(fmt(t.connectionsQuickRuleAppliedFormat, rule.value, actionLabels[action]));
    } catch (err) {
      report(err);
    }
  }

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    let unlisten: UnlistenFn | null = null;

    void listen<Connections>('connections-tick', ({ payload }) => {
      if (active) {
        useConnections.setState({
          connections: payload.connections ?? [],
          uploadTotal: payload.uploadTotal ?? 0,
          downloadTotal: payload.downloadTotal ?? 0,
        });
      }
    })
      .then((stop) => {
        if (!active) stop();
        else unlisten = stop;
      })
      .catch(report);

    void command('watch_connections', { enabled: true }).catch(report);

    return () => {
      active = false;
      unlisten?.();
      void command('watch_connections', { enabled: false }).catch(() => {});
    };
  }, []);

  useEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const update = () => setViewportHeight(el.clientHeight || 420);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const currentData = paused && frozen ? frozen : data;
  const allConnections = currentData.connections ?? [];

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return allConnections;
    return allConnections.filter((c) => {
      const target = [
        c.metadata.host,
        c.metadata.destinationIP,
        c.metadata.destinationPort,
        c.metadata.process,
        c.metadata.processPath,
        c.rule,
        ...c.chains,
      ]
        .filter(Boolean)
        .join(' ')
        .toLowerCase();
      return target.includes(q);
    });
  }, [allConnections, query]);

  const totalHeight = filtered.length * ROW_HEIGHT;
  const startIndex = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
  const visibleCount = Math.ceil(viewportHeight / ROW_HEIGHT) + OVERSCAN * 2;
  const endIndex = Math.min(filtered.length, startIndex + visibleCount);
  const slice = filtered.slice(startIndex, endIndex);

  function togglePause() {
    setPaused((prev) => {
      if (!prev) setFrozen(data);
      return !prev;
    });
  }

  return (
    <Page
      title="navConnections"
      className="fixed-page"
      bar={(
        <div className="page-bar">
          <div className="search-box">
            <Search size={13} />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t.connectionsSearchPlaceholder}
            />
            {query && (
              <button
                type="button"
                className="icon"
                aria-label={t.clearSearch}
                onClick={() => setQuery('')}
              >
                <X size={13} />
              </button>
            )}
          </div>

          <div className="inline">
            <button
              type="button"
              className="compact"
              onClick={togglePause}
            >
              {paused ? <Play size={13} /> : <Pause size={13} />}
              <span>{paused ? t.resume : t.pause}</span>
            </button>
            <button
              type="button"
              className="danger compact"
              disabled={!running || allConnections.length === 0}
              onClick={() => void command('close_all_connections').catch(report)}
            >
              <Trash2 size={13} />
              <span>{t.closeAll}</span>
            </button>
          </div>
        </div>
      )}
    >
      <TrafficSparklineHeader
        activeCount={allConnections.length}
        downloadTotal={currentData.downloadTotal}
        uploadTotal={currentData.uploadTotal}
      />

      {feedback && (
        <aside className="info" role="status">
          <Check size={15} />
          <span>{feedback}</span>
          <button
            type="button"
            className="icon"
            aria-label={t.close}
            onClick={() => setFeedback(null)}
          >
            <X size={14} />
          </button>
        </aside>
      )}

      <Panel className="stream-panel">
        {!running
          ? (
              <Empty
                icon={<ArrowLeftRight size={26} />}
                title={t.connectionsEmptyKernelTitle}
                detail={t.connectionsEmptyKernelSubtitle}
              />
            )
          : allConnections.length === 0
            ? (
                <Empty
                  icon={<ArrowLeftRight size={26} />}
                  title={t.connectionsEmptyActiveTitle}
                  detail={t.connectionsEmptyActiveSubtitle}
                />
              )
            : filtered.length === 0
              ? (
                  <Empty
                    icon={<Search size={24} />}
                    title={t.connectionsEmptySearchTitle}
                    detail={t.connectionsEmptySearchSubtitle}
                  />
                )
              : (
                  <div
                    ref={listRef}
                    className="virtual-list"
                    onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
                  >
                    <div
                      className="virtual-spacer"
                      style={{ height: `${totalHeight}px` }}
                    >
                      <div
                        className="virtual-window"
                        style={{ transform: `translateY(${startIndex * ROW_HEIGHT}px)` }}
                      >
                        {slice.map((conn) => {
                          const host = connectionHost(conn);
                          const chain = conn.chains[0]
                            ? displayNode(conn.chains[0])
                            : t.notAvailable;
                          const canRule = Boolean(
                            conn.metadata.host?.trim() || conn.metadata.destinationIP?.trim()
                          );
                          return (
                            <div
                              key={conn.id}
                              className="conn-row"
                              style={{ height: `${ROW_HEIGHT}px` }}
                              onContextMenu={(e) => {
                                if (!canRule) return;
                                e.preventDefault();
                                openQuickMenu(conn, e.clientX, e.clientY);
                              }}
                            >
                              <div className="conn-main">
                                <strong className="mono truncate" title={host}>
                                  {host}
                                </strong>
                                <div className="conn-meta">
                                  {conn.metadata.process && (
                                    <span className="truncate">
                                      {conn.metadata.process}
                                    </span>
                                  )}
                                  <span className="badge">{conn.rule || t.notAvailable}</span>
                                  <span className="badge accent">{chain}</span>
                                </div>
                              </div>
                              <div className="conn-stats mono">
                                <span className="down">
                                  ↓
                                  {' '}
                                  {bytes(conn.download, locale)}
                                </span>
                                <span className="up">
                                  ↑
                                  {' '}
                                  {bytes(conn.upload, locale)}
                                </span>
                              </div>
                              <div className="conn-actions">
                                {canRule && (
                                  <button
                                    type="button"
                                    className="icon"
                                    aria-label={t.connectionsQuickRuleHelp}
                                    title={t.connectionsQuickRuleHelp}
                                    onClick={(e) => openQuickMenuFromButton(conn, e)}
                                  >
                                    <GitBranch size={14} />
                                  </button>
                                )}
                                <button
                                  type="button"
                                  className="icon"
                                  aria-label={t.connectionsCloseHelp}
                                  title={t.connectionsCloseHelp}
                                  onClick={() =>
                                    void command('close_connection', { id: conn.id }).catch(
                                      report
                                    )}
                                >
                                  <X size={14} />
                                </button>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  </div>
                )}
      </Panel>
      {menu && createPortal(
        <div
          ref={menuRef}
          className="quick-menu"
          role="menu"
          style={{ top: menu.top, left: menu.left }}
        >
          {menu.host && (
            <div className="quick-menu-group">
              <div className="quick-menu-title truncate" title={menu.host}>
                {t.connectionsQuickRuleDomainGroup}
                {' · '}
                <span className="mono">{menu.host}</span>
              </div>
              {(['DIRECT', 'PROXY', 'REJECT'] as const).map((action) => (
                <button
                  key={`host-${action}`}
                  type="button"
                  role="menuitem"
                  className="quick-menu-item"
                  onClick={() => void applyQuickRule(menu.host!, 'DOMAIN-SUFFIX', action)}
                >
                  <span className={`quick-menu-dot ${action === 'DIRECT' ? 'green' : action === 'REJECT' ? 'danger' : 'accent'}`} />
                  <span>{actionLabels[action]}</span>
                </button>
              ))}
            </div>
          )}
          {menu.host && menu.ip && <div className="quick-menu-sep" />}
          {menu.ip && (
            <div className="quick-menu-group">
              <div className="quick-menu-title truncate" title={menu.ip}>
                {t.connectionsQuickRuleIpGroup}
                {' · '}
                <span className="mono">{menu.ip}</span>
              </div>
              {(['DIRECT', 'PROXY', 'REJECT'] as const).map((action) => (
                <button
                  key={`ip-${action}`}
                  type="button"
                  role="menuitem"
                  className="quick-menu-item"
                  onClick={() =>
                    void applyQuickRule(
                      menu.ip!,
                      isValidIPv6(menu.ip!) ? 'IP-CIDR6' : 'IP-CIDR',
                      action
                    )}
                >
                  <span className={`quick-menu-dot ${action === 'DIRECT' ? 'green' : action === 'REJECT' ? 'danger' : 'accent'}`} />
                  <span>{actionLabels[action]}</span>
                </button>
              ))}
            </div>
          )}
        </div>,
        document.body
      )}
    </Page>
  );
}
