import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Copy, Pause, Play, ScrollText, Search, Trash2, X } from 'lucide-react';
import { Empty, Page, Panel } from '../components/common';
import { useCopy } from '../i18n/format';
import { command, report, useLogs, type Log } from '../stores/desktop';

type LogFilter = 'all' | 'error' | 'warning' | 'info' | 'debug' | 'kernel';

function formatClock(timestamp: number): string {
  const d = new Date(timestamp);
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  const ss = String(d.getSeconds()).padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}

function normalizeLevel(raw: string): Exclude<LogFilter, 'all'> {
  const v = raw.toLowerCase();
  if (v.includes('err')) return 'error';
  if (v.includes('warn')) return 'warning';
  if (v.includes('debug')) return 'debug';
  if (v.includes('kernel') || v.includes('core')) return 'kernel';
  return 'info';
}

export function LogsView() {
  const { t } = useCopy();
  const liveEntries = useLogs((s) => s.entries);
  const [filter, setFilter] = useState<LogFilter>('all');
  const [query, setQuery] = useState('');
  const [paused, setPaused] = useState(false);
  const [frozen, setFrozen] = useState<Log[]>([]);
  const [copied, setCopied] = useState(false);
  const streamRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1500);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const entries = paused ? frozen : liveEntries;

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return entries.filter((entry) => {
      const level = normalizeLevel(entry.type);
      if (filter !== 'all' && level !== filter) return false;
      if (q && !entry.payload.toLowerCase().includes(q) && !level.includes(q)) {
        return false;
      }
      return true;
    });
  }, [entries, filter, query]);

  useEffect(() => {
    if (paused) return;
    const el = streamRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [filtered.length, paused]);

  function togglePause() {
    setPaused((prev) => {
      if (!prev) setFrozen(liveEntries);
      return !prev;
    });
  }

  function clearLogs() {
    useLogs.setState({ entries: [] });
    setFrozen([]);
  }

  async function copyVisibleLogs() {
    if (filtered.length === 0) return;
    const text = filtered
      .map(
        (entry) =>
          `${formatClock(entry.at)} [${normalizeLevel(entry.type).toUpperCase()}] ${entry.payload}`
      )
      .join('\n');
    try {
      await command('clipboard', { text });
      setCopied(true);
    } catch (err) {
      report(err);
    }
  }

  const pills: [LogFilter, string][] = [
    ['all', t.logsFilterAll],
    ['error', t.logsFilterError],
    ['warning', t.logsFilterWarning],
    ['info', t.logsFilterInfo],
    ['debug', t.logsFilterDebug],
    ['kernel', t.logsFilterKernel],
  ];

  return (
    <Page
      title="navLogs"
      className="fixed-page"
      bar={(
        <div className="page-bar">
          <div className="filter-pills" role="group" aria-label={t.navLogs}>
            {pills.map(([key, label]) => (
              <button
                key={key}
                type="button"
                className={'pill-filter' + (filter === key ? ' active' : '')}
                aria-pressed={filter === key}
                onClick={() => setFilter(key)}
              >
                {label}
              </button>
            ))}
          </div>

          <div className="inline">
            <div className="search-box">
              <Search size={13} />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t.logsSearchPlaceholder}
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
            <button
              type="button"
              className="compact"
              onClick={togglePause}
              title={paused ? t.resume : t.pause}
            >
              {paused ? <Play size={13} /> : <Pause size={13} />}
              <span>{paused ? t.resume : t.pause}</span>
            </button>
            <button
              type="button"
              className="compact"
              disabled={filtered.length === 0}
              onClick={() => void copyVisibleLogs()}
              title={copied ? t.copied : t.copy}
            >
              {copied ? <Check size={13} /> : <Copy size={13} />}
              <span>{copied ? t.copied : t.copy}</span>
            </button>
            <button
              type="button"
              className="compact"
              disabled={entries.length === 0}
              onClick={clearLogs}
              title={t.clear}
            >
              <Trash2 size={13} />
              <span>{t.clear}</span>
            </button>
          </div>
        </div>
      )}
    >
      <Panel className="stream-panel">
        {entries.length === 0
          ? (
              <Empty
                icon={<ScrollText size={26} />}
                title={t.logsEmptyTitle}
                detail={t.logsEmptySubtitle}
              />
            )
          : filtered.length === 0
            ? (
                <Empty
                  icon={<Search size={24} />}
                  title={t.logsEmptySearchTitle}
                  detail={t.logsEmptySearchSubtitle}
                />
              )
            : (
                <div ref={streamRef} className="log-stream mono">
                  {filtered.map((entry) => {
                    const level = normalizeLevel(entry.type);
                    return (
                      <div key={entry.id} className="log-row">
                        <span className="log-time">{formatClock(entry.at)}</span>
                        <span className={'log-level ' + level}>
                          {level.toUpperCase()}
                        </span>
                        <span className="log-text">{entry.payload}</span>
                      </div>
                    );
                  })}
                </div>
              )}
      </Panel>
    </Page>
  );
}
