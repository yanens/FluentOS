import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createTranslator } from '../i18n/index.js';
import { ALL_ID, FILES_ID, FOLDERS_ID, PINNED_ID, SYS_ID, UNGROUPED, appsForCategory, groupOf, moveToGroupItem, partitionView, subgroupScope, badgeLabel, categoryName, resourceMenu, shortPath, unifiedSearch, fuzzyScore, gridColumns, keywordScore, monogram, moveFocus, railEntries, reorder, searchApps, tileMenu, viewAfterDrop, sortAllApps, sysToolMenu, parseAliases, isLocalTarget, taskbarPinItem, enterTarget, powerStep, TASKBAR_MODES, HYGIENE_KEYS, SHELL_HYGIENE_KEYS, EXPLORER_HYGIENE_KEYS, hygieneCount, hygieneSummary, legacyScancodeBanner, taskbarSummary, desktopSummary, ctxSummary, generalSummary } from './drawerLogic.js';

const app = (id, name, extra = {}) => ({ id, name, kind: 'win32', running: false, exePath: `C:\\${name}.exe`, ...extra });
const APPS = [
  app('vsc', 'Visual Studio Code'),
  app('vs', 'Visual Studio 2022'),
  app('ps', 'Adobe Photoshop 2025'),
  app('ff', 'Firefox', { running: true }),
  app('fe', 'File Explorer'),
  app('calc', 'Calculator', { kind: 'uwp', exePath: null, aumid: 'Microsoft.WindowsCalculator!App' }),
  app('wx', '微信'),
];
const CONFIG = {
  pinnedAppIds: ['ff', 'gone', 'vsc'],
  categories: [
    { id: 'dev', name: '开发', icon: 'code', appIds: ['vsc', 'vs'] },
    { id: 'games', name: '游戏', icon: 'gamepad-2', appIds: [] },
  ],
};
const names = (xs) => xs.map((a) => a.name);

test('fuzzy tiers: exact > prefix > words > initials > substring > subsequence', () => {
  assert.equal(fuzzyScore('Firefox', 'firefox'), 1000);
  assert.ok(fuzzyScore('Firefox', 'fire') > fuzzyScore('Visual Studio Code', 'vis code'));
  assert.ok(fuzzyScore('Visual Studio Code', 'vis code') > fuzzyScore('Visual Studio Code', 'vsc'));
  assert.ok(fuzzyScore('Visual Studio Code', 'vsc') > fuzzyScore('Adobe Photoshop 2025', 'shop'));
  assert.ok(fuzzyScore('Adobe Photoshop 2025', 'shop') > fuzzyScore('Calculator', 'clcltr'));
  assert.equal(fuzzyScore('Calculator', 'xyz'), null);
  assert.equal(fuzzyScore('Calculator', ''), 0);
  assert.equal(fuzzyScore('微信', '微'), 900 - 1 / 10);
});

test('searchApps ranks best first and ignores blank queries', () => {
  assert.deepEqual(searchApps(APPS, '   '), []);
  assert.deepEqual(names(searchApps(APPS, 'vsc')).slice(0, 1), ['Visual Studio Code']);
  assert.deepEqual(names(searchApps(APPS, 'visual')), ['Visual Studio 2022', 'Visual Studio Code']);
  assert.deepEqual(names(searchApps(APPS, 'f')).slice(0, 2), ['Firefox', 'File Explorer']); // running first on ties
  assert.equal(searchApps(APPS, 'e', 2).length, 2);
});

test('category views keep the user order and skip uninstalled ids', () => {
  assert.deepEqual(names(appsForCategory(APPS, CONFIG, PINNED_ID)), ['Firefox', 'Visual Studio Code']);
  assert.deepEqual(names(appsForCategory(APPS, CONFIG, 'dev')), ['Visual Studio Code', 'Visual Studio 2022']);
  assert.deepEqual(appsForCategory(APPS, CONFIG, 'missing'), []);
  assert.equal(appsForCategory(APPS, CONFIG, ALL_ID)[0].name, 'Adobe Photoshop 2025');
});

test('rail: 常用, user categories, 全部应用 (N) with live counts', () => {
  const r = railEntries(APPS, CONFIG);
  assert.deepEqual(r.map((e) => [e.id, e.count, e.fixed]), [
    [PINNED_ID, 2, true],
    [FOLDERS_ID, 0, true],
    [FILES_ID, 0, true],
    ['dev', 2, false],
    ['games', 0, false],
    [ALL_ID, 7, true],
  ]);
});

test('grid columns + keyboard navigation clamp at the edges', () => {
  assert.equal(gridColumns('Left'), 4);
  assert.equal(gridColumns('Right'), 4);
  assert.equal(gridColumns('Top'), 5);
  assert.equal(moveFocus(0, 'ArrowRight', 10, 4), 1);
  assert.equal(moveFocus(0, 'ArrowLeft', 10, 4), 0);
  assert.equal(moveFocus(1, 'ArrowDown', 10, 4), 5);
  assert.equal(moveFocus(7, 'ArrowDown', 10, 4), 7); // no row below col 3
  assert.equal(moveFocus(5, 'ArrowUp', 10, 4), 1);
  assert.equal(moveFocus(9, 'ArrowRight', 10, 4), 9);
  assert.equal(moveFocus(4, 'End', 10, 4), 9);
  assert.equal(moveFocus(4, 'Home', 10, 4), 0);
  assert.equal(moveFocus(0, 'ArrowDown', 0, 4), -1);
});

