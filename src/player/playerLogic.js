// Pure mini-player helpers (no React / Tauri): time formatting, queue
// navigation under list / one / shuffle, progress clamping, rate cycling,
// title cleanup and the card geometry the WebView reports to Rust.

export const RATES = [0.75, 1, 1.25, 1.5, 2];
export const REPEAT_MODES = ['list', 'one', 'shuffle'];
export const SIZE_PRESETS = { compact: 280, standard: 340, wide: 440 };
export const SIZE_KEYS = [
  ['compact', 'S'],
  ['standard', 'M'],
  ['wide', 'L'],
];
/** Logical heights (px) of the card parts. */
export const AUDIO_H = 148;
export const EMPTY_H = 150;
export const PLAYLIST_H = 220;
export const MIN_H = 128;
export const MAX_H = 2160;
export const VOLUME_STEP = 0.05;
export const SEEK_STEP = 5;

const pad = (n) => String(n).padStart(2, '0');

/** `MM:SS`, or `H:MM:SS` from one hour on. Invalid / negative → `00:00`. */
export function formatTime(sec) {
  const s = Number.isFinite(sec) && sec > 0 ? Math.floor(sec) : 0;
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return h > 0 ? `${h}:${pad(m)}:${pad(s % 60)}` : `${pad(m)}:${pad(s % 60)}`;
}

/** Position clamped into `[0, duration]` (unknown duration: only ≥ 0). */
export function clampTime(t, duration) {
  const v = Number.isFinite(t) ? Math.max(0, t) : 0;
  return Number.isFinite(duration) && duration > 0 ? Math.min(v, duration) : v;
}

/** 0–100 progress for the scrubber. */
export function progressPct(t, duration) {
  if (!Number.isFinite(duration) || duration <= 0) return 0;
  return Math.min(100, Math.max(0, (clampTime(t, duration) / duration) * 100));
}

/** Pointer fraction (0–1) → seconds. */
export const timeAtFraction = (fraction, duration) => clampTime((Number.isFinite(fraction) ? Math.min(1, Math.max(0, fraction)) : 0) * (duration || 0), duration);

export const clampVolume = (v) => Math.round(Math.min(1, Math.max(0, Number.isFinite(v) ? v : 0.7)) * 100) / 100;

/** 0.75 → 1 → 1.25 → 1.5 → 2 → 0.75 (an off-list rate restarts at 1). */
export function nextRate(rate) {
  const i = RATES.findIndex((r) => Math.abs(r - rate) < 0.001);
  return i < 0 ? 1 : RATES[(i + 1) % RATES.length];
}

export const formatRate = (r) => `${Number(r).toString()}x`;

export function nextRepeat(mode) {
  const i = REPEAT_MODES.indexOf(mode);
  return REPEAT_MODES[(i + 1) % REPEAT_MODES.length];
}

function randomOther(len, cur, rng) {
  if (len <= 1) return len === 1 ? 0 : -1;
  const r = Math.floor(rng() * (len - 1));
  return r >= cur ? r + 1 : r;
}

/**
 * Index after `cur` in a queue of `len`. `auto` = the track ended on its own:
 * repeat-one replays it; a manual "next" always moves on. List wraps around.
 */
export function nextIndex(len, cur, mode, { auto = false, rng = Math.random } = {}) {
  if (len <= 0) return -1;
  if (cur < 0 || cur >= len) return 0;
  if (mode === 'one' && auto) return cur;
  if (mode === 'shuffle') return randomOther(len, cur, rng);
  return (cur + 1) % len;
}

export function prevIndex(len, cur, mode, { rng = Math.random } = {}) {
  if (len <= 0) return -1;
  if (cur < 0 || cur >= len) return 0;
  if (mode === 'shuffle') return randomOther(len, cur, rng);
  return (cur - 1 + len) % len;
}

/** Like next/prev but skips missing files (`-1` when nothing is playable). */
export function stepPlayable(tracks, curId, mode, dir, opts = {}) {
  const len = tracks.length;
  const cur = tracks.findIndex((t) => t.id === curId);
  let i = cur;
  for (let n = 0; n < len; n += 1) {
    i = dir < 0 ? prevIndex(len, i, mode, opts) : nextIndex(len, i, mode, opts);
    if (i < 0) return -1;
    if (!tracks[i].missing) return i;
    if (dir > 0 && mode === 'one' && opts.auto) return -1;
  }
  return -1;
}

