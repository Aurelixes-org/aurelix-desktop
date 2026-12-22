import { useMemo, useRef, useState } from 'react';
import {
  Activity,
  ArrowUpDown,
  CheckCircle,
  ChevronDown,
  RefreshCw,
  Search,
  Star,
  Workflow,
  X,
} from 'lucide-react';
import { Empty, Modes, Page, Panel, Spinner, useAction } from '../components/common';
import { displayNode } from '../i18n/displayNode';
import { fmt, useCopy } from '../i18n/format';
import {
  command,
  loadProxies,
  ping,
  report,
  selectProxy,
  useApp,
  useProxies,
  type ProxyGroup,
  type ProxyNode,
} from '../stores/desktop';

type SortMode = 'original' | 'latency' | 'name';
const sortOrder: SortMode[] = ['original', 'latency', 'name'];

function latencyClass(value: number | null | 'pending' | undefined): string {
  if (value === undefined || value === 'pending') return 'muted';
  if (value === null) return 'danger';
  if (value < 150) return 'good';
  if (value <= 350) return 'warn';
  return 'danger';
}

function ProxyGroupCard({
  group,
  defaultOpen,
  nodeMap,
  groupMap,
  onSelect,
}: {
  group: ProxyGroup;
  defaultOpen: boolean;
  nodeMap: Map<string, ProxyNode>;
  groupMap: Map<string, ProxyGroup>;
  onSelect: (group: string, node: string) => void;
}) {
  const { t } = useCopy();
  const savedFavorites = useApp((s) => s.desktop?.favorites);
  const pings = useProxies((s) => s.pings);
  const [open, setOpen] = useState(defaultOpen);
  const [sort, setSort] = useState<SortMode>('original');
  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [testingGroup, setTestingGroup] = useState(false);

  const selectedNode = group.now ?? group.proxies[0] ?? '';
  const favorites = savedFavorites ?? [];
  const isSelectable = group.type.toLowerCase() === 'select';

  const visibleNodes = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = q
      ? group.proxies.filter((name) => name.toLowerCase().includes(q))
      : [...group.proxies];

    if (sort === 'name') {
      list.sort((a, b) => a.localeCompare(b));
    } else if (sort === 'latency') {
      list.sort((a, b) => {
        const pa = pings[a];
        const pb = pings[b];
        const va = typeof pa === 'number' ? pa : Number.POSITIVE_INFINITY;
        const vb = typeof pb === 'number' ? pb : Number.POSITIVE_INFINITY;
        return va - vb;
      });
    }
    return list;
  }, [group.proxies, pings, query, sort]);

  async function testGroup() {
    if (testingGroup) return;
    setTestingGroup(true);
    try {
      const targets = visibleNodes.filter((name) => nodeMap.has(name));
      const pool = targets.slice();
      const workers = Array.from({ length: Math.min(6, pool.length) }, async () => {
        while (pool.length > 0) {
          const next = pool.shift();
          if (next) await ping(next);
        }
      });
      await Promise.all(workers);
    } finally {
      setTestingGroup(false);
    }
  }

  function cycleSort() {
    const idx = sortOrder.indexOf(sort);
    setSort(sortOrder[(idx + 1) % sortOrder.length]);
  }

  const sortLabel
    = sort === 'original'
      ? t.sortOriginal
      : sort === 'latency'
        ? t.sortLatency
        : t.sortName;

  return (
    <Panel className="proxy-group">
      <header className="proxy-group-head">
        <button
          type="button"
          className="proxy-group-toggle"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        >
          <span className="proxy-group-title">{group.name}</span>
          <span className="badge">{group.type}</span>
          {selectedNode && (
            <span className="proxy-group-selected">{displayNode(selectedNode)}</span>
          )}
          <span className="badge mono">{group.proxies.length}</span>
        </button>
        <div className="proxy-group-tools">
          <button
            type="button"
            className="compact"
            title={sortLabel}
            onClick={cycleSort}
          >
            <ArrowUpDown size={13} />
            <span>{sortLabel}</span>
          </button>
          <button
            type="button"
            className={'icon' + (searchOpen ? ' active' : '')}
            aria-label={t.search}
            title={t.search}
            onClick={() => {
              setSearchOpen((v) => !v);
              if (searchOpen) setQuery('');
            }}
          >
            <Search size={14} />
          </button>
          <button
            type="button"
            className="compact"
            disabled={testingGroup}
            title={t.proxiesTestGroup}
            onClick={() => void testGroup()}
          >
            {testingGroup ? <Spinner /> : <Activity size={13} />}
            <span>{testingGroup ? t.proxiesTesting : t.proxiesTestGroup}</span>
          </button>
          <button
            type="button"
            className="icon"
            aria-label={open ? t.collapse : t.expand}
            onClick={() => setOpen((v) => !v)}
          >
            <ChevronDown className={open ? 'rotated' : ''} size={15} />
          </button>
        </div>
      </header>

      {open && (
        <>
          {searchOpen && (
            <div className="inline-search">
              <Search size={14} />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t.proxiesSearchPlaceholder}
                autoFocus
              />
              {query && (
                <button
                  type="button"
                  className="icon"
                  aria-label={t.clearSearch}
                  onClick={() => setQuery('')}
                >
                  <X size={14} />
                </button>
              )}
            </div>
          )}

          <div className="node-grid">
            {visibleNodes.map((name) => {
              const isSelected = name === selectedNode;
              const isFav = favorites.some(
                (f) => f.group === group.name && f.node === name
              );
              const nodeMeta = nodeMap.get(name);
              const nestedGroup = groupMap.get(name);
              const latency = pings[name];
              const isDirectTestable = Boolean(nodeMeta);

              return (
                <div
                  key={name}
                  className={'node-card' + (isSelected ? ' selected' : '')}
                  role="button"
                  tabIndex={0}
                  aria-pressed={isSelected}
                  onClick={() => { if (isSelectable) onSelect(group.name, name); }}
                  onKeyDown={(e) => {
                    if (!isSelectable || e.target !== e.currentTarget) return;
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault();
                      onSelect(group.name, name);
                    }
                  }}
                >
                  <div className="node-top">
                    <span className="node-heading">
                      {isSelected && <CheckCircle className="node-check" size={15} aria-hidden="true" />}
                      <span className="node-name" title={name}>{displayNode(name)}</span>
                    </span>
                    <button
                      type="button"
                      className={'icon star' + (isFav ? ' pinned' : '')}
                      aria-label={
                        isFav ? t.proxiesUnpinFavoriteHelp : t.proxiesPinFavoriteHelp
                      }
                      title={
                        isFav ? t.proxiesUnpinFavoriteHelp : t.proxiesPinFavoriteHelp
                      }
                      onClick={(e) => {
                        e.stopPropagation();
                        void command('toggle_favorite', {
                          group: group.name,
                          node: name,
                        }).catch(report);
                      }}
                    >
                      <Star size={14} fill={isFav ? 'currentColor' : 'none'} />
                    </button>
                  </div>

                  <div className="node-bottom">
                    <div className="inline">
                      <span className="badge">
                        {nodeMeta?.type ?? nestedGroup?.type ?? name}
                      </span>
                      {nestedGroup?.now && (
                        <span className="node-child" title={nestedGroup.now}>
                          {displayNode(nestedGroup.now)}
                        </span>
                      )}
                    </div>

                    {isDirectTestable && (
                      <button
                        type="button"
                        className={'latency ' + latencyClass(latency)}
                        title={t.proxiesTestNodeHelp}
                        onClick={(e) => {
                          e.stopPropagation();
                          void ping(name);
                        }}
                      >
                        {latency === 'pending'
                          ? (
                              <Spinner />
                            )
                          : typeof latency === 'number'
                            ? (
                                `${latency} ${t.unitMs}`
                              )
                            : latency === null
                              ? (
                                  t.proxiesTimeout
                                )
                              : (
                                  t.proxiesPing
                                )}
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </>
      )}
    </Panel>
  );
}

export function ProxiesView() {
  const { t } = useCopy();
  const desktop = useApp((s) => s.desktop);
  const groups = useProxies((s) => s.groups);
  const proxies = useProxies((s) => s.proxies);
  const action = useAction();
  const [toast, setToast] = useState<{ id: number; node: string } | null>(null);
  const toastId = useRef(0);

  function handleSelect(group: string, node: string) {
    const selection = selectProxy(group, node);
    if (!selection) return;
    const id = ++toastId.current;
    setToast({ id, node });
    void selection.catch(() => setToast((current) => current?.id === id ? null : current));
  }

  const nodeMap = useMemo(
    () => new Map(proxies.map((p) => [p.name, p])),
    [proxies]
  );
  const groupMap = useMemo(
    () => new Map(groups.map((g) => [g.name, g])),
    [groups]
  );

  async function handleRefresh() {
    if (!desktop?.running && desktop?.activePlanId) {
      await command('sync_plan', { id: desktop.activePlanId });
    }
    await loadProxies();
  }

  return (
    <Page
      title="navProxies"
      className="proxies-page"
      overlay={(
        <div className="proxy-toast-region" role="status" aria-atomic="true">
          {toast && (
            <div
              className="proxy-switch-toast"
              key={toast.id}
              onAnimationEnd={() => setToast((current) => current?.id === toast.id ? null : current)}
            >
              <CheckCircle size={15} aria-hidden="true" />
              <span>{fmt(t.proxiesSwitchedFormat, displayNode(toast.node))}</span>
            </div>
          )}
        </div>
      )}
      bar={(
        <div className="page-bar">
          <Modes />
          <button
            type="button"
            className="compact"
            disabled={action.busy}
            onClick={() => void action.run(handleRefresh)}
          >
            {action.busy ? <Spinner /> : <RefreshCw size={13} />}
            <span>{action.busy ? t.refreshing : t.refresh}</span>
          </button>
        </div>
      )}
    >
      {groups.length === 0
        ? (
            <Panel>
              <Empty
                icon={<Workflow size={26} />}
                title={
                  desktop?.running
                    ? t.proxiesEmptyGroupsTitle
                    : t.proxiesEmptyKernelTitle
                }
                detail={
                  desktop?.running
                    ? t.proxiesEmptyGroupsSubtitle
                    : t.proxiesEmptyKernelSubtitle
                }
              />
            </Panel>
          )
        : (
            groups.map((group, idx) => (
              <ProxyGroupCard
                key={group.name}
                group={group}
                defaultOpen={idx === 0}
                nodeMap={nodeMap}
                groupMap={groupMap}
                onSelect={handleSelect}
              />
            ))
          )}
    </Page>
  );
}
