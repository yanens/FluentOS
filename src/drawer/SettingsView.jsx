import React, { useEffect, useState } from 'react';
import { Archive, ArrowLeft, ChevronDown, FolderOpen, LoaderCircle, MousePointerClick, Music, PanelBottom, Pencil, Plus, RefreshCw, RotateCcw, ShieldCheck, SlidersHorizontal, Sparkles, SquareArrowOutUpRight, Trash2, TriangleAlert } from 'lucide-react';
import { call, useT } from './useDrawerState.js';
import { playerSummary } from '../player/playerLogic.js';
import { EXPLORER_HYGIENE_KEYS, SHELL_HYGIENE_KEYS, TASKBAR_MODES, ctxSummary, desktopSummary, generalSummary, hygieneCount, legacyScancodeBanner, taskbarSummary } from './drawerLogic.js';

const EDGES = ['Left', 'Right', 'Top'];
const BUILT_INS = [
  ['showImageEditors', 'bi.editors'],
  ['showImageTools', 'bi.image'],
  ['showArchiveTools', 'bi.archive'],
  ['showDevTools', 'bi.dev'],
];
const LANGUAGES = [
  ['auto', 'lang.auto'],
  ['zh-CN', 'lang.zh'],
  ['en-US', 'lang.en'],
];
const DEFAULT_ARGS = '"{path}"';
/**
 * Accordion state (open section ids), kept per machine in localStorage.
 * Polish 2: v2 key — the 6-section layout starts with only 任务栏与呼出 open
 * (the old `['general', 'ctx']` choice is not carried over).
 */
const OPEN_KEY = 'fluentos.settings.open.v2';
export const DEFAULT_OPEN = ['taskbar'];

/** v4-Step 2: the taskbar surface's mode (absent in older configs → full replacement). */
export function taskbarModeOf(c) {
  return c?.taskbarBar?.mode === 'companion' ? 'companion' : 'full_replace';
}

/** v4-Step 2 "任务栏样式 / Taskbar style" (Polish 2: only rendered when a taskbar entry is on). */
function TaskbarStyleRow({ c, editConfig }) {
  const t = useT();
  const mode = taskbarModeOf(c);
  return (
    <div className="dr-setting dr-setting-col" data-taskbar-style title={t('set.taskbarStyleHint')}>
      <span className="dr-setting-text">
        <span>{t('set.taskbarStyle')}</span>
        <span className="dr-setting-sub">{t('set.taskbarStyleHint')}</span>
      </span>
      <div className="dr-segment" data-cols="2" role="radiogroup" aria-label={t('set.taskbarStyle')}>
        {TASKBAR_MODES.map((v) => (
          <button key={v} role="radio" aria-checked={mode === v} data-on={mode === v || undefined} onClick={() => mode !== v && editConfig('set_taskbar_mode', { mode: v })}>
            {t(`set.taskbarMode.${v}`)}
          </button>
        ))}
      </div>
    </div>
  );
}

/** v4.1-Polish 1 "节假日地区 / Holiday regions": multi-select pills (none = no built-in holidays). */
export const HOLIDAY_REGIONS = ['CN', 'JP'];
function HolidayRegionsRow({ c, editConfig }) {
  const t = useT();
  const on = Array.isArray(c.calendarHolidayRegions) ? c.calendarHolidayRegions : ['CN'];
  const toggle = (r) => {
    const next = HOLIDAY_REGIONS.filter((x) => (x === r ? !on.includes(x) : on.includes(x)));
    editConfig('set_calendar_holiday_regions', { regions: next });
  };
  return (
    <div className="dr-setting dr-setting-col" data-holiday-regions title={t('set.holidayRegionsSub')}>
      <span className="dr-setting-text">
        <span>{t('set.holidayRegions')}</span>
        <span className="dr-setting-sub">{t('set.holidayRegionsSub')}</span>
      </span>
      <div className="dr-segment" data-cols="2" role="group" aria-label={t('set.holidayRegions')}>
        {HOLIDAY_REGIONS.map((r) => (
          <button key={r} role="checkbox" aria-checked={on.includes(r)} data-on={on.includes(r) || undefined} onClick={() => toggle(r)}>
            {t(`set.region.${r}`)}
          </button>
        ))}
      </div>
    </div>
  );
}

