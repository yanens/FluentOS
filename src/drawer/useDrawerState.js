import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { createTranslator, normalizeLang } from '../i18n/index.js';
import { ALL_ID, PINNED_ID, SYS_ID, reorder } from './drawerLogic.js';

/** `t(key, vars)` for the drawer's resolved language (`DrawerState.lang`). */
export const TContext = createContext(createTranslator('zh-CN'));
export const useT = () => useContext(TContext);

export const IS_TAURI = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
const EVT = { open: 'drawer-open', closed: 'drawer-closed', state: 'drawer-state', icons: 'drawer-icons', toast: 'drawer-toast', job: 'overlay-job-event', thumbs: 'drawer-thumbs', dragOver: 'drawer-drag-over', dropped: 'drawer-dropped' };

// ── browser preview mock ───────────────────────────────────────────────────
const MOCK_NAMES = [
  ['Visual Studio Code', 'win32', true], ['Windows Terminal', 'uwp', true], ['Firefox', 'win32', false], ['Google Chrome', 'win32', false],
  ['Adobe Photoshop 2025', 'win32', false], ['Figma', 'win32', false], ['Steam', 'win32', false], ['Spotify', 'uwp', true],
  ['微信', 'win32', false], ['QQ音乐', 'win32', false], ['Notion', 'win32', false], ['Obsidian', 'win32', false],
  ['Calculator', 'uwp', false], ['Snipping Tool', 'uwp', false], ['7-Zip File Manager', 'win32', false], ['Everything', 'win32', false],
  ['Blender', 'win32', false], ['OBS Studio', 'win32', false], ['Postman', 'win32', false], ['Docker Desktop', 'win32', false],
];
// Padding so the preview has a realistic 250+ app catalog (Add Apps modal scroll).
const MOCK_FILLER = Array.from({ length: 248 }, (_, i) => [`Demo ${String(i + 1).padStart(3, '0')}`, 'win32', false]);
const MOCK_SYSTEM = [
  ['sys-pwsh', 'PowerShell 7', String.raw`C:\Program Files\PowerShell\7\pwsh.exe`, ['pwsh', 'ps7', 'powershell']],
  ['sys-wt', 'Windows 终端', String.raw`C:\Users\you\AppData\Local\Microsoft\WindowsApps\wt.exe`, ['wt', 'terminal', 'cmd']],
  ['sys-regedit', '注册表编辑器', String.raw`C:\Windows\regedit.exe`, ['regedit', 'registry', 'zcb']],
  ['sys-services', '服务管理', String.raw`C:\Windows\System32\services.msc`, ['services', 'fw']],
  ['sys-gpedit', '本地组策略', String.raw`C:\Windows\System32\gpedit.msc`, ['gpedit', 'policy', 'zcl']],
  ['sys-taskmgr', '任务管理器', String.raw`C:\Windows\System32\Taskmgr.exe`, ['taskmgr', 'rwglq']],
  ['sys-devmgmt', '设备管理器', String.raw`C:\Windows\System32\devmgmt.msc`, ['devmgmt', 'device', 'sbglq']],
  ['sys-diskmgmt', '磁盘管理', String.raw`C:\Windows\System32\diskmgmt.msc`, ['diskmgmt', 'disk', 'cpgl']],
  ['sys-env', '环境变量', String.raw`C:\Windows\System32\rundll32.exe`, ['env', 'path', 'hjbl']],
  ['sys-control', '控制面板', String.raw`C:\Windows\System32\control.exe`, ['control', 'kzmb']],
  ['sys-settings', 'Windows 设置', 'ms-settings:', ['settings', 'sz']],
  ['sys-network', '网络设置', 'ms-settings:network', ['network', 'wifi', 'wl']],
  ['sys-apps', '已安装的应用', 'ms-settings:appsfeatures', ['apps', 'uninstall', 'yygl']],
];
// Pinned resources for the preview (thumbnails stay glyphs: no shell here).
const MOCK_FOLDERS = [
  ['dir-1', String.raw`C:\Users\you\Desktop`],
  ['dir-2', String.raw`C:\Users\you\Downloads`],
  ['dir-3', String.raw`C:\Users\you\Documents`],
  ['dir-4', String.raw`D:\Work\Projects\fluent-site`],
  ['dir-5', String.raw`D:\Archive\2019-photos`, 0, false],
];
const MOCK_FILES = [
  ['file-1', String.raw`D:\Docs\Roadmap-Q1.pdf`, 2_480_000],
  ['file-2', String.raw`C:\Users\you\Pictures\Brand-Portrait.png`, 1_840_000],
  ['file-3', String.raw`D:\Work\Projects\fluent-site\package.json`, 1_520],
  ['file-4', String.raw`D:\Docs\Budget 2026.xlsx`, 88_000],
  ['file-5', String.raw`D:\gone\old-notes.md`, 0, false],
];
const entryOf = ([id, path, size = 0, exists = true], isDir) => {
  const parts = path.split('\\');
  const name = parts.at(-1);
  return { id, path, name, parentName: parts.at(-2) || '', isDir, ext: isDir ? '' : (name.includes('.') ? name.split('.').pop().toLowerCase() : ''), size, modifiedMs: Date.now() - 3_600_000, exists, thumb: null };
};
let mockRes = null;
const mockLangOf = (setting) => (setting === 'auto' ? normalizeLang(navigator.language) : setting);
// English names, as Rust's `system_tools` resolves them for en-US.
const MOCK_SYSTEM_EN = {
  'sys-wt': 'Windows Terminal', 'sys-regedit': 'Registry Editor', 'sys-services': 'Services', 'sys-gpedit': 'Group Policy Editor',
  'sys-taskmgr': 'Task Manager', 'sys-devmgmt': 'Device Manager', 'sys-diskmgmt': 'Disk Management', 'sys-env': 'Environment Variables',
  'sys-control': 'Control Panel', 'sys-settings': 'Windows Settings', 'sys-network': 'Network Settings', 'sys-apps': 'Installed Apps',
};
const mockSysName = (id, lang) => (lang === 'en-US' ? MOCK_SYSTEM_EN[id] : null) ?? MOCK_SYSTEM.find((x) => x[0] === id)?.[1] ?? id;
const MOCK_ARCHIVERS = [
  { kind: 'builtin', name: '内置引擎', exe: '', formats: ['zip', 'tarGz'] },
  { kind: 'sevenZip', name: '7-Zip', exe: String.raw`C:\Program Files\7-Zip\7z.exe`, formats: ['zip', 'sevenZ', 'tarGz'] },
  { kind: 'winRar', name: 'WinRAR', exe: String.raw`C:\Program Files\WinRAR\WinRAR.exe`, formats: ['zip', 'rar'] },
];
function mockState() {
  const apps = [...MOCK_NAMES, ...MOCK_FILLER].map(([name, kind, running], i) => ({
    id: `m${i.toString(16).padStart(2, '0')}`, name, kind, running, icon: null,
    exePath: kind === 'win32' ? `C:\\Program Files\\${name}\\${name}.exe` : null, aumid: kind === 'uwp' ? `${name}!App` : null,
  }));
  // A few apps "added recently" (dropped .exe / .lnk) for the 最近添加 sort.
  apps[16].addedMs = Date.now() - 86_400_000;
  apps[19].addedMs = Date.now() - 3_600_000;
  apps.push(...MOCK_SYSTEM.map(([id, name, exePath, keywords]) => ({ id, name, kind: 'system', running: false, icon: null, exePath, keywords: [...keywords, name, MOCK_SYSTEM_EN[id] ?? name] })));
  const custom = { id: 'c-mytool', name: 'My Portable Tool', kind: 'custom', running: false, icon: null, exePath: String.raw`D:\Portable\MyTool\MyTool.exe`, addedMs: Date.now() - 60_000 };
  apps.push(custom);
  return {
    token: 1, apps, acrylic: false, hotkey: 'Alt+Space', playerToggleHotkey: 'Ctrl+Alt+K', pinnedOpen: false, view: null, scanning: false, lang: 'zh-CN',
    folders: MOCK_FOLDERS.map((f) => entryOf(f, true)),
    files: MOCK_FILES.map((f) => entryOf(f, false)),
    config: {
      version: 1, language: 'zh-CN', lastCategory: 'pinned', edge: 'Left', edgeTriggerEnabled: true, hotkeyEnabled: true, doubleTapCtrlDrawer: true, quickLookEnabled: true, hideDesktopIcons: false, explorerDoubleClickUp: true, pinnedAppIds: ['m00', 'm01', 'm02', 'm08'],
      categories: [
        { id: 'dev', name: '开发', icon: 'code', appIds: ['m00', 'm01', 'm12', 'm13'], subgroups: [] },
        { id: 'games', name: '游戏', icon: 'gamepad-2', appIds: ['m06'], subgroups: [] },
        { id: 'media', name: '设计影音', icon: 'palette', appIds: ['m04', 'm05', 'm07', 'm10', 'm11'], subgroups: [] },
        { id: 'social', name: '社交办公', icon: 'message-circle', appIds: ['m08', 'm0a'], subgroups: [] },
        { id: 'tools', name: '工具', icon: 'wrench', appIds: ['m0e', 'm0f'], subgroups: [] },
      ],
      folderGroups: [],
      fileGroups: [],
      customApps: [{ ...custom, icon: undefined, running: undefined }],
      allAppsSort: 'name_asc',
      hiddenAppIds: [],
      customSystemTools: [],
      systemToolGroups: [],
      taskbarBar: { enabled: true, anchor: 'left', offsetPx: 12, mode: 'full_replace', trayMarginPx: 0, customClock: true, clockShowSeconds: false },
      calendarHolidayRegions: ['CN'],
      taskbarPinnedAppIds: [],
      taskbarPinnedSeeded: true,
      player: { enabled: true, edge: 'Right', edgeOffsetPct: 50, sizePreset: 'standard', customWidth: null, customHeight: null, hotkeysEnabled: true, resumePosition: true, floating: false, floatX: null, floatY: null, floatAlwaysOnTop: true, showInContextMenu: true },
      contextMenu: {
        enabled: true, interceptExplorer: true, showImageEditors: true, showImageTools: true, showArchiveTools: true, showDevTools: true, revealJobOutput: false,
        archive: { provider: 'builtin', customExe: null, format: 'zip' },
        customActions: [{ id: 'ca-1', label: '用 Cursor 打开', exe: String.raw`C:\Users\you\AppData\Local\Programs\cursor\Cursor.exe`, argsTemplate: '"{path}"', extensions: [], forFolders: true, enabled: true }],
      },
    },
  };
}
let mockCfg = null;
const mockHygiene = {
  hideTaskbarSearch: false,
  hideTaskViewWidgets: false,
  cleanStartRecommended: false,
  disableStartBing: false,
  launchToThisPc: false,
  compactView: false,
  showFileExt: true,
  showHiddenFiles: false,
  hideGallery: false,
};
const mockHygieneState = () => ({ ...mockHygiene, enabledCount: Object.values(mockHygiene).filter(Boolean).length });
let mockAutoStart = false;
/** v4.2-Step 2 preview: legacy map status `?scancode=active|pendingEnable|pendingDisable|conflict` (default off). */
let mockScancode = (typeof location !== 'undefined' && new URLSearchParams(location.search).get('scancode')) || 'off';
/** Mirrors Rust `custom_tool_app`: aliases + target file name / stem are searchable. */
function mockToolApp(tl) {
  const base = tl.target.split(/[\\/]/).pop() || '';
  const stem = base.replace(/\.[^.]*$/, '');
  const keywords = [...tl.keywords];
  for (const k of [base, stem]) if (k && !keywords.some((x) => x.toLowerCase() === k.toLowerCase())) keywords.push(k);
  return { id: tl.id, name: tl.name, kind: 'system', running: false, icon: null, exePath: tl.target, args: tl.args || null, keywords, isCustomSystemTool: true };
}
/** Mirrors Rust `merge_apps`: scanned minus hidden, user apps, built-in + custom tools. */
function mockApps() {
  const c = mockCfg;
  const hidden = new Set(c.hiddenAppIds);
  const lang = mockRes.lang;
  const scanned = mockRes.catalog.filter((a) => !hidden.has(a.id)).map((a) => (a.kind === 'system' ? { ...a, name: mockSysName(a.id, lang) } : a));
  const sys = scanned.filter((a) => a.kind === 'system');
  const rest = scanned.filter((a) => a.kind !== 'system');
  const customs = c.customApps.filter((a) => !rest.some((x) => x.id === a.id)).map((a) => ({ running: false, icon: null, ...a }));
  return [...rest, ...customs, ...sys, ...c.customSystemTools.map(mockToolApp)];
}
function mockState2() {
  const { catalog, ...res } = mockRes;
  return { ...structuredClone(res), apps: structuredClone(mockApps()), config: structuredClone(mockCfg) };
}
function mockInvoke(cmd, a = {}) {
  const c = mockCfg;
  const resList = (kind) => (kind === 'folder' ? mockRes.folders : mockRes.files);
  const listOf = (id) => (id === PINNED_ID ? c.pinnedAppIds : c.categories.find((x) => x.id === id)?.appIds);
  const setList = (id, v) => (id === PINNED_ID ? (c.pinnedAppIds = v) : (c.categories.find((x) => x.id === id).appIds = v));
  // Sub-groups (mirrors drawer_config.rs): scope = 'folders' | 'files' | category id.
  const groupsOf = (scope) => (scope === 'folders' ? c.folderGroups : scope === 'files' ? c.fileGroups : scope === SYS_ID ? c.systemToolGroups : c.categories.find((x) => x.id === scope)?.subgroups);
  const en = mockRes.lang === 'en-US';
  const pruneEverywhere = (id) => {
    c.pinnedAppIds = c.pinnedAppIds.filter((x) => x !== id);
    for (const cat of c.categories) {
      cat.appIds = cat.appIds.filter((x) => x !== id);
      (cat.subgroups || []).forEach((g) => (g.itemIds = g.itemIds.filter((x) => x !== id)));
    }
    c.systemToolGroups.forEach((g) => (g.itemIds = g.itemIds.filter((x) => x !== id)));
  };
  const groupOf = (scope, id) => {
    const g = groupsOf(scope)?.find((x) => x.id === id);
    if (!g) throw new Error(mockRes.lang === 'en-US' ? 'That group no longer exists' : '该子分组已不存在');
    return g;
  };
  const pruneRes = () => {
    for (const [groups, list] of [[c.folderGroups, mockRes.folders], [c.fileGroups, mockRes.files]]) {
      const live = new Set(list.map((r) => r.id));
      groups.forEach((g) => (g.itemIds = g.itemIds.filter((x) => live.has(x))));
    }
  };
  const moveItem = (scope, itemId, target) => {
    groupsOf(scope).forEach((g) => (g.itemIds = g.itemIds.filter((x) => x !== itemId)));
    if (target) groupOf(scope, target).itemIds.push(itemId);
    const cat = c.categories.find((x) => x.id === scope);
    if (cat) cat.appIds = target ? cat.appIds.filter((x) => x !== itemId) : cat.appIds.includes(itemId) ? cat.appIds : [...cat.appIds, itemId];
  };
  switch (cmd) {
    case 'create_subgroup': {
      const groups = groupsOf(a.scope);
      let n = 1;
      while (groups.some((g) => g.id === `sg-${n}`)) n += 1;
      groups.push({ id: `sg-${n}`, name: a.name.trim(), collapsed: false, itemIds: [] });
      return structuredClone(c);
    }
    case 'update_subgroup': {
      const g = groupOf(a.scope, a.subgroupId);
      if (a.name != null) g.name = a.name.trim();
      if (a.collapsed != null) g.collapsed = a.collapsed;
      return structuredClone(c);
    }
    case 'delete_subgroup': {
      const g = groupOf(a.scope, a.subgroupId);
      const cat = c.categories.find((x) => x.id === a.scope);
      if (cat) {
        cat.subgroups = cat.subgroups.filter((x) => x !== g);
        cat.appIds = [...cat.appIds, ...g.itemIds.filter((x) => !cat.appIds.includes(x))];
      } else if (a.scope === 'folders') c.folderGroups = c.folderGroups.filter((x) => x !== g);
      else if (a.scope === SYS_ID) c.systemToolGroups = c.systemToolGroups.filter((x) => x !== g);
      else c.fileGroups = c.fileGroups.filter((x) => x !== g);
      return structuredClone(c);
    }
    case 'reorder_subgroups': {
      const list = reorder(groupsOf(a.scope), a.from, a.to);
      groupsOf(a.scope).splice(0, Infinity, ...list);
      return structuredClone(c);
    }
    case 'move_item_to_subgroup':
      moveItem(a.scope, a.itemId, a.subgroupId);
      return structuredClone(c);
    case 'reorder_subgroup_items': {
      if (a.subgroupId) {
        const g = groupOf(a.scope, a.subgroupId);
        g.itemIds = reorder(g.itemIds, a.from, a.to);
      } else if (a.scope === 'folders' || a.scope === 'files') {
        const key = a.scope === 'folders' ? 'folders' : 'files';
        const grouped = new Set(groupsOf(a.scope).flatMap((g) => g.itemIds));
        const slots = mockRes[key].flatMap((r, i) => (grouped.has(r.id) ? [] : [i]));
        const moved = reorder(slots.map((i) => mockRes[key][i]), a.from, a.to);
        slots.forEach((slot, k) => (mockRes[key][slot] = moved[k]));
      } else if (a.scope !== SYS_ID) setList(a.scope, reorder(listOf(a.scope), a.from, a.to));
      return structuredClone(c);
    }
    case 'set_app_pinned':
      c.pinnedAppIds = a.pinned ? [...new Set([...c.pinnedAppIds, a.id])] : c.pinnedAppIds.filter((x) => x !== a.id);
      return structuredClone(c);
    case 'create_category':
      c.categories.push({ id: `cat-${Date.now()}`, name: a.name, icon: a.icon, appIds: [] });
      return structuredClone(c);
    case 'update_category': {
      const cat = c.categories.find((x) => x.id === a.id);
      if (a.name != null) cat.name = a.name;
      if (a.icon != null) cat.icon = a.icon;
      return structuredClone(c);
    }
    case 'delete_category':
      c.categories = c.categories.filter((x) => x.id !== a.id);
      return structuredClone(c);
    case 'reorder_categories':
      c.categories = reorder(c.categories, a.from, a.to);
      return structuredClone(c);
    case 'reorder_category_apps':
      setList(a.categoryId, reorder(listOf(a.categoryId), a.from, a.to));
      return structuredClone(c);
    case 'add_apps_to_category': {
      if (a.subgroupId) a.appIds.forEach((id) => moveItem(a.categoryId, id, a.subgroupId));
      else {
        const cat = c.categories.find((x) => x.id === a.categoryId);
        const has = new Set([...listOf(a.categoryId), ...(cat?.subgroups ?? []).flatMap((g) => g.itemIds)]);
        setList(a.categoryId, [...listOf(a.categoryId), ...a.appIds.filter((x) => !has.has(x))]);
      }
      return structuredClone(c);
    }
    case 'remove_app_from_category':
      setList(a.categoryId, listOf(a.categoryId).filter((x) => x !== a.appId));
      c.categories.find((x) => x.id === a.categoryId)?.subgroups.forEach((g) => (g.itemIds = g.itemIds.filter((x) => x !== a.appId)));
      return structuredClone(c);
    case 'set_drawer_edge':
      c.edge = a.edge;
      return structuredClone(c);
    case 'player_update_config': {
      const p = { ...a.patch };
      if (p.sizePreset && !('customWidth' in p)) Object.assign(p, { customWidth: null, customHeight: null });
      if (p.edgeOffsetPct != null) p.edgeOffsetPct = Math.min(100, Math.max(0, p.edgeOffsetPct));
      c.player = { ...c.player, ...p };
      return structuredClone(c);
    }
    case 'set_taskbar_bar_config': {
      const tb = { ...(c.taskbarBar || { enabled: true, anchor: 'left', offsetPx: 12 }) };
      if (a.enabled != null) tb.enabled = a.enabled;
      if (a.anchor != null) tb.anchor = a.anchor;
      if (a.offsetPx != null) tb.offsetPx = Math.min(2400, Math.max(0, Math.round(a.offsetPx)));
      c.taskbarBar = tb;
      return structuredClone(c);
    }
    case 'set_taskbar_mode':
      c.taskbarBar = { ...c.taskbarBar, mode: a.mode === 'companion' ? 'companion' : 'full_replace' };
      return structuredClone(c);
    case 'set_clock_config': {
      const tb = { ...c.taskbarBar };
      if (a.customClock != null) tb.customClock = !!a.customClock;
      if (a.showSeconds != null) tb.clockShowSeconds = !!a.showSeconds;
      c.taskbarBar = tb;
      return structuredClone(c);
    }
    case 'set_calendar_holiday_regions': {
      const want = new Set((a.regions || []).map((r) => String(r).toUpperCase()));
      c.calendarHolidayRegions = ['CN', 'JP'].filter((r) => want.has(r));
      return structuredClone(c);
    }
    case 'set_taskbar_pinned': {
      const ids = (c.taskbarPinnedAppIds || []).filter((x) => x !== a.appId);
      c.taskbarPinnedAppIds = a.pinned ? [...ids, a.appId] : ids;
      return structuredClone(c);
    }
    case 'reorder_taskbar_pinned': {
      const ids = [...(c.taskbarPinnedAppIds || [])];
      if (a.from < ids.length) ids.splice(Math.min(a.to, ids.length - 1), 0, ...ids.splice(a.from, 1));
      c.taskbarPinnedAppIds = ids;
      return structuredClone(c);
    }
    case 'set_entry_mode': {
      const m = ['edge', 'taskbar', 'both'].includes(a.mode) ? a.mode : 'edge';
      c.edgeTriggerEnabled = m !== 'taskbar';
      c.taskbarBar = { ...(c.taskbarBar || { anchor: 'left', offsetPx: 12 }), enabled: m !== 'edge' };
      return structuredClone(c);
    }
    case 'set_drawer_triggers':
      if (a.edgeTriggerEnabled != null) c.edgeTriggerEnabled = a.edgeTriggerEnabled;
      if (a.hotkeyEnabled != null) c.hotkeyEnabled = a.hotkeyEnabled;
      if (a.doubleTapCtrlDrawer != null) c.doubleTapCtrlDrawer = a.doubleTapCtrlDrawer;
      return structuredClone(c);
    case 'set_desktop_icons_hidden':
      c.hideDesktopIcons = !!a.hidden;
      return structuredClone(c);
    case 'set_explorer_double_click_up':
      c.explorerDoubleClickUp = !!a.enabled;
      return structuredClone(c);
    case 'set_quick_look_enabled':
      c.quickLookEnabled = !!a.enabled;
      return structuredClone(c);
    case 'set_context_settings': {
      const { interceptExplorerRclick, ...rest } = a.patch || {};
      Object.assign(c.contextMenu, Object.fromEntries(Object.entries(rest).filter(([, v]) => v != null)));
      if (interceptExplorerRclick != null) c.contextMenu.interceptExplorer = interceptExplorerRclick;
      const { interceptExplorer, customActions, archive, ...flags } = c.contextMenu;
      return { ...flags, interceptExplorerRclick: interceptExplorer };
    }
    case 'upsert_custom_action': {
      const act = { ...a.action, id: a.action.id || `ca-${Date.now()}` };
      const list = c.contextMenu.customActions;
      const i = list.findIndex((x) => x.id === act.id);
      if (i >= 0) list[i] = act;
      else list.push(act);
      return structuredClone(c);
    }
    case 'delete_custom_action':
      c.contextMenu.customActions = c.contextMenu.customActions.filter((x) => x.id !== a.id);
      return structuredClone(c);
    case 'get_auto_start':
      return mockAutoStart;
    case 'double_ctrl_toggle_drawer':
      console.info('[mock] double-tap Left Ctrl → toggle drawer');
      return null;
    // v4-Step 2: the preview never locks / sleeps / restarts / shuts down anything.
    case 'system_power_action':
      console.info('[mock] power action (not performed):', a.action);
      return null;
    case 'open_windows_settings':
      console.info('[mock] open Windows Settings');
      return null;
    // v4-Step 3: hygiene toggles live in memory only — the preview never touches the registry.
    case 'get_win_hygiene_state':
      return mockHygieneState();
    case 'set_win_hygiene_toggle':
      if (!(a.key in mockHygiene)) throw new Error(`unknown hygiene key ${a.key}`);
      mockHygiene[a.key] = !!a.enabled;
      return mockHygieneState();
    case 'reset_win_hygiene':
      for (const k of Object.keys(mockHygiene)) mockHygiene[k] = false;
      return mockHygieneState();
    case 'get_scancode_map_status':
      return mockScancode;
    case 'set_scancode_map_enabled': {
      // v4.2-Step 2: restore-only (the Left Win key stays native).
      if (a.enabled) throw new Error('The Left Win key stays native; the remap is no longer offered');
      const next = { pendingEnable: 'off', active: 'pendingDisable' };
      if (!next[mockScancode]) throw new Error('conflict');
      mockScancode = next[mockScancode];
      return mockScancode;
    }
    case 'set_auto_start':
      mockAutoStart = a.enabled;
      return mockAutoStart;
    case 'get_archivers':
      return MOCK_ARCHIVERS.map((x) => (x.kind === 'builtin' ? { ...x, name: mockRes.lang === 'en-US' ? 'Built-in engine' : '内置引擎' } : { ...x }));
    case 'set_archive_config':
      c.contextMenu.archive = { ...a.config };
      return structuredClone(c);
    case 'pick_archiver':
      return String.raw`D:\Tools\NanaZip\NanaZipC.exe`;
    case 'pick_program':
      return String.raw`C:\Program Files\Typora\Typora.exe`;
    case 'refresh_app_catalog': {
      // ↻ un-hides removed scanned apps; removed user apps stay deleted.
      const restored = c.hiddenAppIds.filter((id) => mockRes.catalog.some((x) => x.id === id)).length;
      c.hiddenAppIds = [];
      return { total: MOCK_NAMES.length + MOCK_FILLER.length, win32: 15 + MOCK_FILLER.length, uwp: 5, shell: 0, restored };
    }
    case 'set_all_apps_sort':
      c.allAppsSort = a.sort;
      return mockState2();
    case 'remove_app_from_all': {
      if (a.id.startsWith('sys-')) throw new Error(en ? 'System tools are managed in System Tools' : '系统工具请在「系统工具」中管理');
      const inCatalog = mockRes.catalog.some((x) => x.id === a.id);
      c.customApps = c.customApps.filter((x) => x.id !== a.id);
      if (inCatalog && !c.hiddenAppIds.includes(a.id)) c.hiddenAppIds.push(a.id);
      pruneEverywhere(a.id);
      return mockState2();
    }
    case 'upsert_custom_system_tool': {
      const name = (a.name || '').trim();
      const target = (a.target || '').trim().replace(/^"|"$/g, '');
      if (!name || !target) throw new Error(en ? 'Name and target path or command are required' : '请填写名称和目标路径或命令');
      let id = a.id;
      const fields = { name, target, args: (a.args || '').trim(), keywords: a.keywords || [] };
      if (id) Object.assign(c.customSystemTools.find((x) => x.id === id), fields);
      else {
        id = `sys-custom-${(Date.now() & 0xffffffff).toString(16).padStart(8, '0')}`;
        c.customSystemTools.push({ id, ...fields });
      }
      if (a.subgroupId != null) moveItem(SYS_ID, id, a.subgroupId || null);
      return mockState2();
    }
    case 'delete_custom_system_tool':
      c.customSystemTools = c.customSystemTools.filter((x) => x.id !== a.id);
      pruneEverywhere(a.id);
      return mockState2();
    case 'pick_system_tool_file':
      return String.raw`C:\Tools\Sysinternals\procexp64.exe`;
    case 'launch_drawer_app':
      return 'launched';
    case 'set_language':
      c.language = a.language;
      mockRes.lang = mockLangOf(a.language);
      return structuredClone(c);
    case 'pick_and_pin_folder':
    case 'pick_and_pin_file': {
      const folder = cmd === 'pick_and_pin_folder';
      const id = `${folder ? 'dir' : 'file'}-${Date.now()}`;
      if (folder) mockRes.folders.push(entryOf([id, String.raw`E:\Media\Music-${mockRes.folders.length}`], true));
      else mockRes.files.push(entryOf([id, String.raw`E:\Media\cover-art-${mockRes.files.length}.jpg`, 640_000], false));
      if (a.subgroupId) moveItem(folder ? 'folders' : 'files', id, a.subgroupId);
      return mockState2();
    }
    case 'remove_pinned_resource':
      if (a.kind === 'folder') mockRes.folders = mockRes.folders.filter((x) => x.id !== a.id);
      else mockRes.files = mockRes.files.filter((x) => x.id !== a.id);
      pruneRes();
      return mockState2();
    case 'reorder_pinned_resources':
      if (a.kind === 'folder') mockRes.folders = reorder(mockRes.folders, a.from, a.to);
      else mockRes.files = reorder(mockRes.files, a.from, a.to);
      return mockState2();
    case 'open_pinned_resource':
    case 'reveal_pinned_resource':
    case 'open_resource_in_terminal':
    case 'open_resource_in_vscode':
      if (!resList(a.kind).find((x) => x.id === a.id)?.exists) throw new Error(mockRes.lang === 'en-US' ? 'Missing' : '文件不存在');
      return null;
    case 'get_drawer_state':
      return mockState2();
    case 'set_drawer_active_category':
      if (a.id) c.lastCategory = a.id;
      return null;
    case 'copy_resource_path':
      return mockRes.lang === 'en-US' ? 'Path copied' : '已复制路径';
    default:
      return null;
  }
}

