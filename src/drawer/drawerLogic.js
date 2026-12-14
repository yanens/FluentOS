// Pure app-drawer model: fuzzy search, category views, grid navigation and
// reordering. No DOM / React here, so it runs under plain `node --test`.

import { createTranslator } from '../i18n/index.js';

export const PINNED_ID = 'pinned';
export const ALL_ID = 'all';
/** Resource Drawer views: pinned folders / pinned files. */
export const FOLDERS_ID = 'res-folders';
export const FILES_ID = 'res-files';
const zhT = createTranslator('zh-CN');
/** Virtual category: built-in Windows 系统工具 (apps with `kind: 'system'`). */
export const SYS_ID = 'sys-tools';
const isSystem = (a) => a.kind === 'system';
/** `ms-settings:` pages: no elevation, no file location. */
const isSettingsUri = (a) => /^ms-settings:/i.test(a.exePath || '');

/** Category icon choices (lucide kebab names; mapped to components in CategoryRail). */
export const CATEGORY_ICONS = [
  'folder', 'code', 'gamepad-2', 'palette', 'message-circle', 'wrench', 'briefcase', 'globe',
  'music', 'film', 'camera', 'book-open', 'terminal', 'database', 'cpu', 'heart', 'zap', 'box',
];

const norm = (s) => (s || '').toLowerCase().normalize('NFKC');
const isWordStart = (name, i) => i === 0 || /[\s\-_.()[\]]/.test(name[i - 1]) || (/[a-z]/.test(name[i - 1]) && /[A-Z]/.test(name[i]));

/**
 * Fuzzy score of `query` against `name` (higher is better), or null when it
 * does not match. Tiers: exact > prefix > word-start initials / word prefix >
 * substring > in-order subsequence (with gap penalty).
 */
export function fuzzyScore(name, query) {
  const q = norm(query).trim();
  if (!q) return 0;
  const raw = name || '';
  const n = norm(raw);
  if (n === q) return 1000;
  if (n.startsWith(q)) return 900 - Math.min(n.length - q.length, 100) / 10;
  // Every query word is a prefix of some name word ("vis code" → "Visual Studio Code").
  const words = n.split(/[\s\-_.()[\]]+/).filter(Boolean);
  const qWords = q.split(/\s+/).filter(Boolean);
  if (qWords.length > 1 && qWords.every((w) => words.some((nw) => nw.startsWith(w)))) return 800;
  if (words.some((w) => w.startsWith(q))) return 780;
  // Initials ("vsc" → Visual Studio Code, "ps" → Photoshop's "P"hoto"S"hop via camel).
  const initials = [...raw].filter((_, i) => isWordStart(raw, i) && /\S/.test(raw[i])).join('').toLowerCase();
  if (q.length >= 2 && initials.startsWith(q.replace(/\s+/g, ''))) return 760;
  const at = n.indexOf(q);
  if (at >= 0) return 600 - Math.min(at, 50);
  // Subsequence.
  const compact = q.replace(/\s+/g, '');
  let i = 0;
  let gaps = 0;
  let last = -1;
  for (let j = 0; j < n.length && i < compact.length; j += 1) {
    if (n[j] === compact[i]) {
      if (last >= 0) gaps += j - last - 1;
      last = j;
      i += 1;
    }
  }
  if (i < compact.length) return null;
  return Math.max(1, 400 - gaps * 8);
}

/** Score against command aliases (`regedit`, `pwsh`, pinyin initials): exact or prefix only. */
export function keywordScore(keywords, query) {
  const q = norm(query).trim();
  if (!q || !keywords?.length) return null;
  let best = null;
  for (const k of keywords) {
    const n = norm(k);
    const s = n === q ? 950 : q.length >= 2 && n.startsWith(q) ? 870 - Math.min(n.length - q.length, 50) / 10 : null;
    if (s != null && (best == null || s > best)) best = s;
  }
  return best;
}

/** Apps matching `query` by name or alias, best first (ties: running first, then name). */
export function searchApps(apps, query, limit = 60) {
  if (!norm(query).trim()) return [];
  const score = (a) => {
    const n = fuzzyScore(a.name, query);
    const k = keywordScore(a.keywords, query);
    return n == null ? k : k == null ? n : Math.max(n, k);
  };
  return apps
    .map((a) => ({ a, s: score(a) }))
    .filter((x) => x.s != null)
    .sort((x, y) => y.s - x.s || Number(y.a.running) - Number(x.a.running) || x.a.name.localeCompare(y.a.name))
    .slice(0, limit)
    .map((x) => x.a);
}

