import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createTranslator, DICTS } from '../i18n/index.js';
import { NEW_FILE_TYPES, compressRow, pinRow, customActions, extractRow, formatSize, formatWhen, header, nativeRow, sectionLabel, smartActions, switches, topActions } from './capsuleLogic.js';

const NOW = Date.UTC(2026, 11, 3, 12, 0, 0);
const base = { token: 1, count: 1, hasClipboardFiles: false, textCopyable: false, imageCopyable: false, editors: [], vscode: false, nativeMenu: true };
const file = (name, extra = {}) => ({
  ...base,
  target: { type: 'files', paths: [`C:\\D\\${name}`], parentDir: 'C:\\D', source: { type: 'explorer' } },
  primary: { name, path: `C:\\D\\${name}`, isDir: false, ext: name.split('.').pop(), size: 1_840_000, modifiedMs: NOW - 5 * 60_000 },
  ...extra,
});
const ids = (rows) => rows.map((r) => r.id);

test('formatting helpers', () => {
  assert.equal(formatSize(512), '512 B');
  assert.equal(formatSize(1_840_000), '1.8 MB');
  assert.equal(formatSize(2048), '2 KB');
  assert.equal(formatWhen(NOW - 20_000, NOW), '刚刚');
  assert.equal(formatWhen(NOW - 5 * 60_000, NOW), '5 分钟前');
  assert.equal(formatWhen(NOW - 3 * 3_600_000, NOW), '3 小时前');
  assert.equal(formatWhen(NOW - 30 * 3_600_000, NOW), '昨天');
  assert.match(formatWhen(Date.UTC(2026, 0, 15, 12), NOW), /^2026年1月1[45]日$/);
});

test('image: editors as pills, copy image, path', () => {
  const p = file('Shot.png', { kind: 'image', imageCopyable: true, editors: [{ id: 'a', name: 'Paint', icon: null }, { id: 'b', name: 'Photos', icon: 'http://x' }] });
  const rows = smartActions(p);
  assert.deepEqual(ids(rows), ['editors', 'copyImage', 'convert', 'resize', 'copyPath', 'pinResource']);
  assert.deepEqual(rows.map((r) => r.label), ['用编辑器打开', '复制图片', '转换格式', '调整尺寸', '复制路径', '固定到资源抽屉']);
  assert.deepEqual(rows[3].pills.map((x) => x.label), ['50%', '适配 1080p']);
  assert.deepEqual(rows[0].pills.map((x) => [x.label, x.action, x.arg]), [['Paint', 'editor', 'a'], ['Photos', 'editor', 'b']]);
  // Convert never offers the current format.
  assert.deepEqual(rows[2].pills.map((x) => [x.action, x.arg]), [['convert', 'jpeg'], ['convert', 'webp']]);
  assert.deepEqual(rows[3].pills.map((x) => x.arg), ['half', '1080']);
  assert.deepEqual(ids(topActions(p)), ['open', 'copy', 'cut', 'rename', 'delete', 'properties']);
  assert.deepEqual(topActions(p).map((a) => a.label), ['打开', '复制', '剪切', '重命名', '删除', '属性']);
  assert.equal(header(p, NOW).subtitle, '1.8 MB · 5 分钟前');
  assert.equal(sectionLabel(p), '智能操作 · 图片');
  // No editors registered → Open With… fallback.
  assert.equal(smartActions(file('x.heic', { kind: 'image' }))[0].id, 'openWith');
});