let bridge = null;
function backend() {
  if (!bridge) {
    bridge = IS_TAURI
      ? Promise.all([import('@tauri-apps/api/core'), import('@tauri-apps/api/event')]).then(([core, event]) => ({ invoke: core.invoke, listen: event.listen }))
      : Promise.resolve({
          invoke: async (cmd, args) => {
            console.info('[drawer mock]', cmd, args);
            return mockInvoke(cmd, args);
          },
          listen: async () => () => {},
        });
  }
  return bridge;
}

export async function call(cmd, args) {
  try {
    return { ok: true, value: await (await backend()).invoke(cmd, args) };
  } catch (e) {
    console.warn(`[drawer] ${cmd} failed:`, e);
    return { ok: false, error: String(e?.message || e) };
  }
}

/**
 * Drawer state owned by Rust: `drawer-open` delivers a full snapshot (then we
 * report `drawer_ready(token)` so the hidden window is shown already painted),
 * `drawer-state` refreshes it, `drawer-icons` patches icon URLs in batches.
 */
export function useDrawerState() {
  const [state, setState] = useState(() => {
    if (IS_TAURI) return null;
    const s = mockState();
    mockCfg = s.config;
    mockRes = { lang: s.lang, folders: s.folders, files: s.files, catalog: s.apps.filter((a) => a.kind !== 'custom') };
    return structuredClone(s);
  });
  const [openCount, setOpenCount] = useState(0);
  const [toast, setToast] = useState(null);
  /** An external (Explorer) drag is over the drawer → drop-zone hint. */
  const [dragOver, setDragOver] = useState(false);
  /** Last landed external drop `{ folders, files, apps, n }` (view auto-switch). */
  const [dropped, setDropped] = useState(null);
  const toastTimer = useRef(0);
  const langRef = useRef('zh-CN');
  langRef.current = state?.lang ?? 'zh-CN';

  const showToast = useCallback((msg) => {
    if (!msg) return;
    clearTimeout(toastTimer.current);
    setToast({ msg, n: Date.now() });
    toastTimer.current = setTimeout(() => setToast(null), 2600);
  }, []);

  useEffect(() => {
    if (!IS_TAURI) return undefined;
    let alive = true;
    const offs = [];
    backend().then(async (b) => {
      offs.push(
        await b.listen(EVT.open, (e) => {
          const s = e.payload;
          flushSync(() => {
            setState(s);
            // Entrance + reset only on closed -> open (an open drawer refreshing
            // or switching to Settings never re-animates / closes menus).
            if (s?.animate !== false) setOpenCount((n) => n + 1);
          });
          // Painted (flushSync + one frame) → Rust may show the window.
          requestAnimationFrame(() => call('drawer_ready', { token: s.token }));
        }),
      );
      offs.push(await b.listen(EVT.state, (e) => setState((prev) => ({ ...e.payload, view: prev?.view ?? null }))));
      offs.push(
        await b.listen(EVT.icons, (e) => {
          const map = e.payload || {};
          setState((prev) => (prev ? { ...prev, apps: prev.apps.map((a) => (map[a.id] ? { ...a, icon: map[a.id] } : a)) } : prev));
        }),
      );
      offs.push(await b.listen(EVT.toast, (e) => showToast(String(e.payload))));
      // Resource thumbnails rendered on the context STA: `{ id: url }`.
      offs.push(
        await b.listen(EVT.thumbs, (e) => {
          const map = e.payload || {};
          const patch = (list) => list?.map((r) => (map[r.id] ? { ...r, thumb: map[r.id] } : r));
          setState((prev) => (prev ? { ...prev, folders: patch(prev.folders), files: patch(prev.files) } : prev));
        }),
      );
      // Background jobs also raise a Windows toast; an open drawer echoes the end state.
      offs.push(
        await b.listen(EVT.job, (e) => {
          const j = e.payload;
          const t = createTranslator(langRef.current);
          if (j?.status === 'Done') showToast(t('job.done', { label: j.label }));
          else if (j?.status === 'Error') showToast(t('job.failed', { label: j.label, error: j.error }));
        }),
      );
      offs.push(await b.listen(EVT.dragOver, (e) => setDragOver(!!e.payload)));
      // The mini player moved / resized itself: keep Settings in sync.
      offs.push(await b.listen('player-config-changed', (e) => setState((prev) => (prev && e.payload ? { ...prev, config: { ...prev.config, player: e.payload } } : prev))));
      // v3.2: the taskbar bar changed its own settings (Alt-drag / right-click menu).
      offs.push(await b.listen('taskbar-bar-config-changed', (e) => setState((prev) => (prev && e.payload?.taskbarBar ? { ...prev, config: { ...prev.config, taskbarBar: e.payload.taskbarBar, edgeTriggerEnabled: e.payload.edgeTriggerEnabled } } : prev))));
      offs.push(await b.listen(EVT.dropped, (e) => setDropped({ ...(e.payload || {}), n: Date.now() })));
      offs.push(
        await b.listen(EVT.closed, () => {
          setDragOver(false);
          setOpenCount((n) => n + 1);
        }),
      );
      if (!alive) offs.forEach((u) => u());
      const r = await call('get_drawer_state');
      if (alive && r.ok && r.value) setState((prev) => prev ?? r.value);
    });
    return () => {
      alive = false;
      offs.forEach((u) => u());
    };
  }, [showToast]);

  /** Runs a config-editing command and adopts the returned config. */
  const editConfig = useCallback(
    async (cmd, args) => {
      const r = await call(cmd, args);
      if (r.ok && r.value) setState((prev) => (prev ? { ...prev, config: r.value } : prev));
      else if (!r.ok) showToast(r.error);
      return r;
    },
    [showToast],
  );

  /** Runs a command that returns a full `DrawerState` (Resource Drawer edits). */
  const editResources = useCallback(
    async (cmd, args) => {
      const r = await call(cmd, args);
      if (r.ok && r.value) setState((prev) => (prev ? { ...prev, ...r.value, view: prev.view, token: prev.token } : prev));
      else if (!r.ok) showToast(r.error);
      return r;
    },
    [showToast],
  );
  /** Settings → 语言 / Language: Rust re-resolves `auto` and pushes `drawer-state`. */
  const setLanguage = useCallback(
    async (language) => {
      const r = await call('set_language', { language });
      if (!r.ok) return showToast(r.error);
      // Tauri: the `drawer-state` push carries the new `lang` + renamed system tools.
      if (!IS_TAURI) {
        const lang = mockRes.lang;
        setState((prev) => (prev ? { ...prev, config: r.value, lang, apps: mockApps() } : prev));
      } else setState((prev) => (prev ? { ...prev, config: r.value } : prev));
      return undefined;
    },
    [showToast],
  );

  const setView = useCallback((view) => setState((prev) => (prev ? { ...prev, view } : prev)), []);
  /** Optimistic config patch (e.g. 全部应用 sort) before Rust confirms. */
  const patchConfig = useCallback((patch) => setState((prev) => (prev ? { ...prev, config: { ...prev.config, ...patch } } : prev)), []);
  const setPinnedOpen = useCallback((pinned) => {
    setState((prev) => (prev ? { ...prev, pinnedOpen: pinned } : prev));
    call('set_drawer_pinned_open', { pinned });
  }, []);
  const setContextMenu = useCallback(
    async (patch) => {
      const r = await call('set_context_settings', { patch });
      if (r.ok && r.value) {
        const { interceptExplorerRclick, ...flags } = r.value;
        setState((prev) => (prev ? { ...prev, config: { ...prev.config, contextMenu: { ...prev.config.contextMenu, ...flags, interceptExplorer: interceptExplorerRclick } } } : prev));
      } else if (!r.ok) showToast(r.error);
    },
    [showToast],
  );
  const refresh = useCallback(async () => {
    setState((prev) => (prev ? { ...prev, scanning: true } : prev));
    const r = await call('refresh_app_catalog');
    setState((prev) => (prev ? { ...prev, scanning: false, catalogStats: r.ok ? r.value : prev.catalogStats } : prev));
    // Tauri pushes `drawer-state` after the scan; the preview re-reads it.
    if (r.ok && !IS_TAURI) setState((prev) => (prev ? { ...prev, ...mockState2(), view: prev.view, token: prev.token } : prev));
    const t = createTranslator(langRef.current);
    if (r.ok) showToast(r.value?.restored > 0 ? t('toast.restored', { n: r.value.restored }) : t('toast.refreshed', r.value));
    else showToast(r.error);
    return r.ok ? r.value : null;
  }, [showToast]);

  // Browser preview only: simulate the Rust drag events (`__drawerMock.dragOver(true)`).
  useEffect(() => {
    if (IS_TAURI) return undefined;
    window.__drawerMock = { dragOver: (v) => setDragOver(!!v), dropped: (c) => setDropped({ ...c, n: Date.now() }) };
    return () => delete window.__drawerMock;
  }, []);

  return { state, openCount, toast, showToast, editConfig, editResources, setLanguage, setView, setPinnedOpen, setContextMenu, refresh, dragOver, dropped, patchConfig, ALL_ID };
}