/** Every app id of a user category: ungrouped first, then each sub-group in order. */
export const categoryAppIds = (cat) => [...(cat?.appIds || []), ...(cat?.subgroups || []).flatMap((g) => g.itemIds || [])];

/** Apps of a category (incl. its sub-groups), in the user's order; ids no longer installed are skipped. */
export function appsForCategory(apps, config, categoryId) {
  if (categoryId === ALL_ID) return apps.filter((a) => !isSystem(a)).sort((a, b) => a.name.localeCompare(b.name));
  if (categoryId === SYS_ID) return apps.filter(isSystem); // curated order from Rust
  const ids = categoryId === PINNED_ID ? config?.pinnedAppIds || [] : categoryAppIds((config?.categories || []).find((c) => c.id === categoryId));
  const byId = new Map(apps.map((a) => [a.id, a]));
  return ids.map((id) => byId.get(id)).filter(Boolean);
}

/** 全部应用 sort modes (Rust `AllAppsSort`, snake_case). */
export const ALL_APPS_SORTS = ['name_asc', 'name_desc', 'recent_added', 'running_first'];

/**
 * 全部应用 order. `name_*`: locale-aware by name; `recent_added`: `addedMs`
 * newest first (never-added apps after, A → Z); `running_first`: ids in
 * `runningIds` first, then A → Z. Returns a new array.
 */
export function sortAllApps(apps, sortMode = 'name_asc', runningIds = new Set(), lang = 'zh-CN') {
  const byName = (a, b) => a.name.localeCompare(b.name, lang, { sensitivity: 'base', numeric: true }) || a.id.localeCompare(b.id);
  const running = runningIds instanceof Set ? runningIds : new Set(runningIds);
  const cmp = {
    name_desc: (a, b) => -byName(a, b),
    recent_added: (a, b) => (b.addedMs || 0) - (a.addedMs || 0) || byName(a, b),
    running_first: (a, b) => Number(running.has(b.id)) - Number(running.has(a.id)) || byName(a, b),
  }[sortMode] || byName;
  return [...apps].sort(cmp);
}

/** Rust sub-group scope of a view: `folders` / `files` / `sys-tools` / the user category id (else null). */
export function subgroupScope(config, viewId) {
  if (viewId === FOLDERS_ID) return 'folders';
  if (viewId === FILES_ID) return 'files';
  if (viewId === SYS_ID) return SYS_ID;
  return (config?.categories || []).some((c) => c.id === viewId) ? viewId : null;
}

/** Sub-groups of a view (`[]` for views without them). */
export function subgroupsOf(config, viewId) {
  if (viewId === FOLDERS_ID) return config?.folderGroups || [];
  if (viewId === FILES_ID) return config?.fileGroups || [];
  if (viewId === SYS_ID) return config?.systemToolGroups || [];
  return (config?.categories || []).find((c) => c.id === viewId)?.subgroups || [];
}

/**
 * Splits a view into `{ ungrouped, groups: [{ ...subgroup, items }], total }`.
 * Apps: ungrouped = the category's `appIds`. Folders / files / 系统工具:
 * everything that no sub-group lists (in pinned / curated order). Unknown ids are skipped.
 */
export function partitionView(viewId, config, { apps = [], folders = [], files = [] } = {}) {
  const groups = subgroupsOf(config, viewId);
  const res = viewId === FOLDERS_ID ? folders : viewId === FILES_ID ? files : viewId === SYS_ID ? apps.filter(isSystem) : null;
  const pool = res ?? apps;
  const byId = new Map(pool.map((x) => [x.id, x]));
  const pick = (ids) => (ids || []).map((id) => byId.get(id)).filter(Boolean);
  let ungrouped;
  if (res) {
    const grouped = new Set(groups.flatMap((g) => g.itemIds || []));
    ungrouped = res.filter((r) => !grouped.has(r.id));
  } else ungrouped = pick((config?.categories || []).find((c) => c.id === viewId)?.appIds);
  const out = groups.map((g) => ({ ...g, items: pick(g.itemIds) }));
  return { ungrouped, groups: out, total: ungrouped.length + out.reduce((n, g) => n + g.items.length, 0) };
}
/** Spec name of the shared partitioner (categories, 常用文件夹 / 常用文件, 系统工具). */
export const partitionSubGroups = partitionView;