test('reorder moves and clamps', () => {
  assert.deepEqual(reorder(['a', 'b', 'c'], 0, 2), ['b', 'c', 'a']);
  assert.deepEqual(reorder(['a', 'b', 'c'], 2, 0), ['c', 'a', 'b']);
  assert.deepEqual(reorder(['a', 'b', 'c'], 1, 99), ['a', 'c', 'b']);
  assert.deepEqual(reorder(['a', 'b'], 5, 0), ['a', 'b']);
});

test('tile menu labels follow running / pinned / category state', () => {
  const ff = APPS[3];
  const m = tileMenu(ff, CONFIG, PINNED_ID);
  const label = (id) => m.find((x) => x.id === id);
  assert.equal(label('open').label, '切换窗口');
  assert.equal(label('pin').label, '取消固定');
  assert.ok(label('remove'));
  assert.equal(label('addTo').submenu.length, 2);
  const calc = tileMenu(APPS[5], CONFIG, ALL_ID);
  assert.equal(calc.find((x) => x.id === 'open').label, '打开');
  assert.equal(calc.find((x) => x.id === 'pin').label, '固定到常用');
  assert.equal(calc.find((x) => x.id === 'admin').disabled, true);
  assert.equal(calc.find((x) => x.id === 'reveal').disabled, true);
  assert.ok(!calc.find((x) => x.id === 'remove'));
  // "Remove" only where the app actually is.
  assert.ok(!tileMenu(APPS[2], CONFIG, 'dev').find((x) => x.id === 'remove'));
  assert.ok(tileMenu(APPS[1], CONFIG, 'dev').find((x) => x.id === 'remove'));
});

test('monogram', () => {
  assert.equal(monogram('Visual Studio Code'), 'V');
  assert.equal(monogram('微信'), '微');
  assert.equal(monogram('7-Zip'), '7');
});

const sys = (key, name, exePath, keywords) => ({ id: `sys-${key}`, name, kind: 'system', running: false, exePath, keywords });
const TOOLS = [
  sys('pwsh', 'PowerShell 7', 'C:/Program Files/PowerShell/7/pwsh.exe', ['pwsh', 'ps7', 'powershell']),
  sys('regedit', '注册表编辑器', 'C:/Windows/regedit.exe', ['regedit', 'registry', 'zcb']),
  sys('services', '服务管理', 'C:/Windows/System32/services.msc', ['services', 'fw']),
  sys('gpedit', '本地组策略', 'C:/Windows/System32/gpedit.msc', ['gpedit', 'policy', 'zcl']),
  sys('env', '环境变量', 'C:/Windows/System32/rundll32.exe', ['env', 'path', 'hjbl']),
  sys('network', '网络设置', 'ms-settings:network', ['network', 'wifi', 'wl']),
];

test('searchApps matches system tool command aliases and Chinese names', () => {
  const all = [...APPS, ...TOOLS];
  assert.deepEqual(names(searchApps(all, 'regedit')).slice(0, 1), ['注册表编辑器']);
  assert.deepEqual(names(searchApps(all, 'pwsh')).slice(0, 1), ['PowerShell 7']);
  assert.deepEqual(names(searchApps(all, 'gpedit')), ['本地组策略']);
  assert.deepEqual(names(searchApps(all, 'services')), ['服务管理']);
  assert.deepEqual(names(searchApps(all, 'env')).slice(0, 1), ['环境变量']);
  assert.deepEqual(names(searchApps(all, '注册表')), ['注册表编辑器']);
  assert.deepEqual(names(searchApps(all, 'zcb')), ['注册表编辑器'], 'pinyin initials');
  assert.equal(keywordScore(['regedit'], 'reg'), 870 - 4 / 10, 'alias prefix');
  assert.equal(keywordScore(['regedit'], 'e'), null, 'single letters only match names');
  assert.equal(keywordScore(undefined, 'x'), null);
});

test('系统工具 is its own rail entry, out of 全部应用, pinnable and elevatable', () => {
  const all = [...APPS, ...TOOLS];
  const rail = railEntries(all, CONFIG);
  assert.deepEqual(rail.map((e) => e.id), [PINNED_ID, FOLDERS_ID, FILES_ID, 'dev', 'games', SYS_ID, ALL_ID]);
  assert.deepEqual(rail.map((e) => e.section), ['quick', 'quick', 'quick', 'cats', 'cats', 'system', 'system']);
  assert.deepEqual([rail[5].name, rail[5].icon, rail[5].count, rail[6].count], ['系统工具', 'sliders-horizontal', TOOLS.length, APPS.length]);
  assert.deepEqual(names(appsForCategory(all, CONFIG, SYS_ID)), TOOLS.map((t) => t.name), 'curated order');
  assert.ok(!appsForCategory(all, CONFIG, ALL_ID).some((a) => a.kind === 'system'));
  assert.deepEqual(names(appsForCategory(all, { ...CONFIG, pinnedAppIds: ['sys-pwsh'] }, PINNED_ID)), ['PowerShell 7']);
  assert.equal(railEntries(APPS, CONFIG).some((e) => e.id === SYS_ID), false, 'hidden when none resolved');
  const m = (a) => Object.fromEntries(tileMenu(a, CONFIG, SYS_ID).filter((x) => x.id).map((x) => [x.id, x]));
  assert.equal(m(TOOLS[1]).admin.disabled, false, 'regedit → 以管理员身份运行');
  assert.equal(m(TOOLS[3]).admin.disabled, false, 'gpedit.msc elevates');
  assert.equal(m(TOOLS[5]).admin.disabled, true, 'ms-settings pages cannot elevate');
  assert.equal(m(TOOLS[5]).reveal, undefined, 'ms-settings pages have no file to show');
  assert.equal(m(TOOLS[1]).remove, undefined, 'nothing to remove from the virtual category');
  assert.equal(m(TOOLS[1]).pin.label, '固定到常用');
});

