import { useEffect, useMemo, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { ArrowLeftRight, Pause, Play, Search, Trash2, X } from "lucide-react";
import { Empty, Page, Panel } from "../components/common";
import { displayNode } from "../i18n/displayNode";
import { bytes, fmt, useCopy } from "../i18n/format";
import {
  command,
  report,
  useApp,
  useConnections,
  useTraffic,
  type Connection,
  type Connections,
} from "../stores/desktop";

const ROW_HEIGHT = 56;
const OVERSCAN = 6;

function connectionHost(conn: Connection): string {
  const host = conn.metadata.host || conn.metadata.destinationIP || "—";
  return conn.metadata.destinationPort
    ? `${host}:${conn.metadata.destinationPort}`
    : host;
}

function buildPolyline(values: number[], maxVal: number, width: number, height: number): string {
  if (values.length < 2) return "";
  const step = width / Math.max(1, values.length - 1);
  return values
    .map((v, i) => {
      const x = (i * step).toFixed(1);
      const y = (height - (Math.min(v, maxVal) / maxVal) * (height - 4) - 2).toFixed(1);
      return `${x},${y}`;
    })
    .join(" ");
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

  const samples = history.length >= 2 ? history : [{ up: 0, down: 0 }, { up, down }];
  const maxVal = Math.max(
    1024,
    ...samples.map((s) => Math.max(s.up, s.down)),
  );
  const downPoints = buildPolyline(samples.map((s) => s.down), maxVal, 260, 46);
  const upPoints = buildPolyline(samples.map((s) => s.up), maxVal, 260, 46);

  return (
    <Panel className="sparkline-header">
      <div className="sparkline-metrics">
        <div className="metric-block">
          <small>{t.connectionsDownloadLabel}</small>
          <strong className="mono down">{bytes(down, locale)}/s</strong>
        </div>
        <div className="metric-block">
          <small>{t.connectionsUploadLabel}</small>
          <strong className="mono up">{bytes(up, locale)}/s</strong>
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
        viewBox="0 0 260 46"
        preserveAspectRatio="none"
        aria-hidden="true"
      >
        <polyline className="spark-down" points={downPoints} />
        <polyline className="spark-up" points={upPoints} />
      </svg>
    </Panel>
  );
}

export function ConnectionsView() {
  const { t, locale } = useCopy();
  const running = useApp((s) => Boolean(s.desktop?.running));
  const data = useConnections();
  const [query, setQuery] = useState("");
  const [paused, setPaused] = useState(false);
  const [frozen, setFrozen] = useState<Connections | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(420);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    let unlisten: UnlistenFn | null = null;

    void listen<Connections>("connections-tick", ({ payload }) => {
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

    void command("watch_connections", { enabled: true }).catch(report);

    return () => {
      active = false;
      unlisten?.();
      void command("watch_connections", { enabled: false }).catch(() => {});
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
        .join(" ")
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
      bar={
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
                onClick={() => setQuery("")}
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
              onClick={() => void command("close_all_connections").catch(report)}
            >
              <Trash2 size={13} />
              <span>{t.closeAll}</span>
            </button>
          </div>
        </div>
      }
    >
      <TrafficSparklineHeader
        activeCount={allConnections.length}
        downloadTotal={currentData.downloadTotal}
        uploadTotal={currentData.uploadTotal}
      />

      <Panel className="stream-panel">
        {!running ? (
          <Empty
            icon={<ArrowLeftRight size={26} />}
            title={t.connectionsEmptyKernelTitle}
            detail={t.connectionsEmptyKernelSubtitle}
          />
        ) : allConnections.length === 0 ? (
          <Empty
            icon={<ArrowLeftRight size={26} />}
            title={t.connectionsEmptyActiveTitle}
            detail={t.connectionsEmptyActiveSubtitle}
          />
        ) : filtered.length === 0 ? (
          <Empty
            icon={<Search size={24} />}
            title={t.connectionsEmptySearchTitle}
            detail={t.connectionsEmptySearchSubtitle}
          />
        ) : (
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
                  return (
                    <div
                      key={conn.id}
                      className="conn-row"
                      style={{ height: `${ROW_HEIGHT}px` }}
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
                          ↓ {bytes(conn.download, locale)}
                        </span>
                        <span className="up">↑ {bytes(conn.upload, locale)}</span>
                      </div>
                      <button
                        type="button"
                        className="icon"
                        aria-label={t.connectionsCloseHelp}
                        title={t.connectionsCloseHelp}
                        onClick={() =>
                          void command("close_connection", { id: conn.id }).catch(
                            report,
                          )
                        }
                      >
                        <X size={14} />
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        )}
      </Panel>
    </Page>
  );
}