/** The sub-group holding `itemId` in a view, or null when ungrouped. */
export const groupOf = (config, viewId, itemId) => subgroupsOf(config, viewId).find((g) => (g.itemIds || []).includes(itemId))?.id ?? null;

/** "移动到子分组 ▸" entry for a tile / card menu (null when the view has no sub-groups). */
export function moveToGroupItem(config, viewId, itemId, t = zhT) {
  const groups = subgroupsOf(config, viewId);
  if (!groups.length) return null;
  const at = groupOf(config, viewId, itemId);
  const submenu = groups.map((g) => ({ id: g.id, name: g.name, has: g.id === at }));
  if (at) submenu.push({ id: UNGROUPED, name: t('sg.toUngrouped') });
  return { id: 'moveTo', label: t('sg.moveTo'), submenu };
}
/** Submenu id of "移出子分组 (未分组)". */
export const UNGROUPED = '__ungrouped';

/**
 * After an external drop (`drawer-dropped` counts): only folders → 常用文件夹,
 * only non-app files → 常用文件, so the new pins are visible. Mixed drops,
 * apps (they land in the current category) or already being there → stay (null).
 */
export function viewAfterDrop(current, { folders = 0, files = 0, apps = 0, tools = 0 } = {}) {
  if (tools > 0) return null; // dropped into 系统工具: stay there
  const target = apps > 0 ? null : folders > 0 && files === 0 ? FOLDERS_ID : files > 0 && folders === 0 ? FILES_ID : null;
  return target && target !== current ? target : null;
}

/** Starter categories keep following the UI language until the user renames them. */
const STARTER_ZH = { dev: '开发', games: '游戏', media: '设计影音', social: '社交办公', tools: '工具' };
const STARTER_EN = { dev: 'Development', games: 'Games', media: 'Design & Media', social: 'Social & Office', tools: 'Tools' };
export function categoryName(cat, t = zhT) {
  if (!cat) return '';
  const zh = STARTER_ZH[cat.id];
  return zh && (cat.name === zh || cat.name === STARTER_EN[cat.id]) ? t(`starter.${cat.id}`) : cat.name;
}

/**
 * Rail entries in three sections — `quick`: ★ 常用, 常用文件夹 (n), 常用文件 (n);
 * `cats`: user categories; `system`: 系统工具 (when any), 全部应用 (N).
 */
export function railEntries(apps, config, t = zhT, res = {}) {
  const live = new Set(apps.map((a) => a.id));
  const count = (ids) => (ids || []).filter((id) => live.has(id)).length;
  const sys = apps.filter(isSystem).length;
  const nFolders = res.folders?.length ?? config?.pinnedFolders?.length ?? 0;
  const nFiles = res.files?.length ?? config?.pinnedFiles?.length ?? 0;
  return [
    { id: PINNED_ID, section: 'quick', name: t('rail.favorites'), icon: 'star', fixed: true, count: count(config?.pinnedAppIds) },
    { id: FOLDERS_ID, section: 'quick', name: t('rail.folders'), icon: 'folder-open', fixed: true, count: nFolders },
    { id: FILES_ID, section: 'quick', name: t('rail.files'), icon: 'file-text', fixed: true, count: nFiles },
    ...(config?.categories || []).map((c) => ({ ...c, section: 'cats', name: categoryName(c, t), fixed: false, count: count(categoryAppIds(c)) })),
    ...(sys ? [{ id: SYS_ID, section: 'system', name: t('rail.sysTools'), icon: 'sliders-horizontal', fixed: true, count: sys }] : []),
    { id: ALL_ID, section: 'system', name: t('rail.allApps'), icon: 'layout-grid', fixed: true, count: apps.length - sys },
  ];
}

/** Grid columns: 4 for a side drawer, 5 for the wider top drawer. */
export const gridColumns = (edge) => (edge === 'Top' ? 5 : 4);