test('archive: Smart Extract uses the inspected layout subtitle', () => {
  const archive = { format: 'zip', layout: { type: 'looseRoot', count: 18, filesOnly: true }, entries: 18, unsafeEntry: null, subtitle: '18 个文件 · 解压到 design-system/' };
  const rows = smartActions(file('design-system.zip', { kind: 'archive', archive }));
  assert.deepEqual(ids(rows), ['smartExtract', 'copyPath', 'pinResource']);
  assert.equal(rows[0].label, '智能解压');
  assert.equal(rows[0].disabled, false);
  assert.equal(rows[0].sub, '18 个文件 · 解压到 design-system/');
  // Unsupported by the built-in engine (7z / rar) → disabled with the supported list.
  const off = smartActions(file('pack.7z', { kind: 'archive', archive: null }))[0];
  assert.equal(off.disabled, true);
  assert.equal(off.sub, '支持 .zip .tar .tar.gz .tgz');
  // With 7-Zip configured the payload carries a .7z inspection → enabled.
  const seven = { format: 'sevenZ', layout: { type: 'singleRootFolder', name: 'pack' }, entries: 3, unsafeEntry: null, subtitle: '1 个文件夹 · 直接解压' };
  assert.equal(extractRow(file('pack.7z', { kind: 'archive', archive: seven })).disabled, false);
  assert.equal(smartActions(file('evil.zip', { kind: 'archive', archive: { ...archive, unsafeEntry: '../x' } }))[0].disabled, true);
});

test('folder: terminal + VS Code only when detected', () => {
  const f = file('Projects', { kind: 'folder', primary: { name: 'Projects', path: 'C:\\D\\Projects', isDir: true, ext: '', size: 0, modifiedMs: NOW } });
  assert.deepEqual(ids(smartActions(f)), ['terminal', 'pinResource', 'compress', 'copyPath']);
  assert.deepEqual(ids(smartActions({ ...f, vscode: true })), ['terminal', 'vscode', 'pinResource', 'compress', 'copyPath']);
  assert.deepEqual(smartActions({ ...f, vscode: true }).map((r) => r.label).slice(0, 2), ['在终端打开', '用 VS Code 打开']);
  assert.equal(header(f, NOW).subtitle, '文件夹 · 刚刚');
});

test('text: copy text content only when copyable', () => {
  assert.deepEqual(ids(smartActions(file('notes.md', { kind: 'text', textCopyable: true }))), ['copyPath', 'copyText', 'pinResource', 'compress', 'openWith']);
  assert.deepEqual(ids(smartActions(file('big.log', { kind: 'text' }))), ['copyPath', 'pinResource', 'compress', 'openWith']);
});

test('multi-selection: copy/cut/delete only, no rename', () => {
  const p = { ...file('a.png'), kind: 'multi', count: 3, primary: null };
  assert.deepEqual(ids(topActions(p)), ['copy', 'cut', 'delete']);
  assert.equal(header(p, NOW).title, '已选 3 项');
  assert.deepEqual(ids(smartActions(p)), ['batchRename', 'compress', 'copyPath']);
  assert.equal(smartActions(p)[1].label, '将 3 项压缩为 .zip');
});

test('native escape hatch is a separate last row', () => {
  assert.equal(nativeRow(file('a.txt', { kind: 'text' })).label, '更多原生选项...');
  assert.equal(nativeRow(file('a.txt', { kind: 'text', nativeMenu: false })), null);
});

test('copy path: row copies Windows, pills offer Win \ and Unix /', () => {
  const row = smartActions(file('notes.md', { kind: 'text' })).find((r) => r.id === 'copyPath');
  assert.deepEqual([row.action, row.arg], ['copyPath', 'win']);
  assert.deepEqual(row.pills.map((x) => [x.action, x.arg]), [['copyPath', 'win'], ['copyPath', 'unix']]);
  const multi = smartActions({ ...file('a.png'), kind: 'multi', count: 3, primary: null }).find((r) => r.id === 'copyPath');
  assert.equal(multi.label, '复制全部路径');
  assert.equal(multi.pills.length, 2);
});

test('run as administrator only for elevatable files', () => {
  assert.equal(smartActions(file('setup.exe', { kind: 'other', elevatable: true }))[0].id, 'runAsAdmin');
  assert.equal(smartActions(file('setup.exe', { kind: 'other', elevatable: true }))[0].label, '以管理员身份运行');
  assert.ok(!ids(smartActions(file('readme.md', { kind: 'text' }))).includes('runAsAdmin'));
});