/** v3.3 entry mode from the two stored flags (mirrors `EntryMode::from_flags`). */
export const ENTRY_MODES = ['edge', 'taskbar', 'both'];
export function entryModeOf(c) {
  const edge = c?.edgeTriggerEnabled !== false;
  const bar = c?.taskbarBar?.enabled !== false;
  return edge && bar ? 'both' : bar && !edge ? 'taskbar' : 'edge';
}
function loadOpen() {
  try {
    const v = JSON.parse(localStorage.getItem(OPEN_KEY));
    return Array.isArray(v) ? v : DEFAULT_OPEN;
  } catch {
    return DEFAULT_OPEN;
  }
}

/** Fluent accordion card: header (icon · title · live summary · chevron) over a 0fr ↔ 1fr body. */
function SettingsSection({ id, icon: Icon, title, summary, open, onToggle, compact, children }) {
  return (
    <section className="dr-acc" data-open={open || undefined} data-section={id} data-compact={compact || undefined}>
      <button className="dr-acc-head dr-reveal" aria-expanded={open} aria-controls={`acc-${id}`} onClick={() => onToggle(id)}>
        <span className="dr-acc-icon">
          <Icon size={15} />
        </span>
        <span className="dr-acc-text">
          <span className="dr-acc-title">{title}</span>
          <span className="dr-acc-sum">{summary}</span>
        </span>
        <ChevronDown size={15} className="dr-acc-chev" />
      </button>
      <div className="dr-acc-body" id={`acc-${id}`} inert={open ? undefined : ''}>
        <div className="dr-acc-inner">{children}</div>
      </div>
    </section>
  );
}

export function Switch({ checked, onChange, label, disabled }) {
  return <input type="checkbox" className="dr-switch" aria-label={label} checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />;
}

/** `sub` is also the row's tooltip (compact sections hide it unless `warn`). */
function Toggle({ label, sub, hint, checked, onChange, disabled, warn }) {
  return (
    <label className="dr-setting" data-disabled={disabled || undefined} data-warn={warn || undefined} title={hint ?? (typeof sub === 'string' ? sub : undefined)}>
      <span className="dr-setting-text">
        <span>{label}</span>
        {sub && <span className="dr-setting-sub">{sub}</span>}
      </span>
      <Switch checked={checked} onChange={onChange} label={label} disabled={disabled} />
    </label>
  );
}

/**
 * v4.2-Step 2 (Route A): a compact amber banner, shown only while a legacy
 * `LWin → F24` Scancode Map is live (one-click restore) or until the restart
 * that finishes the restore — absent otherwise.
 */
function LegacyScancodeBanner({ showToast }) {
  const t = useT();
  const [status, setStatus] = useState(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    call('get_scancode_map_status').then((r) => r.ok && setStatus(r.value));
  }, []);
  const mode = legacyScancodeBanner(status);
  if (!mode) return null;
  const restore = async () => {
    setBusy(true);
    const r = await call('set_scancode_map_enabled', { enabled: false });
    setBusy(false);
    if (r.ok) {
      setStatus(r.value);
      showToast(t('set.legacyScancodePending'));
    } else showToast(r.error);
  };
  return (
    <div className="dr-legacy" data-mode={mode} role="status" title={t('set.legacyScancodeSub')}>
      <TriangleAlert size={14} className="dr-legacy-icon" />
      <span className="dr-legacy-text">{t(mode === 'restore' ? 'set.legacyScancode' : 'set.legacyScancodePending')}</span>
      {mode === 'restore' && (
        <button className="dr-btn" onClick={restore} disabled={busy}>
          {busy ? <LoaderCircle size={13} className="dr-spin" /> : <ShieldCheck size={13} />} {t('set.legacyScancodeBtn')}
        </button>
      )}
    </div>
  );
}

