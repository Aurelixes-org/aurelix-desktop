import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown, GitBranch, Plus, Search, Trash2, X } from 'lucide-react';
import { Banner, Dialog, Empty, Page, Panel, Segment, Spinner, useAction } from '../components/common';
import { fmt, useCopy } from '../i18n/format';
import {
  formatRulePreview,
  parseRulePreview,
  resolvePreferredMatchType,
  type QuickRuleMatchChoice,
} from '../lib/rules';
import {
  addCustomRule,
  clearCustomRules,
  deleteCustomRule,
  loadRules,
  report,
  toggleCustomRule,
  updateCustomRuleAction,
  useRules,
  type CustomRule,
  type CustomRuleAction,
} from '../stores/desktop';

const MATCH_CHOICES: QuickRuleMatchChoice[] = [
  'auto',
  'DOMAIN-SUFFIX',
  'DOMAIN',
  'DOMAIN-KEYWORD',
  'IP-CIDR',
];

const ACTIONS: CustomRuleAction[] = ['DIRECT', 'PROXY', 'REJECT'];

function actionTone(action: CustomRuleAction): 'green' | 'accent' | 'danger' {
  if (action === 'DIRECT') return 'green';
  if (action === 'REJECT') return 'danger';
  return 'accent';
}

function ActionMenu({
  rule,
  labels,
  ariaLabel,
  disabled,
  onSelect,
}: {
  rule: CustomRule;
  labels: Record<CustomRuleAction, string>;
  ariaLabel: string;
  disabled: boolean;
  onSelect: (action: CustomRuleAction) => void;
}) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; right: number }>({ top: 0, right: 0 });
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (!menuRef.current?.contains(target) && !triggerRef.current?.contains(target)) {
        setOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    const onScroll = () => setOpen(false);
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onScroll);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onScroll);
    };
  }, [open]);

  function toggle() {
    if (open) {
      setOpen(false);
      return;
    }
    const rect = triggerRef.current?.getBoundingClientRect();
    if (rect) {
      setPos({
        top: rect.bottom + 4,
        right: Math.max(8, window.innerWidth - rect.right),
      });
    }
    setOpen(true);
  }

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`rule-action-pill ${actionTone(rule.action)}`}
        aria-label={ariaLabel}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={disabled}
        onClick={toggle}
      >
        <i className="rule-action-dot" />
        <span>{labels[rule.action]}</span>
        <ChevronDown size={11} />
      </button>
      {open && createPortal(
        <div
          ref={menuRef}
          className="quick-menu"
          role="menu"
          style={{ top: pos.top, right: pos.right }}
        >
          {ACTIONS.map((action) => (
            <button
              key={action}
              type="button"
              role="menuitemradio"
              aria-checked={rule.action === action}
              className="quick-menu-item"
              onClick={() => {
                setOpen(false);
                if (rule.action !== action) onSelect(action);
              }}
            >
              <span className={`quick-menu-dot ${actionTone(action)}`} />
              <span className="grow">{labels[action]}</span>
              {rule.action === action && <Check size={13} />}
            </button>
          ))}
        </div>,
        document.body
      )}
    </>
  );
}