test('built-in section switches hide their rows', () => {
  const menu = { showImageEditors: false, showImageTools: false, showArchiveTools: false, showDevTools: false };
  const img = file('Shot.png', { kind: 'image', imageCopyable: true, editors: [{ id: 'a', name: 'Paint' }], menu });
  assert.deepEqual(ids(smartActions(img)), ['openWith', 'copyPath', 'pinResource']);
  const folder = file('P', { kind: 'folder', vscode: true, menu, primary: { name: 'P', path: 'C:\D\P', isDir: true, ext: '', size: 0, modifiedMs: NOW } });
  assert.deepEqual(ids(smartActions(folder)), ['pinResource', 'copyPath']);
  assert.deepEqual(ids(smartActions(file('a.zip', { kind: 'archive', menu }))), ['copyPath', 'pinResource']);
  assert.deepEqual(switches({}), { editors: true, image: true, archive: true, dev: true });
});

test('custom actions become rows that send only their id', () => {
  const p = file('a.md', { kind: 'text', customActions: [{ id: 'ca-1', label: '用 Cursor 打开', icon: 'http://i/1' }, { id: 'ca-2', label: 'Typora', icon: null }] });
  assert.deepEqual(customActions(p).map((r) => [r.label, r.action, r.arg, r.image]), [['用 Cursor 打开', 'custom', 'ca-1', 'http://i/1'], ['Typora', 'custom', 'ca-2', null]]);
  assert.deepEqual(customActions(file('b.md', { kind: 'text' })), []);
});

test('empty desktop: paste gated on clipboard files', () => {
  const p = { ...base, count: 0, kind: 'empty', primary: null, target: { type: 'desktopEmpty', dir: 'C:\\Users\\u\\Desktop' } };
  const top = topActions(p);
  assert.deepEqual(ids(top), ['paste', 'newFolder', 'newFile', 'refresh', 'properties']);
  assert.equal(top[2].expandable, true);
  assert.equal(top[0].disabled, true);
  assert.equal(topActions({ ...p, hasClipboardFiles: true })[0].disabled, false);
  assert.deepEqual(ids(smartActions(p)), ['terminal', 'display', 'personalize', 'toggleDesktopIcons']);
  assert.equal(sectionLabel(p), '桌面操作');
  assert.equal(header(p).title, '桌面');
  assert.deepEqual(topActions(p).map((a) => a.label), ['粘贴', '新建文件夹', '新建文件', '刷新', '属性']);
  assert.equal(topActions({ ...p, lang: 'en-US' })[2].label, 'New file');
  // Empty Explorer folder.
  const f = { ...p, target: { type: 'emptyDir', dir: 'D:\\Work\\Repo', source: { type: 'explorer' } } };
  assert.equal(header(f).title, 'Repo');
  assert.deepEqual(ids(smartActions(f)), ['terminal', 'copyPath']);
});

test('v4.2 Polish 1: no dual-pane row anywhere', () => {
  const folder = file('P', { kind: 'folder', primary: { name: 'P', path: 'C:\\D\\P', isDir: true, ext: '', size: 0, modifiedMs: NOW } });
  const empty = { ...base, count: 0, kind: 'empty', primary: null, target: { type: 'emptyDir', dir: '', source: { type: 'explorer' } } };
  for (const p of [folder, empty, { ...folder, lang: 'en-US' }]) assert.ok(!ids(smartActions(p)).includes('dualPane'));
  for (const lang of ['zh-CN', 'en-US']) assert.equal(createTranslator(lang)('act.dualPane'), 'act.dualPane', `${lang} key removed`);
});

test('v4.2 batch rename row for 2+ items', () => {
  const p = (count, lang) => ({ ...file('a.png'), kind: 'multi', count, primary: null, lang });
  const row = smartActions(p(4)).find((r) => r.id === 'batchRename');
  assert.deepEqual([row.action, row.icon, row.label], ['batchRename', 'batchRename', '批量重命名 (4 项)']);
  assert.equal(smartActions(p(2, 'en-US'))[0].label, 'Batch Rename (2)');
  assert.ok(!ids(smartActions(file('a.png', { kind: 'image' }))).includes('batchRename'), 'single file: native rename (F2)');
  const desktop = { ...p(3), target: { type: 'files', paths: ['a', 'b', 'c'], parentDir: 'C:\\U\\Desktop', source: { type: 'desktop' } } };
  assert.equal(smartActions(desktop)[0].id, 'batchRename', 'desktop selections too');
});