const baseName = (p) => (p || '').split(/[\\/]/).pop();
const extSummary = (a, t) => [a.extensions?.length ? a.extensions.map((e) => `.${e}`).join(' ') : t('ca.allFiles'), a.forFolders ? t('ca.folders') : null].filter(Boolean).join(' · ');

/** Add / edit form. The program comes from the native picker (or a pasted full path). */
function ActionForm({ initial, onSave, onCancel, showToast }) {
  const t = useT();
  const [a, setA] = useState(() => ({
    id: '', label: '', exe: '', argsTemplate: DEFAULT_ARGS, extensions: [], forFolders: false, enabled: true, ...initial,
  }));
  const [exts, setExts] = useState(() => (initial?.extensions || []).join(', '));
  const [busy, setBusy] = useState(false);
  const set = (k) => (e) => setA((x) => ({ ...x, [k]: e.target.type === 'checkbox' ? e.target.checked : e.target.value }));

  const browse = async () => {
    const r = await call('pick_program');
    if (!r.ok) showToast(r.error);
    else if (r.value) setA((x) => ({ ...x, exe: r.value, label: x.label || baseName(r.value).replace(/\.(exe|bat|cmd|com)$/i, '') }));
  };
  const save = async () => {
    setBusy(true);
    const extensions = exts.split(/[,，\s]+/).map((e) => e.trim()).filter(Boolean);
    const ok = await onSave({ ...a, extensions });
    setBusy(false);
    if (ok) onCancel();
  };

  return (
    <div className="dr-form">
      <label className="dr-field">
        <span>{t('ca.name')}</span>
        <input value={a.label} maxLength={40} placeholder={t('ca.namePh')} onChange={set('label')} />
      </label>
      <label className="dr-field">
        <span>{t('ca.program')}</span>
        <div className="dr-field-row">
          <input value={a.exe} placeholder="C:\…\Program.exe" spellCheck={false} onChange={set('exe')} />
          <button className="dr-btn" onClick={browse} type="button">
            <FolderOpen size={13} /> {t('common.browse')}
          </button>
        </div>
      </label>
      <label className="dr-field">
        <span>{t('ca.args')}</span>
        <input value={a.argsTemplate} spellCheck={false} onChange={set('argsTemplate')} />
        <em>
          <code>{'{path}'}</code> {t('ca.argsPath')} · <code>{'{dir}'}</code> {t('ca.argsDir')}
        </em>
      </label>
      <label className="dr-field">
        <span>{t('ca.types')}</span>
        <input value={exts} placeholder={t('ca.typesPh')} spellCheck={false} onChange={(e) => setExts(e.target.value)} />
      </label>
      <label className="dr-check-row">
        <input type="checkbox" checked={a.forFolders} onChange={set('forFolders')} />
        <span>{t('ca.forFolders')}</span>
      </label>
      <div className="dr-form-actions">
        <button className="dr-btn" onClick={onCancel} type="button">
          {t('common.cancel')}
        </button>
        <button className="dr-primary" disabled={busy || !a.label.trim() || !a.exe.trim()} onClick={save} type="button">
          {t(a.id ? 'common.save' : 'common.add')}
        </button>
      </div>
    </div>
  );
}