/** "Prev" restarts the current track when more than 3 s in (classic player behaviour). */
export const prevRestarts = (positionSec) => positionSec > 3;

/**
 * `01 - Artist_-_Song.Name.2024.mp3` → `Artist - Song Name 2024`: drops the
 * extension, leading track numbers, `[tags]`, underscores and dot separators.
 */
export function cleanTitle(name) {
  let s = String(name || '').trim();
  s = s.replace(/^.*[\\/]/, '');
  s = s.replace(/\.(mp3|flac|wav|m4a|aac|ogg|opus|mp4|webm|mov|m4v)$/i, '');
  const noTags = s.replace(/\s*[[【][^\]】]*[\]】]\s*/g, ' ').trim();
  if (noTags) s = noTags;
  s = s.replace(/_/g, ' ');
  if (!/\s/.test(s) && /\w\.\w/.test(s)) s = s.replace(/\./g, ' ');
  s = s.replace(/^\d{1,3}\s*[-.)]\s+(?=\S)/, '');
  s = s.replace(/\s{2,}/g, ' ').trim();
  return s || String(name || '');
}

/** Card width (logical px): the corner-resized width, else the S/M/L preset. */
export function cardWidth(config) {
  return config?.customWidth || SIZE_PRESETS[config?.sizePreset] || SIZE_PRESETS.standard;
}

/** Natural content height the WebView reports (`set_player_content_height`). */
export function contentHeight({ kind, width, playlistOpen = false, empty = false }) {
  let h;
  if (empty) h = EMPTY_H;
  else if (kind === 'video') h = Math.round(((width || SIZE_PRESETS.standard) * 9) / 16);
  else h = AUDIO_H;
  if (playlistOpen) h += PLAYLIST_H;
  return Math.min(MAX_H, Math.max(MIN_H, h));
}

/** Settings accordion summary (v3.1-Polish 2): `已启用 · 右键已开启` / `已停用`. */
export function playerSummary(p, t) {
  if (!p) return '';
  if (!p.enabled) return t('pl.sumOff');
  return [t('pl.sumOn'), t(p.showInContextMenu === false ? 'pl.sumCtxOff' : 'pl.sumCtxOn')].join(' · ');
}

// ── v3.1-Polish 1: resize handles + Media Library ─────────────────────────

/**
 * Resize handles offered for a card docked on `edge`: every border and corner
 * except the side flush with the screen edge (Rust keeps that border fixed).
 * A floating window (`edge` = null) gets all 8.
 */
export function resizeHandles(edge) {
  const all = ['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw'];
  if (edge == null) return all;
  const flush = { Left: 'w', Right: 'e', Top: 'n' }[edge] || 'e';
  return all.filter((d) => !d.includes(flush));
}

/** Library rail ids. A playlist id (`pl-…`) or folder id (`lib-dir-…`) is also a view. */
export const LIB_VIEWS = ['all', 'audio', 'video', 'favorites', 'queue'];

const fold = (v) =>
  String(v || '')
    .toLowerCase()
    .normalize('NFKD')
    .replace(/\p{M}/gu, '');

/**
 * Fuzzy match: every whitespace-separated term must occur in the title,
 * file name / cleaned title or parent folder name; a single term may also
 * match as an in-order subsequence of the title ("lnalg" → "Linear Algebra").
 */
export function matchesQuery(track, query) {
  const q = fold(query).trim();
  if (!q) return true;
  const hay = fold(`${track.title} ${cleanTitle(track.title)} ${track.folder || ''} ${track.ext || ''}`);
  const terms = q.split(/\s+/);
  if (terms.every((term) => hay.includes(term))) return true;
  if (terms.length !== 1 || q.length < 3) return false;
  const title = fold(track.title).replace(/[^\p{L}\p{N}]/gu, '');
  let i = 0;
  for (const ch of title) if (ch === q[i]) i += 1;
  return i === q.length;
}

/**
 * Tracks of a library view: `all` / `audio` / `video` / `favorites` / `queue`
 * or a playlist id (in playlist order), then filtered by the search query.
 */