test('compress label follows Settings → 压缩与解压', () => {
  assert.deepEqual([compressRow(file('a.txt')).label, compressRow(file('a.txt')).sub], ['压缩为 .zip', '使用 内置引擎 · 不覆盖已有文件']);
  const seven = file('a.txt', { archiver: { compressBy: '7-Zip', compressExt: '7z', extractBy: '7-Zip', extractExts: ['zip', '7z', 'rar'] } });
  assert.deepEqual([compressRow(seven).label, compressRow(seven).sub], ['压缩为 .7z', '使用 7-Zip · 不覆盖已有文件']);
  assert.equal(extractRow({ ...seven, kind: 'archive', archive: null }).sub, '支持 .zip .7z .rar');
});

test('no "Show in Explorer" and no English remnants in any context', () => {
  const contexts = [
    file('Shot.png', { kind: 'image', imageCopyable: true, editors: [{ id: 'a', name: 'Paint' }] }),
    file('a.zip', { kind: 'archive', archive: null }),
    file('P', { kind: 'folder', vscode: true, primary: { name: 'P', path: 'C:/D/P', isDir: true, ext: '', size: 0, modifiedMs: NOW } }),
    file('a.md', { kind: 'text', textCopyable: true }),
    file('setup.exe', { kind: 'other', elevatable: true }),
    { ...file('a.png'), kind: 'multi', count: 3, primary: null },
    { ...base, count: 0, kind: 'empty', primary: null, target: { type: 'desktopEmpty', dir: 'C:/Users/u/Desktop' } },
    { ...base, count: 0, kind: 'empty', primary: null, target: { type: 'emptyDir', dir: 'D:/Work/Repo' } },
  ];
  // Allowed Latin tokens: brands / formats / keys.
  const allowed = /VS Code|UTF-8|UAC|Windows|Shift|KB|PNG|JPG|WebP|Win|Unix|1080p|\.[a-z0-9.]+/g;
  for (const p of contexts) {
    const texts = [
      ...topActions(p).map((a) => a.label),
      ...smartActions(p).flatMap((r) => [r.label, r.sub, ...(r.pills || []).filter(() => !r.editors).map((x) => x.label)]),
      nativeRow(p).label,
      nativeRow(p).sub,
      sectionLabel(p),
      p.target.type === 'desktopEmpty' || p.count > 1 ? header(p, NOW).title : '', // other titles are file names
    ].filter(Boolean);
    assert.ok(!smartActions(p).some((r) => r.id === 'reveal' || /explorer|资源管理器/i.test(r.label)), `reveal row in ${p.kind}`);
    for (const t of texts) assert.ok(!/[A-Za-z]{2,}/.test(t.replace(allowed, '')), `English remnant in ${p.kind}: "${t}"`);
  }
});

test('pin to Resource Drawer: single item only, 已固定 when pinned', () => {
  const p = file('notes.md', { kind: 'text' });
  assert.deepEqual([pinRow(p).label, pinRow(p).action, !!pinRow(p).disabled], ['固定到资源抽屉', 'pinResource', false]);
  const pinned = pinRow({ ...p, pinned: true });
  assert.deepEqual([pinned.label, pinned.disabled, pinned.action], ['已固定', true, undefined]);
  assert.equal(pinRow({ ...p, lang: 'en-US', pinned: true }).label, 'Pinned');
  assert.equal(pinRow({ ...p, lang: 'en-US' }).label, 'Pin to Resource Drawer');
  assert.ok(!ids(smartActions({ ...file('a.png'), kind: 'multi', count: 3, primary: null })).includes('pinResource'));
  assert.ok(!ids(smartActions({ ...base, count: 0, kind: 'empty', primary: null, target: { type: 'desktopEmpty', dir: 'C:/U/Desktop' } })).includes('pinResource'));
});