function CustomActions({ actions, editConfig, showToast }) {
  const t = useT();
  const [editing, setEditing] = useState(null); // 'new' | id
  const [confirmDelete, setConfirmDelete] = useState(null);
  const save = async (action) => {
    const r = await editConfig('upsert_custom_action', { action });
    if (r.ok) showToast(action.id ? t('ca.saved') : t('ca.added', { name: action.label.trim() }));
    return r.ok;
  };
  return (
    <div className="dr-actions">
      {actions.map((a) =>
        editing === a.id ? (
          <ActionForm key={a.id} initial={a} onSave={save} onCancel={() => setEditing(null)} showToast={showToast} />
        ) : (
          <div key={a.id} className="dr-action" data-off={!a.enabled || undefined}>
            <span className="dr-action-icon">
              <SquareArrowOutUpRight size={14} />
            </span>
            <span className="dr-setting-text">
              <span className="dr-ellipsis">{a.label}</span>
              <span className="dr-setting-sub dr-ellipsis" title={a.exe}>
                {baseName(a.exe)} · {extSummary(a, t)}
              </span>
            </span>
            <button className="dr-icon-btn dr-mini" title={t('ca.edit')} onClick={() => setEditing(a.id)}>
              <Pencil size={13} />
            </button>
            {confirmDelete === a.id ? (
              <button
                className="dr-btn dr-danger"
                onClick={async () => {
                  setConfirmDelete(null);
                  const r = await editConfig('delete_custom_action', { id: a.id });
                  if (r.ok) showToast(t('ca.deleted', { name: a.label }));
                }}
                onBlur={() => setConfirmDelete(null)}
                autoFocus
              >
                {t('ca.confirmDelete')}
              </button>
            ) : (
              <button className="dr-icon-btn dr-mini" title={t('ca.delete')} onClick={() => setConfirmDelete(a.id)}>
                <Trash2 size={13} />
              </button>
            )}
            <Switch label={t('ca.enable', { name: a.label })} checked={a.enabled} onChange={(v) => save({ ...a, enabled: v })} />
          </div>
        ),
      )}
      {actions.length === 0 && editing !== 'new' && <div className="dr-actions-empty">{t('ca.empty')}</div>}
      {editing === 'new' ? (
        <ActionForm onSave={save} onCancel={() => setEditing(null)} showToast={showToast} />
      ) : (
        <button className="dr-add-action" onClick={() => setEditing('new')}>
          <Plus size={14} /> {t('ca.add')}
        </button>
      )}
    </div>
  );
}

const FORMATS = [
  ['zip', '.zip'],
  ['sevenZ', '.7z'],
  ['tarGz', '.tar.gz'],
  ['rar', '.rar'],
];
const BUILTIN_EXTRACT = '.zip .tar .tar.gz .tgz';
const EXTERNAL_EXTRACT = '.zip .7z .rar .tar .tar.gz .tgz .tar.xz .xz';
/** Formats a custom program can write (mirrors Rust `archivers::formats_for`). */
const customFormats = (exe) => (/(^|[\\/])(winrar|rar)\.exe$/i.test(exe || '') ? ['zip', 'rar'] : ['zip', 'sevenZ', 'tarGz']);

/** Resolved archiver view (shared by the section summary and the controls). */
function archiveInfo(archive, found, t) {
  const a = archive || { provider: 'builtin', customExe: null, format: 'zip' };
  const list = found ?? [{ kind: 'builtin', name: t('builtinEngine'), formats: ['zip', 'tarGz'] }];
  const current = list.find((x) => x.kind === a.provider);
  const missing = a.provider !== 'builtin' && a.provider !== 'custom' && !!found && !current;
  const formats = a.provider === 'custom' ? customFormats(a.customExe) : current?.formats ?? ['zip', 'tarGz'];
  const effective = formats.includes(a.format) ? a.format : 'zip';
  const name = a.provider === 'builtin' || missing ? t('builtinEngine') : a.provider === 'custom' ? baseName(a.customExe) || t('ar.custom') : current?.name ?? a.provider;
  return { a, list, current, missing, formats, effective, summary: `${name} · ${FORMATS.find(([f]) => f === effective)[1]}` };
}