/** Keyboard navigation over a `count`-item grid with `cols` columns. */
export function moveFocus(index, key, count, cols) {
  if (count <= 0) return -1;
  const i = Math.max(0, Math.min(index, count - 1));
  switch (key) {
    case 'ArrowRight':
      return Math.min(i + 1, count - 1);
    case 'ArrowLeft':
      return Math.max(i - 1, 0);
    case 'ArrowDown':
      return i + cols < count ? i + cols : i;
    case 'ArrowUp':
      return i - cols >= 0 ? i - cols : i;
    case 'Home':
      return 0;
    case 'End':
      return count - 1;
    default:
      return i;
  }
}

/** Array move (clamped; a no-op when `from` is out of range). */
export function reorder(list, from, to) {
  if (from < 0 || from >= list.length) return list;
  const out = [...list];
  const [x] = out.splice(from, 1);
  out.splice(Math.max(0, Math.min(to, out.length)), 0, x);
  return out;
}

/** Context-menu model for a tile (labels per the v2 spec). */
export function tileMenu(app, config, categoryId, t = zhT) {
  const pinned = (config?.pinnedAppIds || []).includes(app.id);
  const elevatable = app.kind === 'win32' || app.kind === 'custom' || (isSystem(app) && !isSettingsUri(app));
  const userCats = (config?.categories || []).map((c) => ({ id: c.id, name: categoryName(c, t), has: categoryAppIds(c).includes(app.id) }));
  const move = categoryId !== PINNED_ID ? moveToGroupItem(config, categoryId, app.id, t) : null;
  const removable = categoryId !== ALL_ID && categoryId !== SYS_ID && (categoryId === PINNED_ID ? pinned : userCats.some((c) => c.id === categoryId && c.has));
  if (categoryId === SYS_ID && isSystem(app)) return sysToolMenu(app, config, t);
  // 全部应用 (and search results) can drop a non-system app from the catalog view.
  const removeAll = categoryId === ALL_ID && !isSystem(app);
  return [
    { id: 'open', label: t(app.running ? 'tile.switch' : 'tile.open') },
    { id: 'newInstance', label: t('tile.newInstance') },
    { id: 'admin', label: t('tile.admin'), disabled: !elevatable },
    { sep: true },
    { id: 'pin', label: t(pinned ? 'tile.unpin' : 'tile.pin') },
    taskbarPinItem(app, config, t),
    { id: 'addTo', label: t('tile.addTo'), submenu: userCats, disabled: userCats.length === 0 },
    ...(move ? [move] : []),
    ...(removable ? [{ id: 'remove', label: t('tile.remove') }] : []),
    { sep: true },
    { id: 'reveal', label: t('tile.reveal'), disabled: !(app.lnkPath || app.exePath) || isSettingsUri(app) },
    ...(removeAll ? [{ sep: true }, { id: 'removeAll', label: t('tile.removeAll'), danger: true }] : []),
  ];
}

/** v4-Step 2: "Pin to taskbar / Unpin from taskbar" (never for `ms-settings:` pages). */
export function taskbarPinItem(app, config, t = zhT) {
  const on = (config?.taskbarPinnedAppIds || []).includes(app.id);
  return { id: 'taskbarPin', label: t(on ? 'tile.taskbarUnpin' : 'tile.taskbarPin'), pinned: on };
}

/** v4-Step 2: Settings "任务栏样式 / Taskbar style" choices. */
export const TASKBAR_MODES = ['full_replace', 'companion'];

/** v4-Step 3: the four HKCU Windows shell hygiene toggles (Rust `HygieneKey`). */
export const SHELL_HYGIENE_KEYS = ['hideTaskbarSearch', 'hideTaskViewWidgets', 'cleanStartRecommended', 'disableStartBing'];
/** v4.2-Step 1: the five HKCU File Explorer toggles. */
export const EXPLORER_HYGIENE_KEYS = ['launchToThisPc', 'compactView', 'showFileExt', 'showHiddenFiles', 'hideGallery'];
/** All nine, in Rust `win_hygiene::ALL` order. */
export const HYGIENE_KEYS = [...SHELL_HYGIENE_KEYS, ...EXPLORER_HYGIENE_KEYS];

/**
 * v4.2-Step 2 (Route A): the legacy `LWin → F24` Scancode Map banner. `restore`
 * while the map is (or will be after a restart) live, `pending` after the
 * restore until Windows restarts, otherwise nothing at all.
 */
