import { useEffect, useState } from 'react';
import { Gauge, Workflow, GitBranch, ArrowLeftRight, ScrollText, Settings } from 'lucide-react';
import { useCopy } from '../i18n/format';
import { BrandMark, Rates, statusLabel } from '../components/common';
import { loadProxies, loadRules, report, useApp } from '../stores/desktop';
import { OverviewView } from './OverviewView';
import { ProxiesView } from './ProxiesView';
import { RulesView } from './RulesView';
import { ConnectionsView } from './ConnectionsView';
import { LogsView } from './LogsView';
import { SettingsView } from './SettingsView';

const pages = [
  ['navOverview', Gauge, OverviewView],
  ['navProxies', Workflow, ProxiesView],
  ['navRules', GitBranch, RulesView],
  ['navConnections', ArrowLeftRight, ConnectionsView],
  ['navLogs', ScrollText, LogsView],
  ['navSettings', Settings, SettingsView],
] as const;
function Footer() {
  const { t } = useCopy(), s = useApp((s) => s.desktop);
  return (
    <footer className="sidebar-foot">
      <div>
        <i className={'dot' + (s?.running ? ' online' : '')} />
        {t[statusLabel(s, true)]}
        {s?.tun && <span className="badge">{t.tunAbbreviation}</span>}
      </div>
      {s?.running && <Rates />}
    </footer>
  );
}
export function MainLayout() {
  const { t } = useCopy(), [index, setIndex] = useState(0);
  useEffect(() => {
    void loadProxies().catch(report);
    void loadRules().catch(report);
  }, []);
  const View = pages[index][2];
  return (
    <main className="shell">
      <aside className="sidebar">
        <div className="brand">
          <span><BrandMark size={16} /></span>
          {t.brandName}
        </div>
        <nav>
          {pages.map(([key, Icon], i) => (
            <button key={key} aria-current={i === index ? 'page' : undefined} onClick={() => setIndex(i)}>
              <Icon size={17} />
              {t[key]}
            </button>
          ))}
        </nav>
        <Footer />
      </aside>
      <View />
    </main>
  );
}