const en = createTranslator('en-US');
const FOLDERS = [
  { id: 'dir-1', name: 'Projects', path: String.raw`D:\Work\Projects`, isDir: true, exists: true },
  { id: 'dir-2', name: 'Downloads', path: String.raw`C:\Users\you\Downloads`, isDir: true, exists: true },
];
const FILES = [
  { id: 'file-1', name: 'Roadmap.pdf', path: String.raw`D:\Docs\Roadmap.pdf`, ext: 'pdf', exists: true },
  { id: 'file-2', name: 'old-notes.md', path: String.raw`D:\gone\old-notes.md`, ext: 'md', exists: false },
];

test('unified search: apps, folders, files and system tools with type badges', () => {
  const all = [...APPS, ...TOOLS];
  assert.deepEqual(unifiedSearch(all, FOLDERS, FILES, '  '), []);
  const r = unifiedSearch(all, FOLDERS, FILES, 'proj');
  assert.deepEqual([r[0].type, r[0].item.id], ['folder', 'dir-1']);
  assert.deepEqual(unifiedSearch(all, FOLDERS, FILES, 'roadmap').map((x) => [x.type, x.item.id]), [['file', 'file-1']]);
  assert.deepEqual(unifiedSearch(all, FOLDERS, FILES, 'regedit').map((x) => x.type).slice(0, 1), ['system']);
  assert.deepEqual(unifiedSearch(all, FOLDERS, FILES, 'firefox').map((x) => x.type), ['app']);
  // Path tail matches too ("docs" → the file in D:\Docs).
  assert.ok(unifiedSearch(all, FOLDERS, FILES, 'docs').some((x) => x.item.id === 'file-1'));
  // Mixed: "d" hits apps, folders and files; every result carries a known type.
  const mixed = unifiedSearch(all, FOLDERS, FILES, 'do');
  assert.ok(['app', 'folder', 'file', 'system'].every((t) => !mixed.length || mixed.every((x) => ['app', 'folder', 'file', 'system'].includes(x.type))));
  assert.ok(mixed.some((x) => x.type === 'folder') && mixed.some((x) => x.type === 'app'));
  assert.deepEqual(['app', 'folder', 'file', 'system'].map((t) => badgeLabel(t)), ['应用', '文件夹', '文件', '系统']);
  assert.deepEqual(['app', 'folder', 'file', 'system'].map((t) => badgeLabel(t, en)), ['App', 'Folder', 'File', 'System']);
  assert.equal(unifiedSearch(all, FOLDERS, FILES, 'e', 3).length, 3);
});

test('English rail, starter names follow language until renamed, resource menus', () => {
  const rail = railEntries(APPS, CONFIG, en, { folders: FOLDERS, files: FILES });
  assert.deepEqual(rail.map((e) => e.name), ['Favorites', 'Folders', 'Files', 'Development', 'Games', 'All Apps']);
  assert.deepEqual([rail[1].count, rail[2].count], [2, 2]);
  assert.equal(categoryName({ id: 'dev', name: '开发' }, en), 'Development');
  assert.equal(categoryName({ id: 'dev', name: 'Development' }), '开发');
  assert.equal(categoryName({ id: 'dev', name: '前端' }, en), '前端', 'renamed starters keep the user name');
  assert.equal(categoryName({ id: 'cat-9', name: 'Work' }), 'Work');
  const m = tileMenu(APPS[3], CONFIG, PINNED_ID, en);
  assert.deepEqual(m.filter((x) => x.id).map((x) => x.label), ['Switch to window', 'New window', 'Run as administrator', 'Unpin', 'Pin to taskbar', 'Add to category', 'Remove from this category', 'Open file location']);
  assert.deepEqual(m.find((x) => x.id === 'addTo').submenu.map((c) => c.name), ['Development', 'Games']);
  const fm = resourceMenu(FOLDERS[0], 'folder', en);
  assert.deepEqual(fm.filter((x) => x.id).map((x) => x.id), ['open', 'terminal', 'vscode', 'copyPath', 'copyUnix', 'unpin']);
  assert.deepEqual(resourceMenu(FOLDERS[0], 'folder').filter((x) => x.id).map((x) => x.label), ['打开', '在终端打开', '用 VS Code 打开', '复制路径', '复制路径（Unix /）', '取消固定']);
  const gone = resourceMenu(FILES[1], 'file', en);
  assert.deepEqual(gone.filter((x) => x.id).map((x) => [x.id, !!x.disabled]), [['open', true], ['reveal', true], ['copyPath', false], ['copyUnix', false], ['unpin', false]]);
  assert.ok(!resourceMenu(FOLDERS[0], 'folder', en, { vscode: false }).some((x) => x.id === 'vscode'));
  assert.equal(shortPath(String.raw`C:\Users\you\Work\Site`), String.raw`…\Work\Site`);
  assert.equal(shortPath(String.raw`D:\Docs`), String.raw`D:\Docs`);
});

// ── sub-groups ────────────────────────────────────────────────────────────
const res = (id, path, isDir) => ({ id, path, name: path.split('\\').pop(), isDir, exists: true });
const SG_FOLDERS = [res('dir-1', String.raw`C:\Users\you\Desktop`, true), res('dir-2', String.raw`D:\Work\Projects`, true), res('dir-3', String.raw`D:\Archive\Photos`, true)];
const SG_FILES = [res('file-1', String.raw`D:\Docs\Roadmap.pdf`, false), res('file-2', String.raw`D:\Docs\Budget.xlsx`, false)];
const GROUPED = {
  pinnedAppIds: [],
  categories: [
    {
      id: 'dev', name: '开发', icon: 'code', appIds: ['ff'],
      subgroups: [
        { id: 'sg-1', name: 'Editors', collapsed: false, itemIds: ['vsc', 'vs', 'gone'] },
        { id: 'sg-2', name: 'Design', collapsed: true, itemIds: ['ps'] },
      ],
    },
    { id: 'games', name: '游戏', icon: 'gamepad-2', appIds: ['calc'] },
  ],
  folderGroups: [{ id: 'sg-1', name: 'Work', collapsed: true, itemIds: ['dir-2', 'dir-404'] }],
  fileGroups: [
    { id: 'sg-1', name: 'Docs', collapsed: false, itemIds: ['file-2'] },
    { id: 'sg-2', name: 'Empty', collapsed: false, itemIds: [] },
  ],
};