test('English capsule: every label translated, no Chinese anywhere', () => {
  const en = { lang: 'en-US' };
  const contexts = [
    file('Shot.png', { ...en, kind: 'image', imageCopyable: true, editors: [{ id: 'a', name: 'Paint' }] }),
    file('a.zip', { ...en, kind: 'archive', archive: null }),
    file('P', { ...en, kind: 'folder', vscode: true, primary: { name: 'P', path: 'C:/D/P', isDir: true, ext: '', size: 0, modifiedMs: NOW } }),
    file('a.md', { ...en, kind: 'text', textCopyable: true }),
    file('setup.exe', { ...en, kind: 'other', elevatable: true }),
    { ...file('a.png'), ...en, kind: 'multi', count: 3, primary: null },
    { ...base, ...en, count: 0, kind: 'empty', primary: null, target: { type: 'desktopEmpty', dir: 'C:/Users/u/Desktop' } },
    { ...base, ...en, count: 0, kind: 'empty', primary: null, target: { type: 'emptyDir', dir: 'D:/Work/Repo' } },
  ];
  for (const p of contexts) {
    const texts = [
      ...topActions(p).map((a) => a.label),
      ...smartActions(p).flatMap((r) => [r.label, r.sub, ...(r.pills || []).map((x) => x.label), ...(r.pills || []).map((x) => x.title)]),
      nativeRow(p).label,
      nativeRow(p).sub,
      sectionLabel(p),
      header(p, NOW).title,
      header(p, NOW).subtitle,
    ].filter(Boolean);
    for (const t of texts) assert.ok(!/[\u4e00-\u9fff]/.test(t), `Chinese remnant in ${p.kind}: "${t}"`);
  }
  const img = contexts[0];
  assert.deepEqual(topActions(img).map((a) => a.label), ['Open', 'Copy', 'Cut', 'Rename', 'Delete', 'Properties']);
  assert.equal(sectionLabel(img), 'Smart actions · Image');
  assert.equal(header({ ...img, primary: { ...img.primary, modifiedMs: NOW - 5 * 60_000 } }, NOW).subtitle, '1.8 MB · 5 min ago');
  assert.deepEqual([compressRow(img).label, compressRow(img).sub], ['Compress to .zip', 'Using Built-in engine · never overwrites']);
  assert.equal(header(contexts[5], NOW).title, '3 items selected');
  assert.equal(formatWhen(Date.UTC(2026, 0, 15, 12), NOW, 'en-US').replace(/1[45]/, 'X'), 'Jan X, 2026');
  assert.equal(formatWhen(NOW - 30 * 3_600_000, NOW, 'en-US'), 'yesterday');
});

test('i18n: zh-CN and en-US dictionaries have identical keys and placeholders', async () => {
  const { placeholders } = await import('../i18n/index.js');
  const zh = DICTS['zh-CN'];
  const en = DICTS['en-US'];
  assert.deepEqual(Object.keys(zh).sort(), Object.keys(en).sort());
  for (const k of Object.keys(zh)) {
    assert.ok(zh[k] && en[k], `empty value for ${k}`);
    if (k !== 'when.date') assert.deepEqual(placeholders(zh[k]), placeholders(en[k]), `placeholders differ for ${k}`); // dates order fields per language
    if (k !== 'lang.zh') assert.ok(!/[\u4e00-\u9fff]/.test(en[k]), `Chinese in en-US ${k}: ${en[k]}`);
  }
  const t = createTranslator('en-US');
  assert.equal(t('cap.selected', { n: 4 }), '4 items selected');
  assert.equal(createTranslator('zh-CN')('cap.selected', { n: 4 }), '已选 4 项');
  assert.equal(createTranslator(undefined)('act.copy'), '复制');
  assert.equal(createTranslator('en-GB')('act.copy'), 'Copy');
  assert.equal(t('no.such.key'), 'no.such.key');
  // v3.1-Polish 4: Stop playback, both languages.
  assert.equal(createTranslator('zh-CN')('pl.stop'), '停止播放');
  assert.equal(t('pl.stop'), 'Stop');
  assert.equal(createTranslator('zh-CN')('pl.stopped'), '已停止');
  assert.equal(t('pl.stopped'), 'Stopped');
  // v3.2: taskbar launcher & playback bar switch, both languages.
  assert.equal(createTranslator('zh-CN')('set.taskbarBar'), '任务栏常驻入口与播放状态条');
  assert.equal(t('set.taskbarBar'), 'Taskbar launcher & playback bar');
  assert.match(createTranslator('zh-CN')('set.taskbarBarSub'), /Alt \+ 拖动/);
  assert.match(t('set.taskbarBarSub'), /Alt \+ drag/);
});

