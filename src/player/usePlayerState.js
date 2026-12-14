import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createTranslator, normalizeLang } from '../i18n/index.js';

// Mini player state owned by Rust (`player_state.json` + `drawer_config.player`).
// The WebView owns live playback (the <audio>/<video> element) and reports
// it back with `player_save_playback_state`. In a plain browser everything
// below runs against an in-memory mock so `?view=player` previews standalone.

export const IS_TAURI = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
export const EVT = {
  hotkey: 'player-hotkey-action',
  state: 'player-state-updated',
  config: 'player-config-changed',
  mode: 'player-mode-changed',
  thumbs: 'player-thumbs',
  lang: 'drawer-lang-changed',
};
const MEDIA_RE = /\.(mp3|flac|wav|m4a|aac|ogg|opus|mp4|webm|mov|m4v)$/i;

// ── browser preview mock ───────────────────────────────────────────────────
let silentUrl = null;
/** 30 s of 8 kHz mono silence as a WAV blob: a real, seekable media source. */
function mockMediaUrl() {
  if (silentUrl) return silentUrl;
  const rate = 8000;
  const n = rate * 30;
  const buf = new ArrayBuffer(44 + n);
  const v = new DataView(buf);
  const str = (o, s) => [...s].forEach((ch, i) => v.setUint8(o + i, ch.charCodeAt(0)));
  str(0, 'RIFF');
  v.setUint32(4, 36 + n, true);
  str(8, 'WAVEfmt ');
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate, true);
  v.setUint16(32, 1, true);
  v.setUint16(34, 8, true);
  str(36, 'data');
  v.setUint32(40, n, true);
  new Uint8Array(buf, 44).fill(128);
  silentUrl = URL.createObjectURL(new Blob([buf], { type: 'audio/wav' }));
  return silentUrl;
}
// Linked folders of the mock library (v3.1-Polish 2: real nested subfolders).
const MOCK_MUSIC = 'D:\\Media\\Music';
const MOCK_VIDEOS = 'D:\\Media\\Videos';
const MOCK_TRACKS = [
  ['t0000000000000001', `${MOCK_MUSIC}\\周杰伦\\叶惠美\\01 - 周杰伦 - 晴天.flac`, 'audio', 269],
  ['t0000000000000002', `${MOCK_MUSIC}\\Lo-Fi\\Lo-fi_Study_Beats_Vol.2.mp3`, 'audio', 1834],
  ['t0000000000000003', `${MOCK_MUSIC}\\Courses\\Linear Algebra\\Lecture 03 - Linear Algebra [1080p].mp4`, 'video', 3725],
  ['t0000000000000004', `${MOCK_MUSIC}\\Lo-Fi\\Rain.ogg`, 'audio', null],
  ['t0000000000000005', 'D:\\Media\\Podcasts\\old-podcast.m4a', 'audio', 2210, true],
];
// Library-only extras (not in the queue).
const MOCK_LIBRARY = [
  ['t0000000000000006', `${MOCK_MUSIC}\\周杰伦\\七里香\\02 - 周杰伦 - 七里香.flac`, 'audio', 299],
  ['t0000000000000007', `${MOCK_MUSIC}\\Classical\\Nocturne Op.9 No.2.mp3`, 'audio', 272],
  ['t0000000000000008', `${MOCK_VIDEOS}\\Trip to Kyoto 2024.mp4`, 'video', 612],
  ['t0000000000000009', `${MOCK_MUSIC}\\Courses\\Linear Algebra\\Lecture 10 - Eigenvalues.webm`, 'video', 3410],
  ['t000000000000000a', `${MOCK_MUSIC}\\Focus.mp3`, 'audio', 5400],
  ['t000000000000000b', `${MOCK_MUSIC}\\Courses\\Rust\\Intro.mp4`, 'video', 742],
  ['t000000000000000c', `${MOCK_MUSIC}\\Courses\\Linear Algebra\\Lecture 2 - Vectors.mp4`, 'video', 2980],
];
const mockTrack = ([id, path, kind, dur, missing = false]) => {
  const parts = path.split(/[\\/]/);
  const file = parts.pop();
  return {
    id,
    title: file.replace(/\.[^.]+$/, ''),
    mediaKind: kind,
    ext: file.split('.').pop().toLowerCase(),
    durationSec: dur,
    url: missing ? null : mockMediaUrl(),
    thumb: null,
    missing,
    folder: parts.pop() || '',
    path,
  };
};
/** Library rows carry the path (folder browser); queue rows never do. */
const mockLibOf = (t) => ({ ...t, url: null });
const mockQueueOf = ({ path, ...t }) => t;
const mockInside = (path, root) => path.toLowerCase().startsWith(`${root.toLowerCase()}\\`);
let mock = null;
function mockInit() {
  const q = new URLSearchParams(window.location.search).get('mock');
  // ?mock=empty: empty queue, populated library (shows "Open library"); ?mock=bare: both empty.
  const none = q === 'empty' || q === 'bare';
  const all = none ? [] : MOCK_TRACKS.map(mockTrack);
  const tracks = all.map(mockQueueOf);
  const cur = none ? null : q === 'video' ? 't0000000000000003' : 't0000000000000001';
  const lang = normalizeLang(new URLSearchParams(window.location.search).get('lang') || 'zh-CN');
  const libTracks = q === 'bare' ? [] : [...MOCK_TRACKS.map(mockTrack), ...MOCK_LIBRARY.map(mockTrack)].map(mockLibOf);
  const floating = q === 'floating';
  mock = {
    config: {
      enabled: true,
      edge: 'Right',
      edgeOffsetPct: 50,
      sizePreset: 'standard',
      customWidth: null,
      customHeight: null,
      hotkeysEnabled: true,
      resumePosition: true,
      floating,
      floatX: floating ? 640 : null,
      floatY: floating ? 280 : null,
      floatAlwaysOnTop: true,
      showInContextMenu: true,
    },
    tracks,
    currentId: cur,
    positionSec: cur ? 12 : 0,
    volume: 0.7,
    muted: false,
    playbackRate: 1,
    repeatMode: 'list',
    mode: { mode: q === 'peek' ? 'peeked' : 'pinned', pinned: q !== 'peek', visible: true, library: false, floating, alwaysOnTop: true, snapEdge: null },
    lang,
    acrylic: false,
    isPlaying: false,
    autoplayId: null,
    drawerEdge: 'Left',
    toggleHotkey: 'Ctrl+Alt+K',
    library:
      q === 'bare'
        ? { folders: [], tracks: [], favoriteIds: [], playlists: [] }
        : {
            folders: [
              { id: 'lib-dir-0a1b2c3d', name: 'Music', path: MOCK_MUSIC, count: libTracks.filter((t) => mockInside(t.path, MOCK_MUSIC)).length },
              { id: 'lib-dir-4e5f6071', name: 'Videos', path: MOCK_VIDEOS, count: libTracks.filter((t) => mockInside(t.path, MOCK_VIDEOS)).length },
            ],
            tracks: libTracks,
            favoriteIds: ['t0000000000000001', 't0000000000000007'],
            lastLibraryView: 'all',
            lastLibraryRel: '',
            lastLibraryTrackId: null,
            playlists: [
              { id: 'pl-00000001', name: q === 'en' ? 'Study' : '学习专注', trackIds: ['t0000000000000002', 't000000000000000a', 't0000000000000003'] },
              { id: 'pl-00000002', name: 'Jay Chou', trackIds: ['t0000000000000001', 't0000000000000006'] },
            ],
          },
    seq: 100,
  };
}
const mockFull = (autoplayId = null) => mockView(autoplayId, true);
const lib = () => mock.library;
const known = (id) => lib().tracks.some((t) => t.id === id);
function mockForget(ids) {
  const set = new Set(ids);
  lib().tracks = lib().tracks.filter((t) => !set.has(t.id));
  lib().favoriteIds = lib().favoriteIds.filter((id) => !set.has(id));
  for (const p of lib().playlists) p.trackIds = p.trackIds.filter((id) => !set.has(id));
}
const mockView = (autoplayId = null, full = false) => {
  const { seq, library, ...v } = mock;
  return structuredClone(full ? { ...v, library, autoplayId } : { ...v, autoplayId });
};
function mockAdd(names, play) {
  const before = mock.tracks.length;
  for (const name of names) {
    mock.seq += 1;
    mock.tracks.push(mockQueueOf(mockTrack([`t${String(mock.seq).padStart(16, '0')}`, name, /\.(mp4|webm|mov|m4v)$/i.test(name) ? 'video' : 'audio', null])));
  }
  const first = mock.tracks[before];
  if (first && (play || !mock.currentId)) mock.currentId = first.id;
  for (const t of mock.tracks.slice(before)) if (!known(t.id)) lib().tracks.push(mockLibOf(t));
  return mockFull(first && play ? first.id : null);
}
function mockAddLibrary(names, dir) {
  const before = lib().tracks.length;
  for (const name of names) {
    mock.seq += 1;
    lib().tracks.push(mockLibOf(mockTrack([`t${String(mock.seq).padStart(16, '0')}`, `${dir}\\${name}`, /\.(mp4|webm|mov|m4v)$/i.test(name) ? 'video' : 'audio', null])));
  }
  return { state: mockFull(), added: lib().tracks.length - before, missing: 0 };
}
function mockInvoke(cmd, a = {}) {
  switch (cmd) {
    case 'get_player_state':
      return mockFull();
    case 'player_set_library_open':
      mock.mode = { ...mock.mode, library: !!a.open };
      return mock.mode;
    case 'player_add_library_folder': {
      mock.seq += 1;
      const name = `Album ${mock.seq}`;
      const root = `D:\\Media\\${name}`;
      lib().folders.push({ id: `lib-dir-${String(mock.seq).padStart(8, '0')}`, name, path: root, count: 3 });
      return mockAddLibrary(['Intro.flac', 'Disc 2\\Theme.flac', 'Disc 2\\Outro.flac'], root);
    }
    case 'player_add_library_files':
      return mockAddLibrary(['Picked Song.mp3', 'Picked Clip.mp4'], 'C:\\Users\\Public\\Downloads');
    case 'player_remove_library_folder': {
      const f = lib().folders.find((x) => x.id === a.id);
      lib().folders = lib().folders.filter((x) => x.id !== a.id);
      if (f && a.removeTracks) mockForget(lib().tracks.filter((t) => mockInside(t.path, f.path)).map((t) => t.id));
      return mockFull();
    }
    case 'player_rescan_library':
      return { state: mockFull(), added: 0, missing: lib().tracks.filter((t) => t.missing).length };
    case 'player_remove_library_track':
      mockForget([a.id]);
      return mockFull();
    case 'player_reveal_track':
      return null;
    case 'player_toggle_favorite': {
      const f = lib().favoriteIds;
      if (f.includes(a.id)) lib().favoriteIds = f.filter((x) => x !== a.id);
      else if (known(a.id)) f.push(a.id);
      return mockFull();
    }
    case 'player_create_playlist': {
      const name = String(a.name || '').trim();
      if (!name) throw new Error('empty name');
      mock.seq += 1;
      lib().playlists.push({ id: `pl-${String(mock.seq).padStart(8, '0')}`, name, trackIds: [] });
      return mockFull();
    }
    case 'player_rename_playlist': {
      const p = lib().playlists.find((x) => x.id === a.id);
      if (p && String(a.name).trim()) p.name = String(a.name).trim();
      return mockFull();
    }
    case 'player_delete_playlist':
      lib().playlists = lib().playlists.filter((x) => x.id !== a.id);
      return mockFull();
    case 'player_add_to_playlist': {
      const p = lib().playlists.find((x) => x.id === a.playlistId);
      if (p) for (const id of a.trackIds) if (known(id) && !p.trackIds.includes(id)) p.trackIds.push(id);
      return mockFull();
    }
    case 'player_remove_from_playlist': {
      const p = lib().playlists.find((x) => x.id === a.playlistId);
      if (p) p.trackIds = p.trackIds.filter((x) => x !== a.trackId);
      return mockFull();
    }
    case 'player_play_collection': {
      const byId = new Map(lib().tracks.map((t) => [t.id, t]));
      const list = [...new Set(a.trackIds)].map((id) => byId.get(id) || mock.tracks.find((t) => t.id === id)).filter(Boolean);
      if (!list.length) return mockFull();
      mock.tracks = list.map((t) => ({ ...mockQueueOf(t), url: t.missing ? null : mockMediaUrl() }));
      const start = list.find((t) => t.id === a.startId && !t.missing) || list.find((t) => !t.missing);
      mock.currentId = start?.id ?? list[0].id;
      mock.positionSec = 0;
      if (a.startId) lib().lastLibraryTrackId = a.startId;
      return mockFull(start?.id ?? null);
    }
    case 'player_enqueue_tracks': {
      const byId = new Map(lib().tracks.map((t) => [t.id, t]));
      for (const id of a.trackIds) if (!mock.tracks.some((t) => t.id === id) && byId.get(id)) mock.tracks.push({ ...mockQueueOf(byId.get(id)), url: mockMediaUrl() });
      return mockFull();
    }
    case 'player_update_config':
      Object.assign(mock.config, a.patch);
      return { player: structuredClone(mock.config) };
    case 'player_save_playback_state': {
      const p = a.patch || {};
      for (const k of ['currentId', 'positionSec', 'volume', 'muted', 'playbackRate', 'repeatMode', 'isPlaying']) if (k in p) mock[k] = p[k];
      if (p.durationFor) {
        const tr = mock.tracks.find((x) => x.id === p.durationFor);
        if (tr) tr.durationSec = p.durationSec;
      }
      return null;
    }
    case 'player_set_pinned':
      // Floating: the pin is "always on top"; docked: Pinned vs auto-hide.
      if (mock.config.floating) {
        mock.config.floatAlwaysOnTop = a.pinned;
        mock.mode = { ...mock.mode, alwaysOnTop: a.pinned };
      } else mock.mode = { ...mock.mode, mode: a.pinned ? 'pinned' : 'peeked', pinned: a.pinned };
      return mock.mode;
    case 'player_set_window_mode':
      mock.mode = { ...mock.mode, mode: a.mode };
      return mock.mode;
    case 'player_restore_from_expanded':
      mock.mode = { ...mock.mode, mode: mock.mode.pinned ? 'pinned' : 'peeked' };
      return mock.mode;
    case 'player_add_paths':
      return mockAdd(a.paths.map((p) => p.split(/[\\/]/).pop()).filter((n) => MEDIA_RE.test(n)), a.playImmediately);
    case 'player_pick_media_files':
      return mockAdd(['New Song.mp3', 'Clip.webm'], false);
    case 'player_pick_media_folder':
      return mockAdd(['Album/01 Intro.flac', 'Album/02 Theme.flac', 'Album/03 Outro.flac'].map((x) => x.split('/').pop()), false);
    case 'player_remove_track': {
      const i = mock.tracks.findIndex((x) => x.id === a.id);
      if (i >= 0) mock.tracks.splice(i, 1);
      if (mock.currentId === a.id) mock.currentId = mock.tracks[Math.min(i, mock.tracks.length - 1)]?.id ?? null;
      return mockView();
    }
    case 'player_clear_queue':
      mock.tracks = [];
      mock.currentId = null;
      mock.positionSec = 0;
      return mockView();
    case 'player_reorder_tracks': {
      const byId = new Map(mock.tracks.map((x) => [x.id, x]));
      mock.tracks = a.ids.map((id) => byId.get(id)).filter(Boolean);
      return mockView();
    }
    case 'player_save_library_nav': {
      // v3.4: same shape as the Rust `PlayerState::set_library_nav`.
      Object.assign(lib(), { lastLibraryView: a.view || 'all', lastLibraryRel: String(a.rel || '').replace(/^[\\/]+|[\\/]+$/g, ''), lastLibraryTrackId: a.trackId || null });
      return null;
    }
    default:
      // ready / content height / pointer / drag / toggle: window management only.
      return null;
  }
}