test('sub-group partitioning: app category = ungrouped + groups, total counts all', () => {
  const v = partitionView('dev', GROUPED, { apps: APPS });
  assert.deepEqual(names(v.ungrouped), ['Firefox']);
  assert.deepEqual(v.groups.map((g) => [g.name, g.collapsed, names(g.items)]), [['Editors', false, ['Visual Studio Code', 'Visual Studio 2022']], ['Design', true, ['Adobe Photoshop 2025']]]);
  assert.equal(v.total, 4, 'unknown ids skipped');
  // Category without sub-groups → flat (zero groups).
  const flat = partitionView('games', GROUPED, { apps: APPS });
  assert.deepEqual([names(flat.ungrouped), flat.groups.length], [['Calculator'], 0]);
  // appsForCategory / rail count / tile menu all see grouped apps too.
  assert.deepEqual(names(appsForCategory(APPS, GROUPED, 'dev')), ['Firefox', 'Visual Studio Code', 'Visual Studio 2022', 'Adobe Photoshop 2025']);
  assert.equal(railEntries(APPS, GROUPED).find((e) => e.id === 'dev').count, 4);
  const menu = tileMenu(APPS[2], GROUPED, 'dev');
  assert.equal(menu.find((i) => i.id === 'addTo').submenu.find((c) => c.id === 'dev').has, true);
  assert.ok(menu.some((i) => i.id === 'remove'), 'grouped app is removable from its category');
});

test('sub-group partitioning: folders and files keep pinned order for ungrouped', () => {
  const f = partitionView(FOLDERS_ID, GROUPED, { folders: SG_FOLDERS, files: SG_FILES });
  assert.deepEqual(f.ungrouped.map((r) => r.id), ['dir-1', 'dir-3']);
  assert.deepEqual(f.groups.map((g) => g.items.map((r) => r.id)), [['dir-2']]);
  assert.equal(f.total, 3);
  const fl = partitionView(FILES_ID, GROUPED, { folders: SG_FOLDERS, files: SG_FILES });
  assert.deepEqual([fl.ungrouped.map((r) => r.id), fl.groups.map((g) => g.items.length), fl.total], [['file-1'], [1, 0], 2]);
  assert.deepEqual(
    [subgroupScope(GROUPED, FOLDERS_ID), subgroupScope(GROUPED, FILES_ID), subgroupScope(GROUPED, 'dev'), subgroupScope(GROUPED, PINNED_ID), subgroupScope(GROUPED, ALL_ID)],
    ['folders', 'files', 'dev', null, null],
  );
  // Configs from before sub-groups render flat.
  assert.deepEqual(partitionView(FOLDERS_ID, {}, { folders: SG_FOLDERS }).groups, []);
  assert.equal(partitionView('dev', CONFIG, { apps: APPS }).total, 2);
});

test('move-to-group menu: lists groups, marks the current one, offers Ungrouped', () => {
  const t = createTranslator('en-US');
  const inGroup = moveToGroupItem(GROUPED, 'dev', 'vsc', t);
  assert.equal(inGroup.label, 'Move to Group');
  assert.deepEqual(inGroup.submenu.map((c) => [c.id, !!c.has]), [['sg-1', true], ['sg-2', false], [UNGROUPED, false]]);
  assert.equal(inGroup.submenu.at(-1).name, 'Move to Ungrouped');
  const loose = moveToGroupItem(GROUPED, 'dev', 'ff', t);
  assert.ok(!loose.submenu.some((c) => c.id === UNGROUPED), 'already ungrouped');
  assert.equal(moveToGroupItem(GROUPED, 'games', 'calc', t), null, 'no sub-groups → no submenu');
  assert.equal(groupOf(GROUPED, FILES_ID, 'file-2'), 'sg-1');
  assert.equal(groupOf(GROUPED, FILES_ID, 'file-1'), null);
  // Resource menus get it too (before Unpin); tile menus in All Apps don't.
  const rm = resourceMenu(SG_FILES[0], 'file', t, { config: GROUPED });
  assert.deepEqual(rm.slice(-3).map((i) => i.id ?? 'sep'), ['moveTo', 'sep', 'unpin']);
  assert.ok(!tileMenu(APPS[0], GROUPED, ALL_ID, t).some((i) => i.id === 'moveTo'));
  assert.ok(tileMenu(APPS[0], GROUPED, 'dev', t).some((i) => i.id === 'moveTo'));
});

test('global search still finds items inside collapsed sub-groups', () => {
  // `Design` (Photoshop) and `Work` (Projects) are collapsed; search ignores grouping.
  const hits = unifiedSearch(APPS, SG_FOLDERS, SG_FILES, 'photo');
  assert.ok(hits.some((h) => h.type === 'app' && h.item.id === 'ps'));
  assert.ok(hits.some((h) => h.type === 'folder' && h.item.id === 'dir-3'));
  assert.ok(unifiedSearch(APPS, SG_FOLDERS, SG_FILES, 'projects').some((h) => h.item.id === 'dir-2'));
  assert.ok(unifiedSearch(APPS, SG_FOLDERS, SG_FILES, 'budget').some((h) => h.item.id === 'file-2'));
});