/**
 * Pointer-driven reordering (HTML5 drag & drop is off: the window takes OS
 * drops for `.lnk` / `.exe`). Items carry `data-reorder-index` inside the
 * container; a 5px threshold separates a drag from a click.
 */
export function usePointerReorder(onMove, { axis = 'both', enabled = true } = {}) {
  const [drag, setDragState] = useState(null); // { from, over }
  const dragRef = useRef(null);
  const setDrag = useCallback((d) => {
    dragRef.current = d;
    setDragState(d);
  }, []);
  const start = useRef(null);
  const suppressClick = useRef(false);

  const onPointerDown = useCallback(
    (e, index) => {
      if (!enabled || e.button !== 0) return;
      start.current = { x: e.clientX, y: e.clientY, index, id: e.pointerId, el: e.currentTarget, active: false };
    },
    [enabled],
  );

  useEffect(() => {
    const move = (e) => {
      const s = start.current;
      if (!s || e.pointerId !== s.id) return;
      if (!s.active) {
        const dx = e.clientX - s.x;
        const dy = e.clientY - s.y;
        if ((axis === 'y' ? Math.abs(dy) : Math.hypot(dx, dy)) < 5) return;
        s.active = true;
        try {
          s.el.setPointerCapture(s.id);
        } catch {
          /* element gone */
        }
      }
      const hit = document.elementFromPoint(e.clientX, e.clientY)?.closest('[data-reorder-index]');
      const over = hit && hit.parentElement === s.el.parentElement ? Number(hit.dataset.reorderIndex) : null;
      setDrag({ from: s.index, over: over ?? s.index });
    };
    const up = (e) => {
      const s = start.current;
      if (!s || e.pointerId !== s.id) return;
      start.current = null;
      if (s.active) {
        suppressClick.current = true;
        setTimeout(() => (suppressClick.current = false), 0);
        const d = dragRef.current;
        setDrag(null);
        if (d && d.over != null && d.over !== d.from) onMove(d.from, d.over);
      }
    };
    const cancel = () => {
      start.current = null;
      setDrag(null);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', cancel);
    window.addEventListener('blur', cancel);
    return () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', cancel);
      window.removeEventListener('blur', cancel);
    };
  }, [axis, onMove, setDrag]);

  return { drag, onPointerDown, wasDrag: () => suppressClick.current };
}
