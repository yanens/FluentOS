// Pure Smart Capsule model: payload (from Rust `ContextPayload`) → header,
// top icon bar and context-aware smart actions. Icons are string keys mapped
// to lucide components in SmartCapsuleMenu.jsx, so this file stays testable
// under plain `node --test`.

import { createTranslator } from '../i18n/index.js';

const KINDS = ['image', 'archive', 'folder', 'text', 'other', 'multi', 'empty'];
/** Localized kind names (`kindLabel(p.lang)`). */
export const kindLabel = (lang) => Object.fromEntries(KINDS.map((k) => [k, createTranslator(lang)(`kind.${k}`)]));
const tr = (p) => createTranslator(p?.lang);

export function formatSize(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return '';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v >= 100 ? Math.round(v) : v.toFixed(1).replace(/\.0$/, '')} ${units[i]}`;
}

/** 刚刚 / 5 分钟前 / 3 小时前 / 昨天 / 2026年12月3日 (or the English forms). */
export function formatWhen(ms, now = Date.now(), lang) {
  if (!ms) return '';
  const t = createTranslator(lang);
  const d = Math.max(0, now - ms);
  if (d < 60_000) return t('when.justNow');
  if (d < 3_600_000) return t('when.minutes', { n: Math.floor(d / 60_000) });
  if (d < 86_400_000) return t('when.hours', { n: Math.floor(d / 3_600_000) });
  if (d < 2 * 86_400_000) return t('when.yesterday');
  const x = new Date(ms);
  return t('when.date', { y: x.getFullYear(), m: x.getMonth() + 1, d: x.getDate(), mon: t.month(x.getMonth()) });
}

const baseName = (p) => (p || '').replace(/[\\/]+$/, '').split(/[\\/]/).pop() || p || '';

export function header(p, now = Date.now()) {
  const t = tr(p);
  const tg = p.target;
  if (p.count > 1) return { icon: 'files', title: t('cap.selected', { n: p.count }), subtitle: t('cap.in', { dir: baseName(tg.parentDir) }) };
  if (p.primary) {
    const m = p.primary;
    const meta = m.isDir ? [t('cap.folder'), formatWhen(m.modifiedMs, now, p.lang)] : [formatSize(m.size), formatWhen(m.modifiedMs, now, p.lang)];
    return { icon: p.kind, title: m.name, subtitle: meta.filter(Boolean).join(' · '), thumb: p.thumb || null };
  }
  if (tg.type === 'desktopEmpty') return { icon: 'desktop', title: t('cap.desktop'), subtitle: t('cap.desktopSub') };
  return { icon: 'folder', title: baseName(tg.dir) || tg.dir, subtitle: tg.dir };
}

/** v3.4 "New file" picker (Rust `NewFileKind`): id = the `newFile` action's arg. */
export const NEW_FILE_TYPES = [
  { id: 'txt', label: 'TXT', ext: '.txt', tone: 'slate' },
  { id: 'md', label: 'MD', ext: '.md', tone: 'blue' },
  { id: 'xlsx', label: 'Excel', ext: '.xlsx', tone: 'green' },
  { id: 'docx', label: 'Word', ext: '.docx', tone: 'indigo' },
  { id: 'pptx', label: 'PPT', ext: '.pptx', tone: 'orange' },
];

/** Top icon action bar. */
export function topActions(p) {
  const t = tr(p);
  const b = (id, extra = {}) => ({ id, label: t(`act.${id}`), icon: id, action: id, ...extra });
  if (p.count === 0) return [b('paste', { disabled: !p.hasClipboardFiles }), b('newFolder'), b('newFile', { expandable: true }), b('refresh'), b('properties')];
  const out = [];
  if (p.count === 1) out.push(b('open'));
  out.push(b('copy'), b('cut'));
  if (p.count === 1) out.push(b('rename'));
  out.push(b('delete', { danger: true }));
  if (p.count === 1) out.push(b('properties'));
  return out;
}

/** Row click = Windows path; pills pick backslash or slash explicitly. */
const copyPath = (t) => ({
  id: 'copyPath',
  label: t('act.copyPath'),
  icon: 'copyPath',
  action: 'copyPath',
  arg: 'win',
  pills: [
    { id: 'win', label: 'Win \\', title: t('act.copyAs', { fmt: 'Win \\' }), action: 'copyPath', arg: 'win' },
    { id: 'unix', label: 'Unix /', title: t('act.copyAs', { fmt: 'Unix /' }), action: 'copyPath', arg: 'unix' },
  ],
});
/** v4.2: 批量重命名 (N 项) — any selection of 2+ items. */
export function batchRenameRow(p) {
  const t = tr(p);
  return { id: 'batchRename', label: t('act.batchRename', { n: p.count }), sub: t('act.batchRenameSub'), icon: 'batchRename', action: 'batchRename' };
}
const runAsAdmin = (t) => ({ id: 'runAsAdmin', label: t('act.runAsAdmin'), sub: t('act.runAsAdminSub'), icon: 'admin', action: 'runAsAdmin' });

/** 固定到资源抽屉 (single file / folder); 已固定 when it already is. */
export function pinRow(p) {
  const t = tr(p);
  return p.pinned
    ? { id: 'pinResource', label: t('act.pinned'), sub: t('act.pinnedSub'), icon: 'pinned', disabled: true }
    : { id: 'pinResource', label: t('act.pin'), sub: t('act.pinSub'), icon: 'pin', action: 'pinResource' };
}

/** Built-in section switches (missing = on, for older payloads). */
export function switches(p) {
  const m = p.menu || {};
  const on = (v) => v !== false;
  return { editors: on(m.showImageEditors), image: on(m.showImageTools), archive: on(m.showArchiveTools), dev: on(m.showDevTools) };
}
const openWith = (t) => ({ id: 'openWith', label: t('act.openWith'), icon: 'openWith', action: 'openWith' });
const archiver = (p) => {
  const engine = tr(p)('builtinEngine');
  return { compressBy: engine, compressExt: 'zip', extractBy: engine, extractExts: ['zip', 'tar', 'tar.gz', 'tgz'], ...(p.archiver || {}) };
};

/** 压缩为 .7z · 使用 7-Zip (from Settings → 压缩与解压). */
export function compressRow(p, count = 1) {
  const t = tr(p);
  const a = archiver(p);
  const label = count > 1 ? t('act.compressN', { n: count, ext: a.compressExt }) : t('act.compress', { ext: a.compressExt });
  return { id: 'compress', label, sub: t('act.compressSub', { by: a.compressBy }), icon: 'compress', action: 'compress' };
}

const CONVERT_TARGETS = [
  { id: 'png', label: 'PNG', exts: ['png'] },
  { id: 'jpeg', label: 'JPG', exts: ['jpg', 'jpeg', 'jfif'] },
  { id: 'webp', label: 'WebP', exts: ['webp'] },
];

/** 智能解压 row: enabled when the configured archiver reads it and no entry is unsafe. */
export function extractRow(p) {
  const t = tr(p);
  const a = p.archive;
  if (!a) {
    const exts = archiver(p).extractExts.map((e) => `.${e}`).join(' ');
    return { id: 'smartExtract', label: t('act.extract'), sub: t('act.extractSupports', { exts }), icon: 'extract', action: 'smartExtract', disabled: true };
  }
  return { id: 'smartExtract', label: t('act.extract'), sub: a.subtitle, icon: 'extract', action: 'smartExtract', disabled: !!a.unsafeEntry };
}

/**
 * Context-aware smart actions. A row with `pills` and no `action` is a
 * chooser; a row with both runs `action` on click and offers pill variants.
 * (No "Show in Explorer": the menu already opens inside Explorer / the desktop.)
 */
export function smartActions(p) {
  const t = tr(p);
  const sw = switches(p);
  const rows = [];
  const pin = p.count === 1 && p.primary ? [pinRow(p)] : [];
  const terminal = { id: 'terminal', label: t('act.terminal'), icon: 'terminal', action: 'terminal' };
  switch (p.kind) {
    case 'image':
      if (sw.editors && p.editors?.length) {
        rows.push({
          id: 'editors',
          label: t('act.openInEditor'),
          icon: 'editor',
          editors: true,
          pills: p.editors.map((e) => ({ id: e.id, label: e.name, title: t('act.openWithApp', { name: e.name }), icon: e.icon, action: 'editor', arg: e.id })),
        });
      } else rows.push(openWith(t));
      if (sw.image && p.imageCopyable) {
        const ext = p.primary?.ext || '';
        rows.push({ id: 'copyImage', label: t('act.copyImage'), sub: t('act.copyImageSub'), icon: 'copyImage', action: 'copyImage' });
        rows.push({ id: 'convert', label: t('act.convert'), icon: 'convert', pills: CONVERT_TARGETS.filter((x) => !x.exts.includes(ext)).map((x) => ({ id: x.id, label: x.label, action: 'convert', arg: x.id })) });
        rows.push({ id: 'resize', label: t('act.resize'), icon: 'resize', pills: [{ id: 'half', label: '50%', action: 'resize', arg: 'half' }, { id: '1080', label: t('act.fit1080'), action: 'resize', arg: '1080' }] });
      }
      rows.push(copyPath(t), ...pin);
      break;
    case 'archive':
      if (sw.archive) rows.push(extractRow(p));
      rows.push(copyPath(t), ...pin);
      break;
    case 'folder':
      if (sw.dev) {
        rows.push(terminal);
        if (p.vscode) rows.push({ id: 'vscode', label: t('act.vscode'), icon: 'vscode', action: 'vscode' });
      }
      rows.push(...pin);
      if (sw.archive) rows.push(compressRow(p));
      rows.push(copyPath(t));
      break;
    case 'text':
    case 'other':
      if (p.elevatable) rows.push(runAsAdmin(t));
      rows.push(copyPath(t));
      if (p.textCopyable) rows.push({ id: 'copyText', label: t('act.copyText'), sub: t('act.copyTextSub'), icon: 'copyText', action: 'copyText' });
      rows.push(...pin);
      if (sw.archive) rows.push(compressRow(p));
      rows.push(openWith(t));
      break;
    case 'multi':
      if (p.count >= 2) rows.push(batchRenameRow(p));
      if (sw.archive) rows.push(compressRow(p, p.count));
      rows.push({ ...copyPath(t), label: t('act.copyAllPaths') });
      break;
    default: {
      // Empty desktop / folder area.
      const desktop = p.target.type === 'desktopEmpty';
      if (sw.dev) rows.push(terminal);
      if (desktop) {
        rows.push({ id: 'display', label: t('act.display'), icon: 'display', action: 'displaySettings' });
        rows.push({ id: 'personalize', label: t('act.personalize'), icon: 'personalize', action: 'personalization' });
        // v4-Step 1: Rust reports the native icons' visibility (`desktopIconsVisible`).
        const hidden = p.desktopIconsVisible === false;
        rows.push({ id: 'toggleDesktopIcons', label: t(hidden ? 'act.showDesktopIcons' : 'act.hideDesktopIcons'), icon: hidden ? 'eye' : 'eyeOff', action: 'toggleDesktopIcons' });
      } else rows.push(copyPath(t));
    }
  }
  if (p.canPlayInMiniPlayer && p.count > 0) rows.unshift(playRow(p));
  return rows;
}

/** v3.1: 在迷你播放器中播放 (Rust sets `canPlayInMiniPlayer` for selections holding local audio / video). */
export function playRow(p) {
  const t = tr(p);
  return { id: 'playInMiniPlayer', label: t('act.playInMiniPlayer'), sub: t('act.playInMiniPlayerSub'), icon: 'play', action: 'playInMiniPlayer' };
}

/** User-defined actions that matched this target (Rust filtered them). */
export function customActions(p) {
  return (p.customActions || []).map((a) => ({ id: `custom-${a.id}`, label: a.label, icon: 'custom', image: a.icon || null, action: 'custom', arg: a.id }));
}

/** The escape hatch, always last. */
export function nativeRow(p) {
  const t = tr(p);
  return p.nativeMenu ? { id: 'native', label: t('act.native'), sub: t('act.nativeSub'), icon: 'native', action: 'nativeMenu' } : null;
}

export function sectionLabel(p) {
  const t = tr(p);
  return p.count === 0 ? t(p.target.type === 'desktopEmpty' ? 'sec.desktop' : 'sec.folder') : t('sec.smart', { kind: t(`kind.${KINDS.includes(p.kind) ? p.kind : 'other'}`) });
}
