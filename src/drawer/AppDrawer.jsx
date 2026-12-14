import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ChevronRight, FolderPlus, Pin, PinOff, Plus, RefreshCw, Search, Settings, X } from 'lucide-react';
import './drawer.css';
import AddAppsModal from './AddAppsModal.jsx';
import AddSystemToolModal from './AddSystemToolModal.jsx';
import AppGrid from './AppGrid.jsx';
import CategoryRail from './CategoryRail.jsx';
import DrawerFooter from './DrawerFooter.jsx';
import ResourceGrid, { SearchResults } from './ResourceGrid.jsx';
import SettingsView from './SettingsView.jsx';
import SubGroupSection, { InlineName, UngroupedHeader } from './SubGroupSection.jsx';
import { createTranslator } from '../i18n/index.js';
import { attachDoubleCtrlTrigger } from '../shared/doubleCtrlTrigger.js';
import {
  ALL_APPS_SORTS, ALL_ID, FILES_ID, FOLDERS_ID, PINNED_ID, SYS_ID, UNGROUPED, appsForCategory, groupOf, sortAllApps, categoryName, gridColumns, moveFocus, partitionView, resourceMenu, subgroupScope, tileMenu, unifiedSearch, viewAfterDrop, enterTarget, powerStep,
} from './drawerLogic.js';
import { IS_TAURI, TContext, call, useDrawerState, useT } from './useDrawerState.js';

const EASE = 'cubic-bezier(0.16, 1, 0.3, 1)';
const reducedMotion = () => typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
// v3.2: `Bottom` = popped up from the taskbar bar.
const ENTER_FROM = { Left: 'translateX(-14px)', Right: 'translateX(14px)', Top: 'translateY(-14px)', Bottom: 'translateY(12px)' };

/**
 * Pointer "reveal" highlight: one rAF-throttled listener writes `--mx` / `--my`
 * on the hovered tile / card / rail item — no React re-render per move.
 */
function useReveal(ref) {
  useEffect(() => {
    const root = ref.current;
    if (!root) return undefined;
    let frame = 0;
    let last = null;
    const move = (e) => {
      last = e;
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        const el = last?.target?.closest?.('.dr-reveal, .dr-tile, .dr-cat');
        if (!el) return;
        const r = el.getBoundingClientRect();
        el.style.setProperty('--mx', `${last.clientX - r.left}px`);
        el.style.setProperty('--my', `${last.clientY - r.top}px`);
      });
    };
    root.addEventListener('pointermove', move, { passive: true });
    return () => {
      root.removeEventListener('pointermove', move);
      cancelAnimationFrame(frame);
    };
  }, [ref]);
}

/** Floating context menu, clamped inside the drawer. */
function Menu({ menu, onPick, onClose }) {
  const t = useT();
  const ref = useRef(null);
  const [pos, setPos] = useState({ left: menu.x, top: menu.y });
  const [sub, setSub] = useState(null);
  useLayoutEffect(() => {
    const r = ref.current.getBoundingClientRect();
    setPos({ left: Math.max(6, Math.min(menu.x, window.innerWidth - r.width - 6)), top: Math.max(6, Math.min(menu.y, window.innerHeight - r.height - 6)) });
  }, [menu]);
  useEffect(() => {
    const down = (e) => !ref.current?.contains(e.target) && onClose();
    window.addEventListener('pointerdown', down, true);
    return () => window.removeEventListener('pointerdown', down, true);
  }, [onClose]);
  const subLeft = pos.left + 196 + 150 > window.innerWidth;
  return (
    <div ref={ref} className="dr-menu" style={pos} role="menu" onContextMenu={(e) => e.preventDefault()}>
      {menu.items.map((it, i) =>
        it.sep ? (
          <div key={`s${i}`} className="dr-menu-sep" />
        ) : (
          <div key={it.id} className="dr-menu-wrap" onPointerEnter={() => setSub(it.submenu ? it.id : null)}>
            <button
              className="dr-menu-item"
              role="menuitem"
              data-danger={it.danger || undefined}
              disabled={it.disabled}
              onClick={() => (it.submenu ? setSub(it.id) : onPick(it))}
            >
              <span>{it.label}</span>
              {it.submenu && <ChevronRight size={13} />}
            </button>
            {it.submenu && sub === it.id && !it.disabled && (
              <div className="dr-menu dr-submenu" data-left={subLeft || undefined} role="menu">
                {it.submenu.map((c) => (
                  <button key={c.id} className="dr-menu-item" role="menuitem" disabled={c.has} onClick={() => onPick(it, c)}>
                    <span>{c.name}</span>
                    {c.has && <span className="dr-menu-hint">{t('menu.already')}</span>}
                  </button>
                ))}
              </div>
            )}
          </div>
        ),
      )}
    </div>
  );
}