test('edge drop auto-switch: only folders → 常用文件夹, only files → 常用文件, else stay', () => {
  assert.equal(viewAfterDrop('dev', { folders: 2, files: 0, apps: 0 }), FOLDERS_ID);
  assert.equal(viewAfterDrop(PINNED_ID, { folders: 0, files: 3 }), FILES_ID);
  assert.equal(viewAfterDrop(FILES_ID, { folders: 1 }), FOLDERS_ID, 'files view is unrelated to a folder drop');
  // Already there (incl. inside one of its sub-groups) → keep the view.
  assert.equal(viewAfterDrop(FOLDERS_ID, { folders: 1 }), null);
  assert.equal(viewAfterDrop(FILES_ID, { files: 2 }), null);
  // Mixed or app drops (apps land in the current category) → stay.
  assert.equal(viewAfterDrop('dev', { folders: 1, files: 1 }), null);
  assert.equal(viewAfterDrop('dev', { folders: 1, apps: 1 }), null);
  assert.equal(viewAfterDrop(ALL_ID, {}), null);
  assert.equal(viewAfterDrop(ALL_ID, undefined), null);
});

test('drop hint is localized in both languages', () => {
  assert.equal(createTranslator('zh-CN')('drop.hint'), '松手即可添加到资源抽屉');
  assert.equal(createTranslator('en-US')('drop.hint'), 'Drop here to add to Resource Drawer');
});

// ── v2-Polish 4 ───────────────────────────────────────────────────────────
const SORT_APPS = [
  { id: 'a', name: 'beta', addedMs: 0 },
  { id: 'b', name: 'Alpha', addedMs: 200 },
  { id: 'c', name: 'gamma', addedMs: 100 },
  { id: 'd', name: 'App 10', addedMs: 0 },
  { id: 'e', name: 'App 9' },
];
const ids = (l) => l.map((a) => a.id);

test('sortAllApps: name A-Z / Z-A (locale + numeric), recently added, running first', () => {
  assert.deepEqual(ids(sortAllApps(SORT_APPS, 'name_asc')), ['b', 'e', 'd', 'a', 'c'], 'App 9 before App 10');
  assert.deepEqual(ids(sortAllApps(SORT_APPS, 'name_desc')), ['c', 'a', 'd', 'e', 'b']);
  assert.deepEqual(ids(sortAllApps(SORT_APPS, 'recent_added')), ['b', 'c', 'e', 'd', 'a'], 'addedMs desc, then A-Z');
  assert.deepEqual(ids(sortAllApps(SORT_APPS, 'running_first', new Set(['a', 'd']))), ['d', 'a', 'b', 'e', 'c']);
  assert.deepEqual(ids(sortAllApps(SORT_APPS, 'bogus')), ids(sortAllApps(SORT_APPS, 'name_asc')), 'unknown → A-Z');
  assert.deepEqual(ids(SORT_APPS), ['a', 'b', 'c', 'd', 'e'], 'input untouched');
});

const SYS_APPS = [
  ...APPS,
  { id: 'sys-regedit', name: '注册表编辑器', kind: 'system', exePath: String.raw`C:\Windows\regedit.exe`, keywords: ['regedit'] },
  { id: 'sys-network', name: '网络设置', kind: 'system', exePath: 'ms-settings:network', keywords: ['network'] },
  { id: 'sys-custom-0000abcd', name: 'Event Viewer', kind: 'system', isCustomSystemTool: true, exePath: 'eventvwr.msc', keywords: ['ev', '事件', 'eventvwr.msc', 'eventvwr'] },
  { id: 'sys-custom-0000beef', name: 'ProcExp', kind: 'system', isCustomSystemTool: true, exePath: String.raw`C:\Tools\procexp64.exe`, keywords: ['procexp64.exe', 'procexp64'] },
];
const SYS_CFG = {
  pinnedAppIds: [],
  categories: [],
  customSystemTools: [{ id: 'sys-custom-0000abcd', name: 'Event Viewer', target: 'eventvwr.msc', args: '', keywords: ['ev', '事件'] }],
  systemToolGroups: [
    { id: 'sg-1', name: '运维', collapsed: true, itemIds: ['sys-custom-0000abcd', 'sys-regedit', 'sys-gone'] },
    { id: 'sg-2', name: 'Empty', collapsed: false, itemIds: [] },
  ],
};

test('系统工具 sub-groups: partition built-in + custom, release on delete', () => {
  assert.equal(subgroupScope(SYS_CFG, SYS_ID), 'sys-tools');
  const v = partitionView(SYS_ID, SYS_CFG, { apps: SYS_APPS });
  assert.deepEqual(ids(v.ungrouped), ['sys-network', 'sys-custom-0000beef'], 'curated order, grouped ones removed');
  assert.deepEqual(v.groups.map((g) => [g.name, g.collapsed, ids(g.items)]), [['运维', true, ['sys-custom-0000abcd', 'sys-regedit']], ['Empty', false, []]]);
  assert.equal(v.total, 4, 'unknown ids skipped; rail count = built-in + custom');
  assert.equal(railEntries(SYS_APPS, SYS_CFG).find((e) => e.id === SYS_ID).count, 4);
  // Deleting a group only releases its tools back to ungrouped.
  const after = partitionView(SYS_ID, { ...SYS_CFG, systemToolGroups: SYS_CFG.systemToolGroups.slice(1) }, { apps: SYS_APPS });
  assert.deepEqual(ids(after.ungrouped), ['sys-regedit', 'sys-network', 'sys-custom-0000abcd', 'sys-custom-0000beef']);
});