/** 压缩与解压: default archiver (pills: 内置引擎 + detected + 自定义路径...) and format. */
function ArchiveSettings({ archive, found, editConfig, showToast }) {
  const t = useT();
  const { a, list, missing, formats, effective } = archiveInfo(archive, found, t);
  const save = async (next) => {
    const r = await editConfig('set_archive_config', { config: { ...a, ...next } });
    return r.ok;
  };
  const browse = async () => {
    const r = await call('pick_archiver');
    if (!r.ok) showToast(r.error);
    else if (r.value && (await save({ provider: 'custom', customExe: r.value }))) showToast(t('ar.customSet'));
  };
  const shownFormats = FORMATS.filter(([f]) => f !== 'rar' || formats.includes('rar'));
  const extractList = a.provider === 'builtin' || missing ? BUILTIN_EXTRACT : EXTERNAL_EXTRACT;

  return (
    <div className="dr-archive">
      <div className="dr-setting dr-setting-col">
        <span className="dr-setting-text">
          <span>{t('ar.default')}</span>
          <span className="dr-setting-sub">{t('ar.defaultSub')}</span>
        </span>
        <div className="dr-pills" role="radiogroup" aria-label={t('ar.default')}>
          {list.map((x) => (
            <button
              key={x.kind}
              role="radio"
              aria-checked={a.provider === x.kind}
              data-on={a.provider === x.kind || undefined}
              title={x.exe || t('ar.noInstall')}
              onClick={() => a.provider !== x.kind && save({ provider: x.kind })}
            >
              {x.kind === 'builtin' ? t('builtinEngine') : t('ar.detected', { name: x.name })}
            </button>
          ))}
          {missing && (
            <button role="radio" aria-checked data-on data-warn title={t('ar.missingTip')}>
              <TriangleAlert size={12} /> {t('ar.missing')}
            </button>
          )}
          <button role="radio" aria-checked={a.provider === 'custom'} data-on={a.provider === 'custom' || undefined} onClick={browse} title={t('ar.customTip')}>
            {t('ar.custom')}
          </button>
        </div>
        {a.provider === 'custom' && (
          <div className="dr-field dr-archive-path">
            <div className="dr-field-row">
              <input value={a.customExe || ''} readOnly spellCheck={false} placeholder={t('ar.noProgram')} title={a.customExe || ''} />
              <button className="dr-btn" type="button" onClick={browse}>
                <FolderOpen size={13} /> {t('common.browse')}
              </button>
            </div>
          </div>
        )}
        {found === null && <span className="dr-setting-sub">{t('ar.detecting')}</span>}
      </div>
      <div className="dr-setting dr-setting-col">
        <span className="dr-setting-text">
          <span>{t('ar.format')}</span>
          <span className="dr-setting-sub">
            {effective !== a.format ? t('ar.unsupported', { fmt: FORMATS.find(([f]) => f === a.format)?.[1] }) : t('ar.rightClick', { fmt: FORMATS.find(([f]) => f === effective)[1] })}
          </span>
        </span>
        <div className="dr-segment" style={{ gridTemplateColumns: `repeat(${shownFormats.length}, 1fr)` }} role="radiogroup" aria-label={t('ar.format')}>
          {shownFormats.map(([f, label]) => {
            const ok = formats.includes(f);
            return (
              <button
                key={f}
                role="radio"
                aria-checked={effective === f}
                data-on={effective === f || undefined}
                disabled={!ok}
                title={ok ? undefined : t('ar.fmtUnsupported')}
                onClick={() => ok && f !== a.format && save({ format: f })}
              >
                {label}
              </button>
            );
          })}
        </div>
        <span className="dr-setting-sub">{t('ar.extractList', { list: extractList })}</span>
      </div>
    </div>
  );
}

/**
 * Settings inside `app-drawer` (gear icon or tray → Settings): launcher
 * placement / triggers / autostart / catalog refresh, and the Smart Capsule
 * switches + custom actions. Every change is persisted by Rust immediately.
 */
/**
 * 迷你播放器 / Mini Player accordion body (v3.1-Polish 2): just two switches —
 * placement, size, docking and floating all happen on the player window itself
 * (those config fields stay persisted and backward-compatible).
 */
function PlayerSettings({ p, editConfig }) {
  const t = useT();
  const set = (patch) => editConfig('player_update_config', { patch });
  return (
    <>
      <Toggle label={t('set.plEnable')} sub={t('set.plEnableSub')} checked={p.enabled} onChange={(v) => set({ enabled: v })} />
      {p.enabled && <Toggle label={t('set.plContextMenu')} sub={t('set.plContextMenuSub')} checked={p.showInContextMenu !== false} onChange={(v) => set({ showInContextMenu: v })} />}
    </>
  );
}

/**
 * v4-Step 3 / v4.2-Step 1: the nine HKCU toggles (live state read from Windows):
 * a "File Explorer" group (led by `explorerToggle`, the double-click setting)
 * and the "Windows UI Hygiene" group + Restore defaults (resets all nine).
 */