export function libraryTracks(library, queue, view, query = '') {
  const tracks = library?.tracks ?? [];
  let list;
  if (view === 'audio') list = tracks.filter((t) => t.mediaKind === 'audio');
  else if (view === 'video') list = tracks.filter((t) => t.mediaKind === 'video');
  else if (view === 'favorites') {
    const fav = new Set(library?.favoriteIds ?? []);
    list = tracks.filter((t) => fav.has(t.id));
  } else if (view === 'queue') list = queue ?? [];
  else if (String(view).startsWith('pl-')) {
    const byId = new Map(tracks.map((t) => [t.id, t]));
    const pl = (library?.playlists ?? []).find((p) => p.id === view);
    list = (pl?.trackIds ?? []).map((id) => byId.get(id)).filter(Boolean);
  } else list = tracks;
  return list.filter((t) => matchesQuery(t, query));
}

/** Live counts for the rail. */
export function libraryCounts(library, queue) {
  const tracks = library?.tracks ?? [];
  const fav = new Set(library?.favoriteIds ?? []);
  return {
    all: tracks.length,
    audio: tracks.filter((t) => t.mediaKind === 'audio').length,
    video: tracks.filter((t) => t.mediaKind === 'video').length,
    favorites: tracks.filter((t) => fav.has(t.id)).length,
    queue: (queue ?? []).length,
  };
}

// ── v3.1-Polish 2: hierarchical folder browsing ───────────────────────────

const slashes = (p) => String(p || '').replace(/[\\/]+/g, '/').replace(/\/+$/, '');
const natural = (a, b) => a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' });

/**
 * Folder-tree view of a linked library folder. `rootPath` is the linked
 * folder, `relPath` the subfolder being browsed (`''` = the root, `/` or `\`
 * separated); paths compare case-insensitively. Returns:
 * - `breadcrumbs`: `[{ name, relPath }]` from the root down to `relPath`;
 * - `subfolders`: immediate child folders `{ name, relPath, trackCount, trackIds }`
 *   (recursive, natural order);
 * - `directTracks`: files directly in `relPath` (never flattened);
 * - `subtree`: every track below `relPath` as `{ track, relDir }` (search);
 * - `allSubtreeIds`: ids of the whole subtree in natural subfolder + file order.
 */
export function browseLibraryFolder(rootPath, relPath, libraryTracks) {
  const root = slashes(rootPath);
  const rel = slashes(relPath).replace(/^\/+/, '');
  const base = `${(rel ? `${root}/${rel}` : root).toLowerCase()}/`;
  const rootName = root.split('/').pop() || root;
  const breadcrumbs = [{ name: rootName, relPath: '' }];
  if (rel) rel.split('/').forEach((seg, i, all) => breadcrumbs.push({ name: seg, relPath: all.slice(0, i + 1).join('/') }));

  const entries = [];
  for (const track of libraryTracks ?? []) {
    const p = slashes(track.path);
    if (!p || !p.toLowerCase().startsWith(base)) continue;
    const sub = p.slice(base.length);
    const cut = sub.lastIndexOf('/');
    entries.push({ track, relDir: cut < 0 ? '' : sub.slice(0, cut), file: cut < 0 ? sub : sub.slice(cut + 1) });
  }
  // Natural order: by subfolder path ('' = files right here first), then file name.
  entries.sort((a, b) => natural(a.relDir, b.relDir) || natural(a.file, b.file));

  const groups = new Map();
  const directTracks = [];
  for (const e of entries) {
    if (!e.relDir) {
      directTracks.push(e.track);
      continue;
    }
    const name = e.relDir.split('/')[0];
    const key = name.toLowerCase();
    if (!groups.has(key)) groups.set(key, { name, relPath: rel ? `${rel}/${name}` : name, trackCount: 0, trackIds: [] });
    const g = groups.get(key);
    g.trackCount += 1;
    g.trackIds.push(e.track.id);
  }
  const subfolders = [...groups.values()].sort((a, b) => natural(a.name, b.name));
  return {
    breadcrumbs,
    subfolders,
    directTracks,
    subtree: entries.map(({ track, relDir }) => ({ track, relDir })),
    allSubtreeIds: entries.map((e) => e.track.id),
  };
}