test('global search finds custom system tools by name, alias and target, even when collapsed', () => {
  const hit = (q) => unifiedSearch(SYS_APPS, [], [], q).find((h) => h.item.id === 'sys-custom-0000abcd');
  assert.ok(hit('Event'), 'name');
  assert.ok(hit('事件'), 'alias (group 运维 is collapsed)');
  assert.ok(hit('eventvwr'), 'target basename');
  assert.equal(hit('Event').type, 'system');
  assert.ok(unifiedSearch(SYS_APPS, [], [], 'procexp').some((h) => h.item.id === 'sys-custom-0000beef'));
});

test('系统工具 tile menu + 全部应用 removal menu', () => {
  const t = createTranslator('en-US');
  const custom = sysToolMenu(SYS_APPS.at(-2), SYS_CFG, t);
  assert.deepEqual(custom.filter((i) => i.id).map((i) => i.id), ['open', 'admin', 'pin', 'taskbarPin', 'moveTo', 'editTool', 'deleteTool']);
  assert.equal(custom.find((i) => i.id === 'deleteTool').danger, true);
  assert.ok(sysToolMenu(SYS_APPS.at(-1), SYS_CFG, t).some((i) => i.id === 'reveal'), 'local custom target → Show in Explorer');
  const builtin = sysToolMenu(SYS_APPS.find((a) => a.id === 'sys-network'), SYS_CFG, t);
  assert.ok(!builtin.some((i) => i.id === 'editTool' || i.id === 'deleteTool' || i.id === 'reveal'));
  assert.equal(builtin.find((i) => i.id === 'admin').disabled, true, 'ms-settings: cannot elevate');
  assert.deepEqual(tileMenu(SYS_APPS.at(-2), SYS_CFG, SYS_ID, t), custom, 'tileMenu delegates in 系统工具');
  // 全部应用: destructive "Remove from All Apps", never for system tools.
  const all = tileMenu(APPS[0], CONFIG, ALL_ID, t);
  assert.deepEqual(all.at(-1), { id: 'removeAll', label: 'Remove from All Apps', danger: true });
  assert.ok(!tileMenu(SYS_APPS.at(-2), SYS_CFG, ALL_ID, t).some((i) => i.id === 'removeAll'));
  assert.ok(!tileMenu(APPS[0], CONFIG, 'dev', t).some((i) => i.id === 'removeAll'));
  assert.deepEqual(parseAliases(' ev, 事件，EV ,, events '), ['ev', '事件', 'events']);
  assert.ok(isLocalTarget(String.raw`C:\x.exe`) && isLocalTarget(String.raw`\\nas\t.exe`) && !isLocalTarget('eventvwr.msc') && !isLocalTarget('ms-settings:'));
  assert.equal(viewAfterDrop(SYS_ID, { tools: 2 }), null, 'drop into 系统工具 stays');
});

test('Polish 4 strings exist in both languages', () => {
  for (const lang of ['zh-CN', 'en-US']) {
    const t = createTranslator(lang);
    for (const k of ['sort.name_asc', 'sort.recent_added', 'tile.removeAll', 'toast.restored', 'sys.addTitle', 'sys.editTitle', 'sys.target', 'sys.aliases', 'sys.delete']) assert.notEqual(t(k), k, `${lang} ${k}`);
  }
  assert.equal(createTranslator('zh-CN')('toast.restored', { n: 3 }), '已刷新应用列表，恢复 3 个系统应用');
  assert.equal(createTranslator('en-US')('sys.targetPh').split(',')[0], String.raw`C:\Tools\tool.exe`);
});

test('v4.2-Step 2: the legacy Scancode Map banner shows only while LWin→F24 is (or will be) live', () => {
  assert.equal(legacyScancodeBanner('active'), 'restore');
  assert.equal(legacyScancodeBanner('pendingEnable'), 'restore');
  assert.equal(legacyScancodeBanner('pendingDisable'), 'pending');
  for (const s of ['off', 'conflict', null, undefined, 'weird']) assert.equal(legacyScancodeBanner(s), null, String(s));
  for (const lang of ['zh-CN', 'en-US']) {
    const t = createTranslator(lang);
    for (const k of ['set.doubleCtrl', 'set.doubleCtrlSub', 'set.legacyScancode', 'set.legacyScancodeSub', 'set.legacyScancodeBtn', 'set.legacyScancodePending', 'set.quickLook', 'set.quickLookSub']) assert.notEqual(t(k), k, `${lang} ${k}`);
    for (const k of ['set.winKey', 'set.zf', 'set.zfEnable']) assert.equal(t(k), k, `${lang} ${k} removed`);
  }
  assert.equal(createTranslator('en-US')('set.doubleCtrl'), 'Double-tap Left Ctrl');
});

test('v4-Step 2: Pin to taskbar in tile menus, never for ms-settings: pages', () => {
  const t = createTranslator('en-US');
  const cfg = { ...CONFIG, taskbarPinnedAppIds: [APPS[3].id] };
  const on = tileMenu(APPS[3], cfg, PINNED_ID, t).find((x) => x.id === 'taskbarPin');
  assert.equal(on.label, 'Unpin from taskbar');
  assert.equal(on.pinned, true);
  const off = tileMenu(APPS[5], cfg, ALL_ID, t).find((x) => x.id === 'taskbarPin');
  assert.equal(off.label, 'Pin to taskbar');
  assert.equal(taskbarPinItem(APPS[5], {}, createTranslator('zh-CN')).label, '固定到任务栏');
  const settingsPage = SYS_APPS.find((a) => a.id === 'sys-network');
  assert.ok(!sysToolMenu(settingsPage, SYS_CFG, t).some((i) => i.id === 'taskbarPin'), 'ms-settings: excluded');
  assert.ok(sysToolMenu(SYS_APPS.at(-2), SYS_CFG, t).some((i) => i.id === 'taskbarPin'));
  assert.deepEqual(TASKBAR_MODES, ['full_replace', 'companion']);
});