/** `app-drawer` root: the Resource Drawer (apps, pinned folders / files, system tools). */
export default function AppDrawer() {
  const { state, openCount, toast, showToast, editConfig, editResources, setLanguage, setView, setPinnedOpen, setContextMenu, refresh, dragOver, dropped, patchConfig } = useDrawerState();
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(null);
  const [focus, setFocus] = useState(-1);
  const [menu, setMenu] = useState(null);
  const [adding, setAdding] = useState(null); // null | { sg: subgroup id | null, name }
  const [toolEdit, setToolEdit] = useState(null); // null | { tool: custom tool | null, sg: '' | subgroup id }
  const [newGroup, setNewGroup] = useState(false);
  const [editingCat, setEditingCat] = useState(null);
  const [power, setPower] = useState(null); // v4-Step 2 footer popover: null | { confirm }
  const search = useRef(null);
  const rootRef = useRef(null);
  const panelRef = useRef(null);
  const mainRef = useRef(null);
  useReveal(rootRef);

  const t = useMemo(() => createTranslator(state?.lang), [state?.lang]);
  const apps = state?.apps ?? [];
  const folders = state?.folders ?? [];
  const files = state?.files ?? [];
  const config = state?.config;
  const edge = config?.edge ?? 'Left';
  const settings = state?.view === 'settings';

  // v3.3: this session's pick, else the remembered category (`lastCategory`),
  // else ★ 常用 / Favorites (first run, or the remembered one was deleted).
  const validIds = useMemo(() => new Set([PINNED_ID, ALL_ID, SYS_ID, FOLDERS_ID, FILES_ID, ...(config?.categories ?? []).map((c) => c.id)]), [config]);
  const current = active && validIds.has(active) ? active : config?.lastCategory && validIds.has(config.lastCategory) ? config.lastCategory : PINNED_ID;
  useEffect(() => {
    if (state) call('set_drawer_active_category', { id: current });
  }, [current, state != null]); // eslint-disable-line react-hooks/exhaustive-deps

  const searching = query.trim().length > 0;
  const resKind = current === FOLDERS_ID ? 'folder' : current === FILES_ID ? 'file' : null;
  const results = useMemo(() => (searching ? unifiedSearch(apps, folders, files, query) : []), [searching, apps, folders, files, query]);
  const allSort = config?.allAppsSort ?? 'name_asc';
  const shown = useMemo(() => {
    if (searching || resKind || !config) return [];
    const list = appsForCategory(apps, config, current);
    return current === ALL_ID ? sortAllApps(list, allSort, new Set(apps.filter((a) => a.running).map((a) => a.id)), t.lang) : list;
  }, [searching, resKind, apps, config, current, allSort, t]);
  const resItems = resKind === 'folder' ? folders : resKind === 'file' ? files : [];
  const reorderable = !searching && !resKind && current !== ALL_ID && current !== SYS_ID;
  const cols = searching ? 1 : resKind ? 2 : gridColumns(edge);
  // Sub-groups (user categories, 常用文件夹, 常用文件): zero sub-groups = the flat grid.
  const scope = !searching && !settings ? subgroupScope(config, current) : null;
  const view = useMemo(() => (scope ? partitionView(current, config, { apps, folders, files }) : null), [scope, current, config, apps, folders, files]);
  const grouped = !!view && view.groups.length > 0;
  // Keyboard order: ungrouped, then every expanded sub-group.
  const navItems = useMemo(() => {
    if (searching) return results;
    if (grouped) return [...view.ungrouped, ...view.groups.filter((g) => !g.collapsed).flatMap((g) => g.items)];
    return resKind ? resItems : shown;
  }, [searching, results, grouped, view, resKind, resItems, shown]);
  const navCount = navItems.length;
  const viewKey = settings ? 'settings' : searching ? 'search' : current;

  useEffect(() => {
    document.documentElement.lang = t.lang;
    document.title = t('drawer.title');
  }, [t]);

  // Every open / close: fresh search, menus closed, search focused.
  useEffect(() => {
    setQuery('');
    setMenu(null);
    setAdding(null);
    setToolEdit(null);
    setNewGroup(false);
    setEditingCat(null);
    setPower(null);
    setFocus(-1);
    // v4-Step 2: Start-menu-grade — type right away (twice: the window may
    // only become visible / focusable a frame after the payload rendered).
    requestAnimationFrame(() => {
      search.current?.focus();
      requestAnimationFrame(() => search.current?.focus());
    });
  }, [openCount]);
  useEffect(() => {
    document.documentElement.classList.toggle('acrylic', !!state?.acrylic);
    document.documentElement.dataset.edge = edge;
  }, [state?.acrylic, edge]);

  // 180 ms edge-directional entrance per open; ends at `transform: none` (no fill, no will-change).
  useLayoutEffect(() => {
    const el = panelRef.current;
    if (!el || !openCount || reducedMotion()) return;
    const from = state?.enterFrom || edge;
    el.animate([{ opacity: 0, transform: ENTER_FROM[from] || ENTER_FROM.Left }, { opacity: 1, transform: 'none' }], { duration: 180, easing: EASE });
  }, [openCount]); // eslint-disable-line react-hooks/exhaustive-deps
  // 120 ms fade when switching category / opening settings / starting a search.
  const firstView = useRef(true);
  useLayoutEffect(() => {
    if (firstView.current) {
      firstView.current = false;
      return;
    }
    if (!mainRef.current || reducedMotion()) return;
    mainRef.current.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 120, easing: 'ease-out' });
  }, [viewKey]);

  const launch = useCallback(
    async (app, { newInstance = false, asAdmin = false } = {}) => {
      const r = await call('launch_drawer_app', { id: app.id, newInstance, asAdmin });
      if (!r.ok) showToast(r.error);
      else if (!IS_TAURI) showToast(t(r.value === 'switched' ? 'toast.switched' : 'toast.launched', { name: app.name }));
    },
    [showToast, t],
  );
  const resCall = useCallback(
    async (cmd, kind, r, extra = {}) => {
      const res = await call(cmd, { kind, id: r.id, ...extra });
      if (!res.ok) showToast(res.error);
      else if (typeof res.value === 'string') showToast(res.value);
      return res;
    },
    [showToast],
  );
  const openRes = useCallback((kind, r) => resCall('open_pinned_resource', kind, r), [resCall]);
  const openResult = useCallback(
    ({ type, item }, opts) => (type === 'folder' || type === 'file' ? openRes(type, item) : launch(item, opts)),
    [openRes, launch],
  );

  const select = useCallback((id) => {
    setActive(id);
    patchConfig({ lastCategory: id }); // optimistic; Rust persists via set_drawer_active_category
    setQuery('');
    setFocus(-1);
    setNewGroup(false);
    setView(null);
  }, [setView, patchConfig]);

  // Dropped only folders / only files while elsewhere → show where they landed.
  useEffect(() => {
    if (!dropped) return;
    const target = viewAfterDrop(current, dropped);
    if (target) select(target);
  }, [dropped]); // eslint-disable-line react-hooks/exhaustive-deps

  const onTileMenu = useCallback(
    (e, app) => setMenu({ x: e.clientX, y: e.clientY, app, items: tileMenu(app, config, searching ? ALL_ID : current, t) }),
    [config, current, searching, t],
  );
  const onResMenu = useCallback((e, kind, r) => setMenu({ x: e.clientX, y: e.clientY, res: r, kind, items: resourceMenu(r, kind, t, { config }) }), [t, config]);
  /** Context menu "移动到子分组 ▸": `sub.id` is a sub-group id or UNGROUPED. */
  const moveTo = useCallback(
    async (scopeId, item, sub) => {
      const out = sub.id === UNGROUPED;
      const r = await editConfig('move_item_to_subgroup', { scope: scopeId, itemId: item.id, subgroupId: out ? null : sub.id });
      if (r.ok) showToast(t(out ? 'sg.movedOut' : 'sg.moved', { name: item.name, group: sub.name }));
    },
    [editConfig, showToast, t],
  );
  const onResultMenu = useCallback(
    (e, { type, item }) => (type === 'folder' || type === 'file' ? onResMenu(e, type, item) : onTileMenu(e, item)),
    [onResMenu, onTileMenu],
  );
  const onCatMenu = useCallback(
    (e, cat) => setMenu({ x: e.clientX, y: e.clientY, cat, items: [{ id: 'rename', label: t('cat.rename') }, { sep: true }, { id: 'deleteCat', label: t('cat.delete'), danger: true }] }),
    [t],
  );

  const pick = useCallback(
    async (item, sub) => {
      const m = menu;
      setMenu(null);
      if (!m) return;
      if (m.cat) {
        if (item.id === 'rename') setEditingCat(m.cat.id);
        if (item.id === 'deleteCat') {
          const r = await editConfig('delete_category', { id: m.cat.id });
          if (r.ok) showToast(t('toast.catDeleted', { name: m.cat.name }));
        }
        return;
      }
      if (m.res) {
        const r = m.res;
        switch (item.id) {
          case 'open':
            return openRes(m.kind, r);
          case 'terminal':
            return resCall('open_resource_in_terminal', m.kind, r);
          case 'vscode':
            return resCall('open_resource_in_vscode', m.kind, r);
          case 'reveal':
            return resCall('reveal_pinned_resource', m.kind, r);
          case 'copyPath':
          case 'copyUnix':
            return resCall('copy_resource_path', m.kind, r, { unix: item.id === 'copyUnix' });
          case 'moveTo':
            return sub ? moveTo(m.kind === 'folder' ? 'folders' : 'files', r, sub) : undefined;
          case 'unpin': {
            const res = await editResources('remove_pinned_resource', { kind: m.kind, id: r.id });
            if (res.ok) showToast(t('res.unpinned', { name: r.name }));
            return undefined;
          }
          default:
            return undefined;
        }
      }
      const a = m.app;
      switch (item.id) {
        case 'open':
          return launch(a);
        case 'newInstance':
          return launch(a, { newInstance: true });
        case 'admin':
          return launch(a, { asAdmin: true });
        case 'pin':
          return editConfig('set_app_pinned', { id: a.id, pinned: !(config.pinnedAppIds || []).includes(a.id) });
        case 'taskbarPin': {
          const on = !item.pinned;
          const r = await editConfig('set_taskbar_pinned', { appId: a.id, pinned: on });
          if (r.ok) showToast(t(on ? 'toast.taskbarPinned' : 'toast.taskbarUnpinned', { name: a.name }));
          return undefined;
        }
        case 'addTo':
          if (sub) {
            const r = await editConfig('add_apps_to_category', { categoryId: sub.id, appIds: [a.id] });
            if (r.ok) showToast(t('toast.addedTo', { name: sub.name }));
          }
          return undefined;
        case 'moveTo':
          return sub ? moveTo(current, a, sub) : undefined;
        case 'remove':
          return editConfig('remove_app_from_category', { categoryId: current, appId: a.id });
        case 'removeAll': {
          // Reference only: a scanned app is hidden (↻ restores it), a user-added one is dropped.
          const custom = a.kind === 'custom';
          const r = await editResources('remove_app_from_all', { id: a.id });
          if (r.ok) showToast(t(custom ? 'toast.removedCustom' : 'toast.removedHidden', { name: a.name }));
          return undefined;
        }
        case 'editTool': {
          const tool = (config.customSystemTools || []).find((x) => x.id === a.id);
          if (tool) setToolEdit({ tool, sg: groupOf(config, SYS_ID, a.id) ?? '' });
          return undefined;
        }
        case 'deleteTool': {
          const r = await editResources('delete_custom_system_tool', { id: a.id });
          if (r.ok) showToast(t('sys.deleted', { name: a.name }));
          return undefined;
        }
        case 'reveal': {
          const r = await call('reveal_drawer_app', { id: a.id });
          if (!r.ok) showToast(r.error);
          return undefined;
        }
        default:
          return undefined;
      }
    },
    [menu, config, current, editConfig, editResources, launch, moveTo, openRes, resCall, showToast, t, setToolEdit],
  );

  // v4.2-Step 2: double-tap Left Ctrl while the drawer has focus closes it
  // (observe only — Ctrl+C / V stay native; Rust debounces with the hook).
  const doubleCtrlOn = useRef(true);
  doubleCtrlOn.current = config?.doubleTapCtrlDrawer !== false;
  useEffect(() => attachDoubleCtrlTrigger(call, () => doubleCtrlOn.current), []);

  // Keyboard: arrows move over the grid / results (also from the search box),
  // Enter opens (search: the top match; Shift = new instance), typing jumps to
  // search, Esc unwinds.
  useEffect(() => {
    const key = (e) => {
      if (adding || editingCat || toolEdit) return;
      const inSearch = e.target === search.current;
      const inOtherInput = !inSearch && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName);
      if (e.key === 'Escape' && inOtherInput) {
        e.target.blur(); // leave the field first (Settings forms)
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        if (power) setPower(null);
        else if (menu) setMenu(null);
        else if (query) setQuery('');
        else if (settings) setView(null);
        else call('dismiss_drawer');
        return;
      }
      if (settings || inOtherInput || menu) return;
      if ((e.ctrlKey && e.key.toLowerCase() === 'f') || (e.key === '/' && !inSearch)) {
        e.preventDefault();
        search.current?.focus();
        return;
      }
      if (['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
        if (inSearch && ['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key) && query) return; // caret moves
        e.preventDefault();
        setFocus((f) => (f < 0 ? (navCount ? 0 : -1) : moveFocus(f, e.key, navCount, cols)));
        return;
      }
      if (e.key === 'Enter') {
        if (power) return; // the popover's focused button handles it
        const hit = enterTarget({ searching, resKind, focus, inSearch, results, navItems });
        if (!hit) return;
        e.preventDefault();
        if (hit.kind === 'result') openResult(hit.item, { newInstance: e.shiftKey });
        else if (hit.kind === 'resource') openRes(resKind, hit.item);
        else launch(hit.item, { newInstance: e.shiftKey });
        return;
      }
      if (!inSearch && e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey) {
        search.current?.focus(); // the character lands in the search box
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [adding, editingCat, toolEdit, menu, power, query, settings, searching, results, resKind, navItems, focus, navCount, cols, launch, openRes, openResult, setView]);

  // v4-Step 2 footer: power popover (Restart / Shut down confirmed twice).
  const onPowerItem = useCallback(
    async (id) => {
      const step = powerStep(power?.confirm ?? null, id);
      if (!step.fire) {
        setPower({ confirm: step.confirm });
        return;
      }
      setPower(null);
      const r = await call('system_power_action', { action: step.fire });
      if (!r.ok) showToast(r.error);
    },
    [power, showToast],
  );
  const onWinSettings = useCallback(async () => {
    const r = await call('open_windows_settings');
    if (!r.ok) showToast(r.error);
  }, [showToast]);

  if (!state || !config) return <div className="dr-root" data-loading />;

  const userCat = config.categories.find((c) => c.id === current);
  const catName =
    current === PINNED_ID ? t('rail.favorites') : current === SYS_ID ? t('rail.sysTools') : current === FOLDERS_ID ? t('rail.folders') : current === FILES_ID ? t('rail.files') : userCat ? categoryName(userCat, t) : t('rail.allApps');
  const title = searching
    ? t('main.results', { n: results.length })
    : current === ALL_ID
      ? t('main.allApps', { n: shown.length })
      : resKind
        ? t('main.count', { name: catName, n: resItems.length })
        : catName;
  const pickCmd = resKind === 'folder' ? 'pick_and_pin_folder' : 'pick_and_pin_file';
  const sysView = current === SYS_ID && !searching;
  const addLabel = t(resKind === 'folder' ? 'res.addFolder' : resKind === 'file' ? 'res.addFile' : sysView ? 'sys.addTool' : 'tile.addApp');
  const addInto = (g) =>
    resKind ? editResources(pickCmd, g ? { subgroupId: g.id } : {}) : sysView ? setToolEdit({ tool: null, sg: g?.id ?? '' }) : setAdding({ sg: g?.id ?? null, name: g?.name });
  const saveTool = async ({ id, name, target, args, keywords, subgroupId }) => {
    const r = await editResources('upsert_custom_system_tool', { id, name, target, args, keywords, subgroupId });
    if (r.ok) showToast(t(id ? 'sys.saved' : 'sys.added', { name }));
    return r.ok;
  };
  const setSort = (sort) => {
    patchConfig({ allAppsSort: sort }); // optimistic
    editResources('set_all_apps_sort', { sort });
  };
  const createGroup = async (name) => {
    setNewGroup(false);
    const r = await editConfig('create_subgroup', { scope, name });
    if (r.ok) showToast(t('sg.created', { name }));
  };
  // One grid per section; focus indices are global over the visible sections.
  const renderGroups = () => {
    let offset = 0;
    const grid = (items, sgId, open = true) => {
      const off = offset;
      if (open) offset += items.length;
      const f = open && focus >= off && focus < off + items.length ? focus - off : -1;
      const onReorder = async (from, to) => {
        const r = await editConfig('reorder_subgroup_items', { scope, subgroupId: sgId, from, to });
        // Ungrouped folders / files reorder the pinned list itself: re-read the resolved entries.
        if (r.ok && resKind && !sgId) editResources('get_drawer_state');
      };
      const common = { focus: f, setFocus: (i) => setFocus(i + off), onReorder };
      return resKind ? (
        <ResourceGrid
          {...common}
          kind={resKind}
          items={items}
          onOpen={(r) => openRes(resKind, r)}
          onMenu={(e, r) => onResMenu(e, resKind, r)}
          onTerminal={(r) => resCall('open_resource_in_terminal', resKind, r)}
          onCopy={(r) => resCall('copy_resource_path', resKind, r, { unix: false })}
          onAdd={null}
          emptyText={null}
        />
      ) : (
        // Ungrouped 系统工具 keep the curated order; inside a group they reorder.
        <AppGrid {...common} apps={items} cols={cols} reorderable={!sysView || !!sgId} onLaunch={launch} onContextMenu={onTileMenu} onAdd={null} emptyText={null} />
      );
    };
    return (
      <>
        {view.ungrouped.length > 0 && (
          <div className="dr-sg-ungrouped">
            <UngroupedHeader count={view.ungrouped.length} onAdd={() => addInto(null)} addLabel={addLabel} />
            {grid(view.ungrouped, null)}
          </div>
        )}
        {view.groups.map((g, gi) => (
          <SubGroupSection
            key={g.id}
            group={g}
            count={g.items.length}
            canUp={gi > 0}
            canDown={gi < view.groups.length - 1}
            addTitle={t('sg.addInto', { what: addLabel, name: g.name })}
            onToggle={() => editConfig('update_subgroup', { scope, subgroupId: g.id, collapsed: !g.collapsed })}
            onRename={(name) => editConfig('update_subgroup', { scope, subgroupId: g.id, name })}
            onMove={(d) => editConfig('reorder_subgroups', { scope, from: gi, to: gi + d })}
            onAdd={() => addInto(g)}
            onDelete={async () => {
              const r = await editConfig('delete_subgroup', { scope, subgroupId: g.id });
              if (r.ok) showToast(t('sg.deleted', { name: g.name }));
            }}
          >
            {grid(g.items, g.id, !g.collapsed)}
          </SubGroupSection>
        ))}
      </>
    );
  };
  const emptyText = state.scanning
    ? t('empty.scanning')
    : current === PINNED_ID
      ? t('empty.pinned')
      : current === ALL_ID
        ? t('empty.all')
        : t('empty.cat');

  return (
    <TContext.Provider value={t}>
      <div ref={rootRef} className="dr-root" aria-label={t('drawer.title')} onContextMenu={(e) => e.preventDefault()}>
        <div ref={panelRef} className="dr-panel">
          <header className="dr-head">
            <label className="dr-search">
              <Search size={15} />
              <input
                ref={search}
                value={query}
                placeholder={t('search.placeholder')}
                aria-label={t('search.placeholder')}
                spellCheck={false}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setFocus(-1);
                  if (settings) setView(null);
                }}
              />
              {query && (
                <button className="dr-clear" onClick={() => setQuery('')} title={t('common.clear')} tabIndex={-1}>
                  <X size={13} />
                </button>
              )}
            </label>
            <button className="dr-icon-btn pin-btn" data-on={state.pinnedOpen || undefined} aria-pressed={state.pinnedOpen} title={t(state.pinnedOpen ? 'head.unpin' : 'head.pin')} onClick={() => setPinnedOpen(!state.pinnedOpen)}>
              {state.pinnedOpen ? <Pin size={15} /> : <PinOff size={15} />}
            </button>
            <button className="dr-icon-btn" data-spin={state.scanning || undefined} title={t('head.refresh')} onClick={refresh}>
              <RefreshCw size={15} />
            </button>
            <button className="dr-icon-btn" data-on={settings || undefined} title={t('head.settings')} onClick={() => setView(settings ? null : 'settings')}>
              <Settings size={15} />
            </button>
          </header>

          <div className="dr-body">
            <CategoryRail
              apps={apps}
              config={config}
              resources={{ folders, files }}
              active={searching || settings ? null : current}
              onSelect={select}
              editConfig={editConfig}
              onContextMenu={onCatMenu}
              editing={editingCat}
              setEditing={setEditingCat}
            />
            <main className="dr-main" ref={mainRef}>
              {settings ? (
                <SettingsView
                  state={state}
                  editConfig={editConfig}
                  setLanguage={setLanguage}
                  setContextMenu={setContextMenu}
                  refresh={refresh}
                  showToast={showToast}
                  onBack={() => setView(null)}
                />
              ) : (
                <>
                  <div className="dr-main-title">
                    <span>{title}</span>
                    {!searching && state.hotkey && <span className="dr-hint">{state.hotkey}</span>}
                    {current === ALL_ID && !searching && (
                      <select className="dr-sort" value={allSort} aria-label={t('sort.label')} title={t('sort.label')} onChange={(e) => setSort(e.target.value)}>
                        {ALL_APPS_SORTS.map((m) => (
                          <option key={m} value={m}>
                            {t(`sort.${m}`)}
                          </option>
                        ))}
                      </select>
                    )}
                    {scope && (
                      <button className="dr-newgroup" onClick={() => setNewGroup(true)} title={t('sg.newTip')}>
                        <FolderPlus size={13} /> {t('sg.new')}
                      </button>
                    )}
                    {sysView && (
                      <button className="dr-newgroup" onClick={() => addInto(null)} title={t('sys.addTitle')}>
                        <Plus size={13} /> {t('sys.addTool')}
                      </button>
                    )}
                  </div>
                  {scope && newGroup && (
                    <div className="dr-sg-new">
                      <FolderPlus size={14} />
                      <InlineName placeholder={t('sg.namePh')} onCancel={() => setNewGroup(false)} onDone={createGroup} />
                    </div>
                  )}
                  <div className="dr-scroll">
                    {searching ? (
                      <SearchResults results={results} focus={focus} setFocus={setFocus} onOpen={openResult} onMenu={onResultMenu} emptyText={t('empty.search')} />
                    ) : grouped ? (
                      renderGroups()
                    ) : resKind ? (
                      <ResourceGrid
                        kind={resKind}
                        items={resItems}
                        focus={focus}
                        setFocus={setFocus}
                        onOpen={(r) => openRes(resKind, r)}
                        onMenu={(e, r) => onResMenu(e, resKind, r)}
                        onTerminal={(r) => resCall('open_resource_in_terminal', resKind, r)}
                        onCopy={(r) => resCall('copy_resource_path', resKind, r, { unix: false })}
                        onAdd={() => addInto(null)}
                        onReorder={(from, to) => editResources('reorder_pinned_resources', { kind: resKind, from, to })}
                      />
                    ) : (
                      <AppGrid
                        apps={shown}
                        cols={cols}
                        focus={focus}
                        setFocus={setFocus}
                        reorderable={reorderable}
                        onReorder={(from, to) => editConfig('reorder_category_apps', { categoryId: current, from, to })}
                        onLaunch={launch}
                        onContextMenu={onTileMenu}
                        onAdd={current !== ALL_ID ? () => addInto(null) : null}
                        addLabel={addLabel}
                        emptyText={emptyText}
                      />
                    )}
                  </div>
                </>
              )}
            </main>
          </div>
          {!settings && <DrawerFooter power={power} setPower={setPower} onPowerItem={onPowerItem} onWinSettings={onWinSettings} />}
        </div>

        {menu && <Menu menu={menu} onPick={pick} onClose={() => setMenu(null)} />}
        {adding && (
          <AddAppsModal
            apps={apps}
            // Into a sub-group: anything not already in it (category members move there).
            existing={adding.sg ? (view?.groups.find((g) => g.id === adding.sg)?.itemIds ?? []) : appsForCategory(apps, config, current).map((a) => a.id)}
            title={t('modal.addTo', { name: adding.sg ? adding.name : catName })}
            onClose={() => setAdding(null)}
            onAdd={async (ids) => {
              const target = adding.sg ? adding.name : catName;
              const sg = adding.sg;
              setAdding(null);
              const r = await editConfig('add_apps_to_category', { categoryId: current, appIds: ids, subgroupId: sg });
              if (r.ok) showToast(ids.length === 1 ? t('toast.addedOne', { app: apps.find((a) => a.id === ids[0])?.name ?? t('common.app'), cat: target }) : t('toast.addedMany', { n: ids.length, cat: target }));
            }}
          />
        )}
        {toolEdit && (
          <AddSystemToolModal tool={toolEdit.tool} groups={config.systemToolGroups || []} subgroupId={toolEdit.sg} onSave={saveTool} onClose={() => setToolEdit(null)} />
        )}
        {dragOver && (
          <div className="dr-dropzone" role="status" aria-live="polite">
            <span className="dr-dropzone-hint">
              <FolderPlus size={16} /> {t('drop.hint')}
            </span>
          </div>
        )}
        {toast && (
          <div key={toast.n} className="dr-toast" role="status">
            {toast.msg}
          </div>
        )}
      </div>
    </TContext.Provider>
  );
}