export function legacyScancodeBanner(status) {
  if (status === 'active' || status === 'pendingEnable') return 'restore';
  if (status === 'pendingDisable') return 'pending';
  return null;
}

/** v4-Step 3: how many hygiene toggles are on (`null` state = not loaded = 0). */
export function hygieneCount(s) {
  return s ? HYGIENE_KEYS.filter((k) => s[k]).length : 0;
}

/** v4-Step 3: the accordion summary — "2/9 enabled" or "Default". */
export function hygieneSummary(s, t) {
  const n = hygieneCount(s);
  return n ? t('sum.hygieneN', { n }) : t('sum.hygieneDefault');
}

/**
 * Polish 2: "任务栏与呼出" summary — Edge only shows the dock edge; the
 * taskbar modes show the taskbar style ("仅任务栏 · 全任务栏接管").
 */
export function taskbarSummary(entryMode, edge, taskbarMode, t) {
  const entry = t(`entry.${entryMode}`);
  return entryMode === 'edge' ? `${entry} · ${t(`edge.${edge || 'Left'}`)}` : `${entry} · ${t(`set.taskbarMode.${taskbarMode}`)}`;
}

/** Polish 2: "桌面与系统净化" summary — desktop icons + active hygiene count. */
export function desktopSummary(hideIcons, hyg, t) {
  const n = hygieneCount(hyg);
  if (hideIcons) return n ? t('sum.iconsHiddenHyg', { n }) : t('sum.iconsHidden');
  return hygieneSummary(hyg, t);
}

/** Polish 2: "智能右键菜单" summary — paused, else scope (+ custom action count). */
export function ctxSummary(m, t) {
  if (!m?.enabled) return t('sum.paused');
  const scope = m.interceptExplorer ? t('sum.on') : t('sum.desktopOnly');
  const n = m.customActions?.length || 0;
  return n ? `${scope} · ${t(n === 1 ? 'sum.custom1' : 'sum.customN', { n })}` : scope;
}

/** Polish 2: "通用与维护" summary — language (+ autostart). */
export function generalSummary(langSummary, autoStart, t) {
  return autoStart ? `${langSummary} · ${t('sum.autostart')}` : langSummary;
}

/**
 * v4-Step 2: what Enter opens. While searching, the top result when nothing
 * is focused — even if the caret left the search box; elsewhere only from
 * the search box or a focused tile (unchanged).
 */
export function enterTarget({ searching, resKind, focus, inSearch, results, navItems }) {
  const i = focus < 0 ? 0 : focus;
  if (searching) return results[i] ? { kind: 'result', item: results[i] } : null;
  if (!(inSearch || focus >= 0)) return null;
  if (resKind) return navItems[i] && inSearch ? { kind: 'resource', item: navItems[i] } : null;
  return navItems[i] ? { kind: 'app', item: navItems[i] } : null;
}

/**
 * v4-Step 2: the footer power popover. Lock / Sleep fire at once; Restart /
 * Shut down need a second click on the same item (`confirm`). Returns
 * `{ confirm, fire }`: the next confirm state and the action to run (or null).
 */
export function powerStep(confirm, action) {
  if (action === 'lock' || action === 'sleep') return { confirm: null, fire: action };
  if (action !== 'restart' && action !== 'shutdown') return { confirm: null, fire: null };
  return confirm === action ? { confirm: null, fire: action } : { confirm: action, fire: null };
}

/** A custom tool whose target is a local path (`C:\…`, `\\server\…`) can be shown in Explorer. */
export const isLocalTarget = (path) => /^([a-zA-Z]:[\\/]|\\\\)/.test(path || '');

/** 系统工具 tile menu: built-ins and the user's custom tools (only those are editable / deletable). */
export function sysToolMenu(app, config, t = zhT) {
  const pinned = (config?.pinnedAppIds || []).includes(app.id);
  const custom = !!app.isCustomSystemTool;
  const move = moveToGroupItem(config, SYS_ID, app.id, t);
  const reveal = custom ? isLocalTarget(app.exePath) : !!(app.lnkPath || app.exePath) && !isSettingsUri(app);
  return [
    { id: 'open', label: t('tile.open') },
    { id: 'admin', label: t('tile.admin'), disabled: isSettingsUri(app) },
    { sep: true },
    { id: 'pin', label: t(pinned ? 'tile.unpin' : 'tile.pin') },
    ...(isSettingsUri(app) ? [] : [taskbarPinItem(app, config, t)]),
    ...(move ? [move] : []),
    ...(reveal ? [{ id: 'reveal', label: t('sys.reveal') }] : []),
    ...(custom ? [{ sep: true }, { id: 'editTool', label: t('sys.edit') }, { id: 'deleteTool', label: t('sys.delete'), danger: true }] : []),
  ];
}