let bridge = null;
function backend() {
  if (!bridge) {
    bridge = IS_TAURI
      ? Promise.all([import('@tauri-apps/api/core'), import('@tauri-apps/api/event'), import('@tauri-apps/api/webview')]).then(([core, event, webview]) => ({
          invoke: core.invoke,
          listen: event.listen,
          onDrop: (cb) => webview.getCurrentWebview().onDragDropEvent(cb),
        }))
      : Promise.resolve({
          invoke: async (cmd, args) => {
            if (!mock) mockInit();
            return mockInvoke(cmd, args);
          },
          listen: async () => () => {},
          onDrop: async () => () => {},
        });
  }
  return bridge;
}

export async function call(cmd, args) {
  try {
    return { ok: true, value: await (await backend()).invoke(cmd, args) };
  } catch (e) {
    console.warn(`[player] ${cmd} failed:`, e);
    return { ok: false, error: String(e?.message || e) };
  }
}

/**
 * `{ view, mode, t, thumbs, dropHint, toast, act }`. `onHotkey(action)` gets
 * global hotkeys (`play_pause` · `prev` · `next` · `vol_up` · `vol_down` · `pause`);
 * `isPlaying()` decides whether a drop starts playing right away.
 */
export function usePlayerState({ onHotkey, isPlaying }) {
  const [view, setView] = useState(null);
  const [mode, setMode] = useState(null);
  const [lang, setLang] = useState('zh-CN');
  const [thumbs, setThumbs] = useState({});
  const [dropHint, setDropHint] = useState(false);
  const [toast, setToast] = useState(null);
  const hotkeyRef = useRef(onHotkey);
  hotkeyRef.current = onHotkey;
  const playingRef = useRef(isPlaying);
  playingRef.current = isPlaying;
  const t = useMemo(() => createTranslator(lang), [lang]);
  const tRef = useRef(t);
  tRef.current = t;

  const showToast = useCallback((text) => setToast({ text, key: Date.now() }), []);
  useEffect(() => {
    if (!toast) return undefined;
    const id = setTimeout(() => setToast(null), 2600);
    return () => clearTimeout(id);
  }, [toast]);

  const adopt = useCallback((v) => {
    if (!v) return;
    // Queue-only replies omit the library: keep the last copy.
    setView((prev) => (v.library || !prev?.library ? v : { ...v, library: prev.library }));
    if (v.mode) setMode(v.mode);
    if (v.lang) setLang(v.lang);
  }, []);

  /** Adopts a returned view and toasts how many tracks a pick / drop added. */
  const adoptAdded = useCallback(
    (v, before) => {
      if (!v) return;
      const n = v.tracks.length - before;
      adopt(v);
      showToast(n > 0 ? tRef.current('pl.added', { n }) : tRef.current('pl.noneFound'));
    },
    [adopt, showToast],
  );

  const viewRef = useRef(view);
  viewRef.current = view;

  useEffect(() => {
    let alive = true;
    const offs = [];
    (async () => {
      const b = await backend();
      const on = async (name, fn) => {
        const off = await b.listen(name, (e) => alive && fn(e.payload));
        if (alive) offs.push(off);
        else off();
      };
      await on(EVT.state, adopt);
      await on(EVT.config, (cfg) => cfg && setView((v) => (v ? { ...v, config: cfg } : v)));
      await on(EVT.mode, (m) => m && setMode(m));
      await on(EVT.thumbs, (batch) => batch && setThumbs((prev) => ({ ...prev, ...batch })));
      await on(EVT.lang, (l) => l && setLang(normalizeLang(l)));
      await on(EVT.hotkey, (a) => hotkeyRef.current?.(a));
      const offDrop = await b.onDrop((e) => {
        const p = e.payload || {};
        if (p.type === 'enter' || p.type === 'over') {
          if (p.type === 'enter') {
            setDropHint(true);
            call('player_pointer_enter');
          }
        } else if (p.type === 'leave') {
          setDropHint(false);
        } else if (p.type === 'drop') {
          setDropHint(false);
          const paths = p.paths || [];
          const before = viewRef.current?.tracks.length ?? 0;
          const playNow = !playingRef.current?.() || before === 0;
          call('player_add_paths', { paths, playImmediately: playNow }).then((r) => (r.ok ? adoptAdded(r.value, before) : showToast(r.error)));
        }
      });
      if (alive) offs.push(offDrop);
      else offDrop();
      const r = await call('get_player_state');
      if (alive && r.ok) adopt(r.value);
    })();
    return () => {
      alive = false;
      offs.forEach((off) => off());
    };
  }, [adopt, adoptAdded, showToast]);

  const act = useMemo(() => {
    const viewCall = async (cmd, args) => {
      const r = await call(cmd, args);
      if (r.ok && r.value) adopt(r.value);
      else if (!r.ok) showToast(r.error);
      return r;
    };
    const modeCall = async (cmd, args) => {
      const r = await call(cmd, args);
      if (r.ok && r.value) setMode(r.value);
      return r;
    };
    const pick = async (cmd) => {
      const before = viewRef.current?.tracks.length ?? 0;
      const r = await call(cmd);
      if (!r.ok) showToast(r.error);
      else if (r.value) adoptAdded(r.value, before);
    };
    return {
      ready: () => call('player_ready'),
      contentHeight: (h) => call('set_player_content_height', { heightLogical: Math.round(h) }),
      pointerEnter: () => call('player_pointer_enter'),
      pointerLeave: () => call('player_pointer_leave'),
      setPinned: (pinned) => modeCall('player_set_pinned', { pinned }),
      setWindowMode: (m) => modeCall('player_set_window_mode', { mode: m }),
      restore: () => modeCall('player_restore_from_expanded'),
      /** `kind`: `move` | `n` `s` `e` `w` `ne` `nw` `se` `sw`. */
      drag: (phase, kind = 'move') => call('player_drag', { phase, kind }),
      setLibraryOpen: (open) => modeCall('player_set_library_open', { open }),
      save: (patch) => call('player_save_playback_state', { patch }),
      updateConfig: async (patch) => {
        const r = await call('player_update_config', { patch });
        if (r.ok && r.value?.player) setView((v) => (v ? { ...v, config: r.value.player } : v));
        return r;
      },
      pickFiles: () => pick('player_pick_media_files'),
      pickFolder: () => pick('player_pick_media_folder'),
      remove: (id) => viewCall('player_remove_track', { id }),
      clear: async () => {
        const r = await viewCall('player_clear_queue');
        if (r.ok) showToast(tRef.current('pl.cleared'));
      },
      reorder: (ids) => viewCall('player_reorder_tracks', { ids }),
      // ── Media Library (reference-only: nothing here ever touches files) ──
      libAddFolder: async () => {
        const r = await call('player_add_library_folder');
        if (!r.ok) showToast(r.error);
        else if (r.value) {
          adopt(r.value.state);
          showToast(r.value.added > 0 ? tRef.current('pl.added', { n: r.value.added }) : tRef.current('lib.nothingNew'));
        }
      },
      libAddFiles: async () => {
        const r = await call('player_add_library_files');
        if (!r.ok) showToast(r.error);
        else if (r.value) {
          adopt(r.value.state);
          showToast(r.value.added > 0 ? tRef.current('pl.added', { n: r.value.added }) : tRef.current('lib.nothingNew'));
        }
      },
      libRescan: async () => {
        const r = await call('player_rescan_library');
        if (!r.ok) showToast(r.error);
        else {
          adopt(r.value.state);
          showToast(tRef.current('lib.rescanned', { added: r.value.added, missing: r.value.missing }));
        }
      },
      libRemoveFolder: (id, removeTracks) => viewCall('player_remove_library_folder', { id, removeTracks }),
      libRemoveTrack: (id) => viewCall('player_remove_library_track', { id }),
      libReveal: async (id) => {
        const r = await call('player_reveal_track', { id });
        if (!r.ok) showToast(r.error);
      },
      libFavorite: (id) => viewCall('player_toggle_favorite', { id }),
      libCreatePlaylist: (name) => viewCall('player_create_playlist', { name }),
      libRenamePlaylist: (id, name) => viewCall('player_rename_playlist', { id, name }),
      libDeletePlaylist: (id) => viewCall('player_delete_playlist', { id }),
      libAddToPlaylist: async (playlistId, trackIds, name) => {
        const r = await viewCall('player_add_to_playlist', { playlistId, trackIds });
        if (r.ok) showToast(tRef.current('lib.addedTo', { name }));
      },
      libRemoveFromPlaylist: (playlistId, trackId) => viewCall('player_remove_from_playlist', { playlistId, trackId }),
      libPlay: (trackIds, startId = null) => viewCall('player_play_collection', { trackIds, startId }),
      libSaveNav: (view, rel, trackId) => call('player_save_library_nav', { view, rel, trackId: trackId ?? null }),
      libEnqueue: async (trackIds) => {
        const r = await viewCall('player_enqueue_tracks', { trackIds });
        if (r.ok) showToast(tRef.current('lib.enqueued', { n: trackIds.length }));
      },
    };
  }, [adopt, adoptAdded, showToast]);

  return { view, mode, t, lang, thumbs, dropHint, toast, showToast, act };
}
