import React, { useEffect, useMemo, useRef, useState } from 'react';
import { ArrowRight, CaseSensitive, Check, Regex, TextCursorInput, Undo2, X } from 'lucide-react';
import { createTranslator } from '../i18n/index.js';
import { DEFAULT_RULES, batchFolder, canApply, defaultTemplate, plan } from './batchRenameLogic.js';

/**
 * v4.2-Step 1: batch rename inside `context-overlay` (OverlayMode::BatchRename).
 * The preview is pure JS (batchRenameLogic.js); Apply sends only the rules —
 * Rust holds the selection, re-validates on disk and renames in two phases.
 */
export default function BatchRename({ payload, call }) {
  const t = useMemo(() => createTranslator(payload.lang), [payload.lang]);
  const [rules, setRules] = useState(DEFAULT_RULES);
  const [phase, setPhase] = useState('edit'); // edit | applied
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState(null); // { kind: 'ok' | 'error', text }
  const findRef = useRef(null);
  // Polish 1: header drag (Rust moves the window, backdrop and hook rect together).
  const [dragging, setDragging] = useState(false);
  const dragRef = useRef({ on: false, raf: 0 });
  const items = payload.items;
  const p = useMemo(() => plan(items, rules, payload.siblings || {}), [items, rules, payload.siblings]);
  const folder = batchFolder(items);
  const set = (patch) => {
    setMsg(null);
    setRules((r) => ({ ...r, ...patch }));
  };

  useEffect(() => {
    findRef.current?.focus();
  }, [payload.token]);

  const setMode = (mode) => {
    if (mode === rules.numberingMode) return;
    const tpl = rules.numberingTemplate;
    // Switch the template with the mode unless the user wrote their own.
    set({ numberingMode: mode, numberingTemplate: !tpl || tpl === defaultTemplate(rules.numberingMode) ? '' : tpl });
  };

  const apply = async () => {
    if (!canApply(p) || busy) return;
    setBusy(true);
    const r = await call('batch_rename_execute', { token: payload.token, rules });
    setBusy(false);
    if (r.ok) {
      setPhase('applied');
      setMsg({ kind: 'ok', text: t('ren.applied', { n: r.value?.renamed ?? p.changed }) });
    } else setMsg({ kind: 'error', text: r.error });
  };
  const undo = async () => {
    setBusy(true);
    const r = await call('batch_rename_undo', { token: payload.token });
    setBusy(false);
    if (r.ok) {
      setPhase('edit');
      setMsg({ kind: 'ok', text: t('ren.undone', { n: r.value ?? 0 }) });
    } else setMsg({ kind: 'error', text: r.error });
  };
  const close = () => call('dismiss_context_overlay');

  const onHeadDown = (e) => {
    if (e.button !== 0 || e.target.closest('button')) return; // never hijack ×
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    dragRef.current.on = true;
    setDragging(true);
    call('overlay_drag', { phase: 'start' });
  };
  const onHeadMove = () => {
    const d = dragRef.current;
    if (!d.on || d.raf) return;
    d.raf = requestAnimationFrame(() => {
      d.raf = 0;
      if (d.on) call('overlay_drag', { phase: 'move' });
    });
  };
  const onHeadEnd = () => {
    const d = dragRef.current;
    if (!d.on) return;
    d.on = false;
    if (d.raf) cancelAnimationFrame(d.raf);
    d.raf = 0;
    setDragging(false);
    call('overlay_drag', { phase: 'end' });
  };

  const onKey = (e) => {
    if (e.key === 'Enter' && !e.nativeEvent.isComposing && phase === 'edit' && e.target.tagName === 'INPUT' && e.target.type !== 'checkbox') {
      e.preventDefault();
      apply();
    }
  };

  const locked = phase === 'applied' || busy;
  const summary = p.error
    ? t('ren.badRegex')
    : p.conflicts
      ? t('ren.sumConflicts', { n: p.conflicts })
      : p.changed
        ? t('ren.sumChanged', { n: p.changed, total: items.length })
        : t('ren.sumNone');

  return (
    <div className="ren" data-phase={phase} onKeyDown={onKey}>
      <header
        className="ren-head"
        data-dragging={dragging || undefined}
        onPointerDown={onHeadDown}
        onPointerMove={onHeadMove}
        onPointerUp={onHeadEnd}
        onPointerCancel={onHeadEnd}
        onLostPointerCapture={onHeadEnd}
      >
        <span className="ren-head-icon">
          <TextCursorInput size={16} />
        </span>
        <span className="ren-head-text">
          <span className="ren-title">{t('ren.title')}</span>
          <span className="ren-sub">{folder.name ? t('ren.subtitle', { n: items.length, dir: folder.name }) : t('ren.subtitleMany', { n: items.length, d: folder.many })}</span>
        </span>
        <button className="ren-icon-btn" onClick={close} title={t('ren.close')} aria-label={t('ren.close')}>
          <X size={15} />
        </button>
      </header>

      <fieldset className="ren-rules" disabled={locked}>
        <div className="ren-row">
          <label className="ren-label" htmlFor="ren-find">
            {t('ren.find')}
          </label>
          <input id="ren-find" ref={findRef} className="ren-input" value={rules.find} placeholder={t('ren.findPh')} spellCheck={false} onChange={(e) => set({ find: e.target.value })} />
          <button className="ren-chip" aria-pressed={rules.caseSensitive} data-on={rules.caseSensitive || undefined} title={t('ren.caseTip')} onClick={() => set({ caseSensitive: !rules.caseSensitive })} data-case>
            <CaseSensitive size={15} />
          </button>
          <button className="ren-chip" aria-pressed={rules.useRegex} data-on={rules.useRegex || undefined} title={t('ren.regexTip')} onClick={() => set({ useRegex: !rules.useRegex })} data-regex>
            <Regex size={14} />
          </button>
        </div>
        <div className="ren-row">
          <label className="ren-label" htmlFor="ren-replace">
            {t('ren.replace')}
          </label>
          <input id="ren-replace" className="ren-input" value={rules.replace} placeholder={t('ren.replacePh')} spellCheck={false} onChange={(e) => set({ replace: e.target.value })} />
        </div>
        <div className="ren-row">
          <label className="ren-label" htmlFor="ren-prefix">
            {t('ren.prefix')}
          </label>
          <input id="ren-prefix" className="ren-input" value={rules.prefix} spellCheck={false} onChange={(e) => set({ prefix: e.target.value })} />
          <label className="ren-label ren-label-mid" htmlFor="ren-suffix">
            {t('ren.suffix')}
          </label>
          <input id="ren-suffix" className="ren-input" value={rules.suffix} spellCheck={false} onChange={(e) => set({ suffix: e.target.value })} />
        </div>
        <div className="ren-row ren-row-opts">
          <span className="ren-label" />
          <label className="ren-check">
            <input type="checkbox" checked={rules.includeExt} onChange={(e) => set({ includeExt: e.target.checked })} data-include-ext />
            {t('ren.includeExt')}
          </label>
          <label className="ren-check">
            <input type="checkbox" checked={rules.numberingEnabled} onChange={(e) => set({ numberingEnabled: e.target.checked })} data-numbering />
            {t('ren.numbering')}
          </label>
          {rules.numberingEnabled && (
            <div className="ren-seg" role="radiogroup" aria-label={t('ren.numbering')}>
              {['append', 'replace'].map((m) => (
                <button key={m} role="radio" aria-checked={rules.numberingMode === m} data-on={rules.numberingMode === m || undefined} onClick={() => setMode(m)}>
                  {t(m === 'append' ? 'ren.modeAppend' : 'ren.modeReplace')}
                </button>
              ))}
            </div>
          )}
        </div>
        {rules.numberingEnabled && (
          <div className="ren-row ren-num" data-numbering-row>
            <label className="ren-label" htmlFor="ren-tpl">
              {t('ren.template')}
            </label>
            <input
              id="ren-tpl"
              className="ren-input ren-mono"
              value={rules.numberingTemplate || defaultTemplate(rules.numberingMode)}
              title={t('ren.templateTip')}
              spellCheck={false}
              onChange={(e) => set({ numberingTemplate: e.target.value })}
            />
            <label className="ren-mini">
              {t('ren.start')}
              <input className="ren-input ren-num-in" type="number" min={0} value={rules.numberingStart} onChange={(e) => set({ numberingStart: e.target.value === '' ? 0 : Number(e.target.value) })} />
            </label>
            <label className="ren-mini">
              {t('ren.pad')}
              <select className="ren-input ren-num-in" value={rules.numberingPad} onChange={(e) => set({ numberingPad: Number(e.target.value) })}>
                {[1, 2, 3, 4].map((d) => (
                  <option key={d} value={d}>
                    {d}
                  </option>
                ))}
              </select>
            </label>
            <label className="ren-mini">
              {t('ren.step')}
              <input className="ren-input ren-num-in" type="number" min={1} max={100} value={rules.numberingStep} onChange={(e) => set({ numberingStep: e.target.value === '' ? 1 : Number(e.target.value) })} />
            </label>
          </div>
        )}
      </fieldset>

      <div className="ren-table" role="table" aria-label={t('ren.preview')}>
        <div className="ren-tr ren-th" role="row">
          <span role="columnheader">{t('ren.colBefore')}</span>
          <span />
          <span role="columnheader">{t('ren.colAfter')}</span>
        </div>
        <div className="ren-body">
          {p.rows.map((r, i) => (
            <div key={items[i].path} className="ren-tr" role="row" data-changed={r.changed || undefined} data-issue={r.issue || undefined} title={r.issue ? t(`ren.issue.${r.issue}`) : undefined}>
              <span className="ren-from" role="cell">
                {r.from}
              </span>
              <ArrowRight size={12} className="ren-arrow" />
              <span className="ren-to" role="cell">
                {r.to}
                {r.issue && <em className="ren-issue">{t(`ren.issue.${r.issue}`)}</em>}
              </span>
            </div>
          ))}
        </div>
      </div>

      <footer className="ren-foot">
        <span className="ren-sum" data-kind={msg?.kind ?? (p.error || p.conflicts ? 'error' : undefined)} data-summary>
          {msg?.kind === 'ok' && <Check size={13} />}
          {msg ? msg.text : summary}
        </span>
        {phase === 'edit' ? (
          <>
            <button className="ren-btn" onClick={close}>
              {t('ren.cancel')}
            </button>
            <button className="ren-btn" data-primary disabled={!canApply(p) || busy} onClick={apply} data-apply>
              {t('ren.apply')}
            </button>
          </>
        ) : (
          <>
            <button className="ren-btn" onClick={undo} disabled={busy} data-undo>
              <Undo2 size={13} /> {t('ren.undo')}
            </button>
            <button className="ren-btn" data-primary onClick={close} data-done>
              {t('ren.done')}
            </button>
          </>
        )}
      </footer>
    </div>
  );
}