/** "a, b，c" → ['a', 'b', 'c'] (trimmed, non-empty, deduplicated). */
export function parseAliases(text) {
  const out = [];
  for (const k of String(text || '').split(/[,，]/)) {
    const v = k.trim();
    if (v && !out.some((x) => x.toLowerCase() === v.toLowerCase())) out.push(v);
  }
  return out;
}

/** Context menu of a pinned folder (`folder`) or file (`file`). Missing items can only be unpinned. */
export function resourceMenu(entry, kind, t = zhT, { vscode = true, config = null } = {}) {
  const gone = !entry.exists;
  const items = [{ id: 'open', label: t('res.open'), disabled: gone }];
  if (kind === 'folder') {
    items.push({ id: 'terminal', label: t('res.terminal'), disabled: gone });
    if (vscode) items.push({ id: 'vscode', label: t('res.vscode'), disabled: gone });
  } else items.push({ id: 'reveal', label: t('res.reveal'), disabled: gone });
  items.push({ id: 'copyPath', label: t('res.copyPath') }, { id: 'copyUnix', label: t('res.copyUnix') });
  const move = config ? moveToGroupItem(config, kind === 'folder' ? FOLDERS_ID : FILES_ID, entry.id, t) : null;
  if (move) items.push({ sep: true }, move);
  items.push({ sep: true }, { id: 'unpin', label: t('res.unpin'), danger: true });
  return items;
}

/** `C:\Users\you\Projects\Site` → `…\Projects\Site` (keeps the last `keep` segments). */
export function shortPath(path, keep = 2) {
  const parts = (path || '').replace(/[\\/]+$/, '').split(/[\\/]/).filter(Boolean);
  if (parts.length <= keep + 1) return path || '';
  return `…\\${parts.slice(-keep).join('\\')}`;
}

/**
 * One search over apps, system tools, pinned folders and pinned files.
 * Results: `{ type: 'app' | 'system' | 'folder' | 'file', item, score }`, best
 * first; on equal scores apps lead, then folders, files, system tools.
 */
export function unifiedSearch(apps, folders, files, query, limit = 60) {
  if (!norm(query).trim()) return [];
  const rank = { app: 0, folder: 1, file: 2, system: 3 };
  const scoreApp = (a) => {
    const n = fuzzyScore(a.name, query);
    const k = keywordScore(a.keywords, query);
    return n == null ? k : k == null ? n : Math.max(n, k);
  };
  // Resources also match on their path tail (`proj` finds D:\Work\Projects).
  const scoreRes = (r) => {
    const n = fuzzyScore(r.name, query);
    const p = (r.path || '').toLowerCase().includes(norm(query).trim()) ? 500 : null;
    return n == null ? p : p == null ? n : Math.max(n, p);
  };
  const out = [];
  for (const a of apps) {
    const s = scoreApp(a);
    if (s != null) out.push({ type: isSystem(a) ? 'system' : 'app', item: a, score: s });
  }
  for (const [type, list] of [['folder', folders || []], ['file', files || []]]) {
    for (const r of list) {
      const s = scoreRes(r);
      if (s != null) out.push({ type, item: r, score: s });
    }
  }
  return out
    .sort((x, y) => y.score - x.score || rank[x.type] - rank[y.type] || Number(!!y.item.running) - Number(!!x.item.running) || x.item.name.localeCompare(y.item.name))
    .slice(0, limit);
}

/** Type badge text for a search result. */
export const badgeLabel = (type, t = zhT) => t(`badge.${type}`);

/** Monogram fallback while an icon is still being extracted. */
export function monogram(name) {
  const t = (name || '?').trim();
  const m = t.match(/[A-Za-z0-9]/);
  return (/[一-鿿]/.test(t[0]) ? t[0] : m ? m[0].toUpperCase() : t[0] || '?');
}