test('v3.1: Play in Mini Player row for media files only (zh-CN + en-US)', () => {
  const song = file('Song.mp3', { kind: 'other', canPlayInMiniPlayer: true });
  const rows = smartActions(song);
  assert.equal(rows[0].id, 'playInMiniPlayer');
  assert.equal(rows[0].label, '在迷你播放器中播放');
  assert.equal(rows[0].action, 'playInMiniPlayer');
  assert.equal(rows[0].icon, 'play');
  const en = smartActions({ ...song, lang: 'en-US' });
  assert.equal(en[0].label, 'Play in Mini Player');
  assert.equal(en[0].sub, 'Adds to the queue and plays now');
  // Mixed multi-select with at least one media file.
  const multi = { ...base, count: 3, kind: 'multi', canPlayInMiniPlayer: true, target: { type: 'files', paths: [String.raw`C:\a.mp4`, String.raw`C:\b.txt`, String.raw`C:\c.png`], parentDir: 'C:' } };
  assert.equal(smartActions(multi)[0].id, 'playInMiniPlayer');
  // Non-media files (Rust leaves the flag false) and older payloads never show it.
  for (const lang of ['zh-CN', 'en-US']) {
    assert.ok(!smartActions(file('notes.txt', { kind: 'text', lang, canPlayInMiniPlayer: false })).some((r) => r.id === 'playInMiniPlayer'));
    assert.ok(!smartActions(file('pic.png', { kind: 'image', lang })).some((r) => r.id === 'playInMiniPlayer'));
  }
});

test('v3.4 new-file picker: five types, ids match the Rust NewFileKind', () => {
  assert.deepEqual(NEW_FILE_TYPES.map((x) => x.label), ['TXT', 'MD', 'Excel', 'Word', 'PPT']);
  assert.deepEqual(NEW_FILE_TYPES.map((x) => x.id), ['txt', 'md', 'xlsx', 'docx', 'pptx']);
  for (const x of NEW_FILE_TYPES) assert.equal(x.ext, `.${x.id}`);
  assert.equal(new Set(NEW_FILE_TYPES.map((x) => x.tone)).size, 5);
  // Only empty space offers it (a selection gets open / copy / cut …).
  assert.ok(!ids(topActions(file('a.txt', { kind: 'text' }))).includes('newFile'));
});

test('v4-Step 1: desktop smart actions hide / show the native icons', () => {
  const p = { ...base, count: 0, kind: 'empty', primary: null, target: { type: 'desktopEmpty', dir: 'C:/Users/u/Desktop' } };
  const row = (q) => smartActions(q).find((r) => r.id === 'toggleDesktopIcons');
  // Visible (and older payloads without the field) → hide.
  for (const q of [p, { ...p, desktopIconsVisible: true }]) {
    assert.deepEqual([row(q).label, row(q).icon, row(q).action], ['隐藏桌面图标', 'eyeOff', 'toggleDesktopIcons']);
  }
  assert.deepEqual([row({ ...p, desktopIconsVisible: false }).label, row({ ...p, desktopIconsVisible: false }).icon], ['显示桌面图标', 'eye']);
  assert.equal(row({ ...p, lang: 'en-US' }).label, 'Hide desktop icons');
  assert.equal(row({ ...p, lang: 'en-US', desktopIconsVisible: false }).label, 'Show desktop icons');
  // Never on files, folders or a folder background.
  for (const q of [
    file('a.png', { kind: 'image' }),
    file('Docs', { kind: 'folder' }),
    { ...base, count: 0, kind: 'empty', primary: null, target: { type: 'emptyDir', dir: 'C:/U/Docs', source: { type: 'explorer' } } },
  ]) {
    assert.ok(!ids(smartActions({ ...q, desktopIconsVisible: false })).includes('toggleDesktopIcons'), q.kind);
  }
});