function HygieneSettings({ hyg, setHyg, showToast, explorerToggle }) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const flip = async (key, enabled) => {
    setHyg((s) => s && { ...s, [key]: enabled });
    const r = await call('set_win_hygiene_toggle', { key, enabled });
    if (r.ok) setHyg(r.value);
    else {
      showToast(t('toast.hygieneFailed', { e: r.error }));
      const back = await call('get_win_hygiene_state');
      if (back.ok) setHyg(back.value);
    }
  };
  const reset = async () => {
    setBusy(true);
    const r = await call('reset_win_hygiene');
    setBusy(false);
    if (r.ok) {
      setHyg(r.value);
      showToast(t('toast.hygieneReset'));
    } else showToast(t('toast.hygieneFailed', { e: r.error }));
  };
  const toggles = (keys) =>
    keys.map((k) => <Toggle key={k} label={t(`hyg.${k}`)} sub={t(`hyg.${k}Sub`)} checked={!!hyg?.[k]} disabled={!hyg} onChange={(v) => flip(k, v)} />);
  return (
    <div data-hygiene>
      <div className="dr-subhead">{t('sub.explorer')}</div>
      <div data-explorer-hygiene>
        {explorerToggle}
        {toggles(EXPLORER_HYGIENE_KEYS)}
        <p className="dr-hint-line">{t('hyg.explorerNote')}</p>
      </div>
      <div className="dr-subhead">{t('sub.hygiene')}</div>
      {toggles(SHELL_HYGIENE_KEYS)}
      <p className="dr-hint-line">{t('hyg.note')}</p>
      <div className="dr-hyg-foot">
        <span className="dr-setting-sub">{t('hyg.resetSub')}</span>
        <button className="dr-btn" onClick={reset} disabled={busy || hygieneCount(hyg) === 0} data-hygiene-reset>
          <RotateCcw size={13} /> {t('hyg.reset')}
        </button>
      </div>
    </div>
  );
}