test('v4-Step 2: Enter launches the top search result when nothing is focused', () => {
  const results = [{ type: 'app', item: APPS[0] }, { type: 'app', item: APPS[1] }];
  const base = { searching: true, resKind: null, focus: -1, inSearch: true, results, navItems: results };
  assert.deepEqual(enterTarget(base), { kind: 'result', item: results[0] });
  assert.deepEqual(enterTarget({ ...base, inSearch: false }), { kind: 'result', item: results[0] }, 'caret left the box');
  assert.deepEqual(enterTarget({ ...base, focus: 1 }), { kind: 'result', item: results[1] });
  assert.equal(enterTarget({ ...base, results: [] }), null);
  const grid = { searching: false, resKind: null, focus: -1, inSearch: false, results: [], navItems: APPS };
  assert.equal(enterTarget(grid), null, 'grid: nothing focused, not in search');
  assert.deepEqual(enterTarget({ ...grid, inSearch: true }), { kind: 'app', item: APPS[0] });
  assert.deepEqual(enterTarget({ ...grid, focus: 2 }), { kind: 'app', item: APPS[2] });
  assert.equal(enterTarget({ ...grid, resKind: 'folder', focus: 0 }), null, 'resources open from the box only');
  assert.deepEqual(enterTarget({ ...grid, resKind: 'folder', inSearch: true, navItems: FOLDERS }), { kind: 'resource', item: FOLDERS[0] });
});

test('v4-Step 2: power popover — Restart / Shut down need a second click', () => {
  assert.deepEqual(powerStep(null, 'lock'), { confirm: null, fire: 'lock' });
  assert.deepEqual(powerStep('restart', 'sleep'), { confirm: null, fire: 'sleep' });
  assert.deepEqual(powerStep(null, 'restart'), { confirm: 'restart', fire: null });
  assert.deepEqual(powerStep('restart', 'restart'), { confirm: null, fire: 'restart' });
  assert.deepEqual(powerStep('restart', 'shutdown'), { confirm: 'shutdown', fire: null }, 'switching item re-arms');
  assert.deepEqual(powerStep('shutdown', 'shutdown'), { confirm: null, fire: 'shutdown' });
  assert.deepEqual(powerStep(null, 'hibernate'), { confirm: null, fire: null });
});

test('v4-Step 2 strings exist in both languages', () => {
  const keys = ['tile.taskbarPin', 'tile.taskbarUnpin', 'foot.winSettings', 'foot.power', 'power.lock', 'power.sleep', 'power.restart', 'power.shutdown', 'power.confirmRestart', 'power.confirmShutdown', 'set.taskbarStyle', 'set.taskbarStyleHint', 'set.taskbarMode.full_replace', 'set.taskbarMode.companion', 'toast.taskbarPinned', 'toast.taskbarUnpinned'];
  for (const lang of ['zh-CN', 'en-US']) {
    const t = createTranslator(lang);
    for (const k of keys) assert.notEqual(t(k), k, `${lang} ${k}`);
  }
  assert.equal(createTranslator('zh-CN')('set.taskbarStyle'), '任务栏样式');
  assert.equal(createTranslator('en-US')('set.taskbarStyle'), 'Taskbar style');
});

test('v4-Step 3 hygiene summary counts live toggles', () => {
  assert.deepEqual(HYGIENE_KEYS, ['hideTaskbarSearch', 'hideTaskViewWidgets', 'cleanStartRecommended', 'disableStartBing', 'launchToThisPc', 'compactView', 'showFileExt', 'showHiddenFiles', 'hideGallery']);
  const zh = createTranslator('zh-CN');
  const en = createTranslator('en-US');
  assert.equal(hygieneCount(null), 0);
  assert.equal(hygieneSummary(null, zh), '默认');
  const s = { hideTaskbarSearch: true, hideTaskViewWidgets: false, cleanStartRecommended: true, disableStartBing: false, enabledCount: 2 };
  assert.equal(hygieneCount(s), 2);
  assert.equal(hygieneSummary(s, zh), '2/9 已开启');
  assert.equal(hygieneSummary(s, en), '2/9 enabled');
  assert.equal(hygieneSummary({ ...s, hideTaskbarSearch: false, cleanStartRecommended: false }, en), 'Default');
  // v4.2: the five File Explorer toggles count toward the same 9.
  const all = Object.fromEntries(HYGIENE_KEYS.map((k) => [k, true]));
  assert.equal(hygieneCount(all), 9);
  assert.equal(hygieneSummary(all, en), '9/9 enabled');
  assert.equal(hygieneSummary({ showFileExt: true, hideGallery: true, launchToThisPc: true }, zh), '3/9 已开启');
});

test('v4-Step 3 strings exist in both languages', () => {
  const keys = ['sub.hygiene', 'sum.hygieneN', 'sum.hygieneDefault', 'hyg.note', 'hyg.reset', 'toast.hygieneReset', 'toast.hygieneFailed', ...HYGIENE_KEYS.flatMap((k) => [`hyg.${k}`, `hyg.${k}Sub`])];
  for (const lang of ['zh-CN', 'en-US']) {
    const t = createTranslator(lang);
    for (const k of keys) assert.notEqual(t(k), k, `${lang} ${k}`);
  }
  assert.equal(createTranslator('zh-CN')('sub.hygiene'), 'Windows 界面净化');
  assert.equal(createTranslator('en-US')('sub.hygiene'), 'Windows UI Hygiene');
});