export function RulesView() {
  const { t } = useCopy();
  const rules = useRules((s) => s.rules);
  const submitAction = useAction();
  const mutateAction = useAction();
  const [rawInput, setRawInput] = useState('');
  const [matchChoice, setMatchChoice] = useState<QuickRuleMatchChoice>('auto');
  const [selectedAction, setSelectedAction] = useState<CustomRuleAction>('DIRECT');
  const [query, setQuery] = useState('');
  const [showClearConfirm, setShowClearConfirm] = useState(false);

  useEffect(() => {
    void loadRules().catch(report);
  }, []);

  const actionLabels = useMemo<Record<CustomRuleAction, string>>(
    () => ({
      DIRECT: t.rulesActionDirect,
      PROXY: t.rulesActionProxy,
      REJECT: t.rulesActionReject,
    }),
    [t]
  );

  const matchLabels = useMemo<Record<QuickRuleMatchChoice, string>>(
    () => ({
      'auto': t.rulesMatchAuto,
      'DOMAIN-SUFFIX': t.rulesMatchDomainSuffix,
      'DOMAIN': t.rulesMatchDomain,
      'DOMAIN-KEYWORD': t.rulesMatchKeyword,
      'IP-CIDR': t.rulesMatchIpCidr,
    }),
    [t]
  );

  const preview = useMemo(
    () => parseRulePreview(rawInput, matchChoice),
    [rawInput, matchChoice]
  );

  const enabledCount = useMemo(
    () => rules.filter((r) => r.isEnabled).length,
    [rules]
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return rules;
    return rules.filter((rule) => {
      const hay = [
        rule.value,
        rule.matchType,
        rule.action,
        actionLabels[rule.action],
      ]
        .join(' ')
        .toLowerCase();
      return hay.includes(q);
    });
  }, [rules, query, actionLabels]);

  function handleSubmit(e?: React.FormEvent) {
    e?.preventDefault();
    const trimmed = rawInput.trim();
    if (!trimmed) return;
    const preferred = resolvePreferredMatchType(trimmed, matchChoice);
    void submitAction.run(async () => {
      await addCustomRule(trimmed, preferred, selectedAction);
      setRawInput('');
    });
  }

  return (
    <Page
      title="navRules"
      className="fixed-page"
      overlay={
        showClearConfirm
          ? (
              <Dialog
                title={t.rulesClearAllConfirmTitle}
                description={t.rulesClearAllConfirmMessage}
                close={() => setShowClearConfirm(false)}
              >
                <button type="button" onClick={() => setShowClearConfirm(false)}>
                  {t.cancel}
                </button>
                <button
                  type="button"
                  className="danger"
                  disabled={mutateAction.busy}
                  onClick={() => {
                    setShowClearConfirm(false);
                    void mutateAction.run(() => clearCustomRules());
                  }}
                >
                  {t.clear}
                </button>
              </Dialog>
            )
          : undefined
      }
    >
      <Banner />

      <Panel className="rules-add-panel">
        <div className="rules-add-head">
          <h2 className="section-label">{t.rulesQuickAddTitle}</h2>
          <p>{t.rulesQuickAddSubtitle}</p>
        </div>

        <form className="rules-add-form" onSubmit={handleSubmit}>
          <div className="rules-input-row">
            <input
              type="text"
              className="rules-target-input mono"
              value={rawInput}
              onChange={(e) => setRawInput(e.target.value)}
              placeholder={t.rulesInputPlaceholder}
              autoComplete="off"
              spellCheck={false}
            />
            <select
              className="select-input rules-match-select"
              aria-label={t.rulesMatchAuto}
              value={matchChoice}
              onChange={(e) => setMatchChoice(e.target.value as QuickRuleMatchChoice)}
            >
              {MATCH_CHOICES.map((choice) => (
                <option key={choice} value={choice}>
                  {matchLabels[choice]}
                </option>
              ))}
            </select>
          </div>

          <div className="rules-action-row">
            <Segment<CustomRuleAction>
              value={selectedAction}
              neutral
              label={t.rulesQuickAddTitle}
              items={[
                ['DIRECT', t.rulesActionDirect],
                ['PROXY', t.rulesActionProxy],
                ['REJECT', t.rulesActionReject],
              ]}
              change={setSelectedAction}
            />

            {preview && (
              <span className="rules-preview mono truncate" title={formatRulePreview(preview, selectedAction)}>
                {fmt(t.rulesDetectedFormat, formatRulePreview(preview, selectedAction))}
              </span>
            )}

            <button
              type="submit"
              className="primary compact rules-submit-btn"
              disabled={!rawInput.trim() || submitAction.busy}
            >
              {submitAction.busy ? <Spinner /> : <Plus size={14} />}
              <span>{t.rulesAddAction}</span>
            </button>
          </div>
        </form>
      </Panel>

      <Panel className="stream-panel">
        <div className="rules-toolbar">
          <div className="search-box rules-search">
            <Search size={13} />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t.rulesSearchPlaceholder}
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
            <span className="rules-count mono">
              {fmt(t.rulesCountFormat, enabledCount, rules.length)}
            </span>
            <button
              type="button"
              className="danger compact"
              disabled={rules.length === 0 || mutateAction.busy}
              onClick={() => setShowClearConfirm(true)}
            >
              <Trash2 size={13} />
              <span>{t.clear}</span>
            </button>
          </div>
        </div>

        {rules.length === 0
          ? (
              <Empty
                icon={<GitBranch size={26} />}
                title={t.rulesEmptyTitle}
                detail={t.rulesEmptySubtitle}
              />
            )
          : filtered.length === 0
            ? (
                <Empty
                  icon={<Search size={24} />}
                  title={t.rulesEmptySearchTitle}
                  detail={t.rulesEmptySearchSubtitle}
                />
              )
            : (
                <div className="rules-list">
                  {filtered.map((rule) => (
                    <div
                      key={rule.id}
                      className={`rule-row${rule.isEnabled ? '' : ' disabled'}`}
                    >
                      <button
                        type="button"
                        className="toggle rule-toggle"
                        role="switch"
                        aria-label={t.rulesToggleHelp}
                        aria-checked={rule.isEnabled}
                        disabled={mutateAction.busy}
                        onClick={() => void mutateAction.run(() => toggleCustomRule(rule.id))}
                      >
                        <span className="switch-track"><i /></span>
                      </button>

                      <div className="rule-main">
                        <strong className="mono truncate" title={rule.value}>
                          {rule.value}
                        </strong>
                        <span className="badge mono">{rule.matchType}</span>
                      </div>

                      <ActionMenu
                        rule={rule}
                        labels={actionLabels}
                        ariaLabel={t.rulesActionMenuHelp}
                        disabled={mutateAction.busy}
                        onSelect={(nextAction) =>
                          void mutateAction.run(() => updateCustomRuleAction(rule.id, nextAction))}
                      />

                      <button
                        type="button"
                        className="icon"
                        aria-label={t.delete}
                        title={t.delete}
                        disabled={mutateAction.busy}
                        onClick={() => void mutateAction.run(() => deleteCustomRule(rule.id))}
                      >
                        <Trash2 size={14} />
                      </button>
                    </div>
                  ))}
                </div>
              )}
      </Panel>
    </Page>
  );
}