export default function SettingsView({ state, editConfig, setLanguage, setContextMenu, refresh, showToast, onBack }) {
  const t = useT();
  const c = state.config;
  const language = c.language || 'auto';
  const m = c.contextMenu;
  const [autoStart, setAutoStart] = useState(null);
  const [stats, setStats] = useState(state.catalogStats ?? null);
  const [scanning, setScanning] = useState(false);

  useEffect(() => {
    call('get_auto_start').then((r) => r.ok && setAutoStart(!!r.value));
  }, []);

  const toggleAutoStart = async (v) => {
    setAutoStart(v);
    const r = await call('set_auto_start', { enabled: v });
    if (r.ok) setAutoStart(!!r.value);
    else {
      setAutoStart(!v);
      showToast(r.error);
    }
  };
  const rescan = async () => {
    setScanning(true);
    const s = await refresh();
    setScanning(false);
    if (s) setStats(s);
  };

  const [open, setOpen] = useState(loadOpen);
  const toggle = (id) =>
    setOpen((prev) => {
      const next = prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id];
      try {
        localStorage.setItem(OPEN_KEY, JSON.stringify(next));
      } catch {
        /* storage unavailable: session-only */
      }
      return next;
    });
  const [found, setFound] = useState(null);
  const [hyg, setHyg] = useState(null);
  useEffect(() => {
    call('get_win_hygiene_state').then((r) => r.ok && setHyg(r.value));
  }, []);
  // Re-detect on language change too (Rust localizes the 内置引擎 / Custom names).
  useEffect(() => {
    call('get_archivers').then((r) => setFound(r.ok ? r.value : []));
  }, [t.lang]);

  const resolvedLang = t(state.lang === 'en-US' ? 'lang.en' : 'lang.zh');
  const entryMode = entryModeOf(c);
  const langSummary = language === 'auto' ? t('sum.auto', { lang: resolvedLang }) : resolvedLang;
  const summaries = {
    taskbar: taskbarSummary(entryMode, c.edge, taskbarModeOf(c), t),
    desktop: desktopSummary(!!c.hideDesktopIcons, hyg, t),
    player: playerSummary(c.player, t),
    ctx: ctxSummary(m, t),
    archive: archiveInfo(m.archive, found, t).summary,
    general: generalSummary(langSummary, !!autoStart, t),
  };
  const sec = (id, icon, title) => ({ id, icon, title, summary: summaries[id], open: open.includes(id), onToggle: toggle });

  return (
    <div className="dr-settings">
      <button className="dr-back" onClick={onBack}>
        <ArrowLeft size={14} /> {t('set.back')}
      </button>

      <SettingsSection {...sec('taskbar', PanelBottom, t('acc.taskbar'))} compact>
        <div className="dr-setting dr-setting-col" title={t('set.entryModeSub')}>
          <span className="dr-setting-text">
            <span>{t('set.entryMode')}</span>
            <span className="dr-setting-sub">{t('set.entryModeSub')}</span>
          </span>
          <div className="dr-segment" role="radiogroup" aria-label={t('set.entryMode')} data-entry-mode>
            {ENTRY_MODES.map((v) => (
              <button key={v} role="radio" aria-checked={entryMode === v} data-on={entryMode === v || undefined} onClick={() => entryMode !== v && editConfig('set_entry_mode', { mode: v })}>
                {t(`entry.${v}`)}
              </button>
            ))}
          </div>
        </div>
        {entryMode !== 'edge' && <TaskbarStyleRow c={c} editConfig={editConfig} />}
        {entryMode !== 'edge' && (
          // v4.1: one compact row — the seconds toggle only while the custom clock is on.
          <div className="dr-pair" data-clock>
            <Toggle label={t('set.customClock')} sub={t('set.customClockSub')} checked={c.taskbarBar?.customClock !== false} onChange={(v) => editConfig('set_clock_config', { customClock: v })} />
            {c.taskbarBar?.customClock !== false && (
              <Toggle label={t('set.clockSeconds')} sub={t('set.clockSecondsSub')} checked={!!c.taskbarBar?.clockShowSeconds} onChange={(v) => editConfig('set_clock_config', { showSeconds: v })} />
            )}
          </div>
        )}
        {entryMode !== 'edge' && c.taskbarBar?.customClock !== false && <HolidayRegionsRow c={c} editConfig={editConfig} />}
        {c.edgeTriggerEnabled && (
          <div className="dr-setting dr-setting-col" data-dock-edge title={t('set.edgeSub')}>
            <span className="dr-setting-text">
              <span>{t('set.edge')}</span>
              <span className="dr-setting-sub">{t('set.edgeSub')}</span>
            </span>
            <div className="dr-segment" role="radiogroup" aria-label={t('set.edge')}>
              {EDGES.map((v) => (
                <button key={v} role="radio" aria-checked={c.edge === v} data-on={c.edge === v || undefined} onClick={() => c.edge !== v && editConfig('set_drawer_edge', { edge: v })}>
                  {t(`edge.${v}`)}
                </button>
              ))}
            </div>
          </div>
        )}
        <Toggle label={t('set.doubleCtrl')} hint={t('set.doubleCtrlSub')} checked={c.doubleTapCtrlDrawer !== false} onChange={(v) => editConfig('set_drawer_triggers', { doubleTapCtrlDrawer: v })} />
        <LegacyScancodeBanner showToast={showToast} />
        <Toggle
          label={t('set.hotkey', { key: state.hotkey || 'Alt + Space' })}
          sub={c.hotkeyEnabled ? (state.hotkey ? t('set.hotkeyToggle') : t('set.hotkeyTaken')) : t('set.hotkeyOff')}
          checked={c.hotkeyEnabled}
          warn={c.hotkeyEnabled && !state.hotkey}
          onChange={(v) => editConfig('set_drawer_triggers', { hotkeyEnabled: v })}
        />
      </SettingsSection>

      <SettingsSection {...sec('desktop', Sparkles, t('acc.desktop'))}>
        <Toggle label={t('set.hideIcons')} sub={t('set.hideIconsSub')} checked={!!c.hideDesktopIcons} onChange={(v) => editConfig('set_desktop_icons_hidden', { hidden: v })} />
        <HygieneSettings
          hyg={hyg}
          setHyg={setHyg}
          showToast={showToast}
          explorerToggle={
            <>
              <Toggle
                label={t('set.explorerDoubleClickUp')}
                sub={t('set.explorerDoubleClickUpSub')}
                checked={c.explorerDoubleClickUp !== false}
                onChange={(v) => editConfig('set_explorer_double_click_up', { enabled: v })}
              />
              <Toggle label={t('set.quickLook')} sub={t('set.quickLookSub')} checked={c.quickLookEnabled !== false} onChange={(v) => editConfig('set_quick_look_enabled', { enabled: v })} />
            </>
          }
        />
      </SettingsSection>

      {c.player && (
        <SettingsSection {...sec('player', Music, t('acc.player'))}>
          <PlayerSettings p={c.player} editConfig={editConfig} />
        </SettingsSection>
      )}

      <SettingsSection {...sec('ctx', MousePointerClick, t('acc.ctx'))}>
        <Toggle label={t('set.ctxEnable')} sub={t('set.ctxEnableSub')} checked={m.enabled} onChange={(v) => setContextMenu({ enabled: v })} />
        {m.enabled && (
          <>
            <Toggle label={t('set.explorer')} sub={t('set.explorerSub')} checked={m.interceptExplorer} onChange={(v) => setContextMenu({ interceptExplorerRclick: v })} />
            <div className="dr-checklist">
              <div className="dr-checklist-title">{t('set.builtins')}</div>
              {BUILT_INS.map(([k, key]) => (
                <label key={k} className="dr-check-row" title={t(`${key}Sub`)}>
                  <input type="checkbox" checked={m[k]} onChange={(e) => setContextMenu({ [k]: e.target.checked })} />
                  <span>{t(key)}</span>
                  <em>{t(`${key}Sub`)}</em>
                </label>
              ))}
              <label className="dr-check-row">
                <input type="checkbox" checked={m.revealJobOutput} onChange={(e) => setContextMenu({ revealJobOutput: e.target.checked })} />
                <span>{t('set.reveal')}</span>
                <em>{t('set.revealSub')}</em>
              </label>
            </div>
            <p className="dr-hint-line">{t('set.shiftHint')}</p>
            <div className="dr-subhead">{t('sub.custom')}</div>
            <CustomActions actions={m.customActions} editConfig={editConfig} showToast={showToast} />
          </>
        )}
      </SettingsSection>

      <SettingsSection {...sec('archive', Archive, t('acc.archive'))}>
        <ArchiveSettings archive={m.archive} found={found} editConfig={editConfig} showToast={showToast} />
      </SettingsSection>

      <SettingsSection {...sec('general', SlidersHorizontal, t('acc.general'))}>
        <div className="dr-setting dr-setting-col">
          <span className="dr-setting-text">
            <span>{t('set.language')}</span>
            <span className="dr-setting-sub">{t('set.languageSub')}</span>
          </span>
          <div className="dr-segment" role="radiogroup" aria-label={t('set.language')} data-lang-switch>
            {LANGUAGES.map(([v, key]) => (
              <button key={v} role="radio" aria-checked={language === v} data-on={language === v || undefined} onClick={() => language !== v && setLanguage(v)}>
                {t(key)}
              </button>
            ))}
          </div>
        </div>
        <Toggle label={t('set.autostart')} sub={t('set.autostartSub')} checked={!!autoStart} onChange={toggleAutoStart} />
        <div className="dr-setting">
          <span className="dr-setting-text">
            <span>{t('set.refresh')}</span>
            <span className="dr-setting-sub">
              {stats ? `${t('set.stats', stats)}${stats.shell ? t('set.statsShell', { n: stats.shell }) : ''}` : t('set.appsN', { n: state.apps.length })}
            </span>
          </span>
          <button className="dr-btn" onClick={rescan} disabled={scanning}>
            <RefreshCw size={13} className={scanning ? 'dr-spin' : undefined} /> {t(scanning ? 'set.scanning' : 'set.rescan')}
          </button>
        </div>
      </SettingsSection>
      <div className="dr-settings-foot">{t('set.foot')}</div>
    </div>
  );
}