test('v4.2 File Explorer settings strings exist in both languages', () => {
  const keys = ['sub.explorer', 'set.explorerDoubleClickUp', 'set.explorerDoubleClickUpSub', 'hyg.explorerNote', ...EXPLORER_HYGIENE_KEYS.flatMap((k) => [`hyg.${k}`, `hyg.${k}Sub`])];
  for (const lang of ['zh-CN', 'en-US']) {
    const t = createTranslator(lang);
    for (const k of keys) assert.notEqual(t(k), k, `${lang} ${k}`);
  }
  assert.deepEqual(EXPLORER_HYGIENE_KEYS, ['launchToThisPc', 'compactView', 'showFileExt', 'showHiddenFiles', 'hideGallery']);
  assert.deepEqual(SHELL_HYGIENE_KEYS.length + EXPLORER_HYGIENE_KEYS.length, 9);
  assert.equal(createTranslator('zh-CN')('sub.explorer'), '文件资源管理器');
  assert.equal(createTranslator('en-US')('sub.explorer'), 'File Explorer');
  assert.equal(createTranslator('en-US')('hyg.launchToThisPc'), 'Open File Explorer to This PC');
});

test('Polish 2 taskbar summary across edge / taskbar / both', () => {
  const zh = createTranslator('zh-CN');
  const en = createTranslator('en-US');
  assert.equal(taskbarSummary('edge', 'Left', 'full_replace', zh), '仅侧边 · 左侧');
  assert.equal(taskbarSummary('edge', 'Top', 'companion', en), 'Edge only · Top');
  assert.equal(taskbarSummary('taskbar', 'Left', 'full_replace', zh), '仅任务栏 · 全任务栏接管');
  assert.equal(taskbarSummary('taskbar', 'Right', 'full_replace', en), 'Taskbar only · Full replacement');
  assert.equal(taskbarSummary('both', 'Left', 'full_replace', zh), '侧边 + 任务栏 · 全任务栏接管');
  assert.equal(taskbarSummary('both', 'Left', 'companion', zh), '侧边 + 任务栏 · 轻量伴侣条');
  assert.equal(taskbarSummary('both', 'Left', 'companion', en), 'Edge + Taskbar · Companion bar');
});

test('Polish 2 desktop summary combines icons + hygiene', () => {
  const zh = createTranslator('zh-CN');
  const en = createTranslator('en-US');
  const two = { hideTaskbarSearch: true, hideTaskViewWidgets: true, cleanStartRecommended: false, disableStartBing: false };
  const none = { hideTaskbarSearch: false, hideTaskViewWidgets: false, cleanStartRecommended: false, disableStartBing: false };
  assert.equal(desktopSummary(true, two, zh), '隐藏桌面图标 · 2/9 净化');
  assert.equal(desktopSummary(true, two, en), 'Icons hidden · 2/9 clean');
  assert.equal(desktopSummary(true, none, zh), '隐藏桌面图标');
  assert.equal(desktopSummary(true, null, en), 'Icons hidden');
  assert.equal(desktopSummary(false, two, zh), '2/9 已开启');
  assert.equal(desktopSummary(false, two, en), '2/9 enabled');
  assert.equal(desktopSummary(false, none, zh), '默认');
  assert.equal(desktopSummary(false, null, en), 'Default');
});

test('Polish 2 context-menu and general summaries', () => {
  const zh = createTranslator('zh-CN');
  const en = createTranslator('en-US');
  const m = { enabled: true, interceptExplorer: true, customActions: [] };
  assert.equal(ctxSummary({ ...m, enabled: false, customActions: [{}, {}] }, zh), '已暂停');
  assert.equal(ctxSummary(m, zh), '已开启');
  assert.equal(ctxSummary({ ...m, interceptExplorer: false }, en), 'Desktop only');
  assert.equal(ctxSummary({ ...m, customActions: [{}, {}] }, zh), '已开启 · 2 项自定义');
  assert.equal(ctxSummary({ ...m, customActions: [{}, {}] }, en), 'On · 2 custom');
  assert.equal(ctxSummary({ ...m, interceptExplorer: false, customActions: [{}] }, en), 'Desktop only · 1 custom');
  assert.equal(generalSummary('自动（简体中文）', true, zh), '自动（简体中文） · 开机自启');
  assert.equal(generalSummary('Auto (English)', false, en), 'Auto (English)');
  assert.equal(generalSummary('Auto (English)', true, en), 'Auto (English) · Starts with Windows');
});

test('Polish 2 settings strings exist in both languages', () => {
  const keys = ['acc.taskbar', 'acc.desktop', 'acc.player', 'acc.ctx', 'acc.archive', 'acc.general', 'sub.hygiene', 'sub.custom', 'hyg.resetSub', 'sum.iconsHidden', 'sum.iconsHiddenHyg', 'sum.custom1', 'sum.customN', 'sum.autostart'];
  for (const lang of ['zh-CN', 'en-US']) {
    const t = createTranslator(lang);
    for (const k of keys) assert.notEqual(t(k), k, `${lang} ${k}`);
  }
  for (const gone of ['acc.custom', 'acc.hygiene', 'sum.action', 'sum.actions', 'sum.edge', 'set.taskbarStyleEdge', 'set.edgeOffHint', 'set.plContextMenuOff']) {
    assert.equal(createTranslator('en-US')(gone), gone, `${gone} removed`);
  }
  assert.equal(createTranslator('zh-CN')('acc.taskbar'), '任务栏与呼出');
  assert.equal(createTranslator('en-US')('acc.desktop'), 'Desktop & Windows');
});
