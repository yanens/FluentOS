import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  Check,
  ChevronRight,
  FilePlus2,
  Film,
  Folder,
  FolderOpen,
  FolderPlus,
  Heart,
  Library,
  ListMusic,
  ListPlus,
  ListX,
  Music2,
  Pause,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Search,
  SkipBack,
  SkipForward,
  Volume2,
  VolumeX,
  Square,
  Star,
  Trash2,
  TriangleAlert,
  Video,
  X,
} from 'lucide-react';
import { browseLibraryFolder, cleanTitle, formatTime, libraryCounts, libraryTracks, matchesQuery, progressPct } from './playerLogic.js';

const PAGE = 200;
const BUILT_IN = [
  ['all', Library, 'lib.all'],
  ['audio', Music2, 'lib.audio'],
  ['video', Film, 'lib.video'],
  ['favorites', Star, 'lib.favorites'],
  ['queue', ListMusic, 'lib.queue'],
];

/** Inline text field (create / rename): Enter commits, Esc / blur-empty cancels. */
function InlineName({ initial = '', placeholder, onCommit, onCancel }) {
  const [v, setV] = useState(initial);
  const ref = useRef(null);
  useEffect(() => {
    ref.current?.focus();
    ref.current?.select();
  }, []);
  const commit = () => (v.trim() ? onCommit(v.trim()) : onCancel());
  return (
    <input
      ref={ref}
      className="lib-input"
      value={v}
      maxLength={60}
      placeholder={placeholder}
      onChange={(e) => setV(e.target.value)}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === 'Enter') commit();
        else if (e.key === 'Escape') onCancel();
      }}
      onBlur={commit}
    />
  );
}

/** "添加到歌单 ▸" popover: lists playlists; closes on outside click / Esc. */
function PlaylistMenu({ t, playlists, onPick, onClose }) {
  const ref = useRef(null);
  useEffect(() => {
    const down = (e) => !ref.current?.contains(e.target) && onClose();
    const key = (e) => e.key === 'Escape' && onClose();
    window.addEventListener('pointerdown', down, true);
    window.addEventListener('keydown', key, true);
    return () => {
      window.removeEventListener('pointerdown', down, true);
      window.removeEventListener('keydown', key, true);
    };
  }, [onClose]);
  return (
    <div className="lib-menu" ref={ref} role="menu">
      <div className="lib-menu-title">{t('lib.addToPlaylist')}</div>
      {playlists.length === 0 && <div className="lib-menu-empty">{t('lib.noPlaylists')}</div>}
      {playlists.map((p) => (
        <button key={p.id} role="menuitem" onClick={() => onPick(p)}>
          <ListMusic size={13} /> <span>{p.name}</span> <em>{p.trackIds.length}</em>
        </button>
      ))}
    </div>
  );
}

/**
 * Media Library page (inside the mini-player; the media element stays mounted
 * elsewhere so playback never stops). Left rail: built-in views, playlists,
 * linked folders; right: searchable track list — a linked folder opens as a
 * real folder tree (breadcrumbs, subfolders with recursive counts + ▶, then
 * the files right there; searching covers the whole subtree); bottom:
 * now-playing bar.
 * Every removal here is reference-only — files on disk are never touched.
 */
export default function LibraryView({ t, view, thumbs, currentId, playing, pos, dur, act, onToggle, onStop, canStop, stopped, onPrev, onNext, muted, onToggleMute, onSeek, onPlayQueued, onRemoveQueued, onBack }) {
  const library = view.library ?? { folders: [], tracks: [], favoriteIds: [], playlists: [] };
  const queue = view.tracks;
  // v3.4: reopen where the library was left (section · sub-folder · track).
  const validView = (id) =>
    typeof id === 'string' &&
    (BUILT_IN.some((b) => b[0] === id) || (id.startsWith('pl-') && library.playlists.some((p) => p.id === id)) || (id.startsWith('lib-dir-') && library.folders.some((f) => f.id === id)));
  const [sel, setSel] = useState(() => (validView(library.lastLibraryView) ? library.lastLibraryView : 'all'));
  const [query, setQuery] = useState('');
  const [creating, setCreating] = useState(false);
  const [renaming, setRenaming] = useState(null);
  const [menu, setMenu] = useState(null);
  const [folderConfirm, setFolderConfirm] = useState(null);
  const [limit, setLimit] = useState(PAGE);
  // Subfolder being browsed inside a linked folder ('' = its root).
  const [rel, setRel] = useState(() => (validView(library.lastLibraryView) && library.lastLibraryView.startsWith('lib-dir-') ? library.lastLibraryRel || '' : ''));
  // The remembered track (last played / picked here): highlighted and scrolled to.
  const [mark, setMark] = useState(() => library.lastLibraryTrackId ?? null);
  const restored = useRef(view.library != null);
  useEffect(() => {
    if (restored.current || !view.library) return;
    restored.current = true;
    const v = view.library.lastLibraryView;
    if (validView(v)) {
      setSel(v);
      setRel(v.startsWith('lib-dir-') ? view.library.lastLibraryRel || '' : '');
    }
    setMark(view.library.lastLibraryTrackId ?? null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [view.library]);

  // A deleted playlist / unlinked folder falls back to 全部媒体.
  useEffect(() => {
    if (sel.startsWith('pl-') && !library.playlists.some((p) => p.id === sel)) setSel('all');
    if (sel.startsWith('lib-dir-') && !library.folders.some((f) => f.id === sel)) setSel('all');
  }, [sel, library.playlists, library.folders]);
  useEffect(() => setLimit(PAGE), [sel, query, rel]);
  // Persist every navigation (the backend writes only on a real change).
  const savedNav = useRef(null);
  useEffect(() => {
    if (!restored.current) return;
    const key = `${sel}\n${rel}\n${mark ?? ''}`;
    if (savedNav.current === null || savedNav.current === key) {
      savedNav.current = key;
      return;
    }
    savedNav.current = key;
    act.libSaveNav?.(sel, rel, mark);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sel, rel, mark]);
  const open = (id) => {
    setSel(id);
    setRel('');
  };

  const counts = useMemo(() => libraryCounts(library, queue), [library, queue]);
  const folder = sel.startsWith('lib-dir-') ? library.folders.find((f) => f.id === sel) : null;
  const tree = useMemo(() => (folder ? browseLibraryFolder(folder.path, rel, library.tracks) : null), [folder, rel, library.tracks]);
  // A subfolder that vanished (rescan / removal) climbs back to the nearest existing level.
  useEffect(() => {
    if (tree && rel && tree.allSubtreeIds.length === 0) setRel(rel.split('/').slice(0, -1).join('/'));
  }, [tree, rel]);
  const searching = query.trim() !== '';
  // Folder search: recursive over the current subtree, with the relative subpath as subtitle.
  const relDirOf = useMemo(() => new Map((tree?.subtree ?? []).map((e) => [e.track.id, e.relDir])), [tree]);
  const list = useMemo(() => {
    if (!tree) return libraryTracks(library, queue, sel, query);
    return searching ? tree.subtree.map((e) => e.track).filter((x) => matchesQuery(x, query)) : tree.directTracks;
  }, [tree, searching, library, queue, sel, query]);
  const subfolders = tree && !searching ? tree.subfolders : [];
  const fav = useMemo(() => new Set(library.favoriteIds), [library.favoriteIds]);
  const playlist = sel.startsWith('pl-') ? library.playlists.find((p) => p.id === sel) : null;
  const inQueue = sel === 'queue';
  const libById = useMemo(() => new Map(library.tracks.map((x) => [x.id, x])), [library.tracks]);
  const current = queue.find((x) => x.id === currentId) || null;
  const title = playlist ? playlist.name : folder ? folder.name : t(BUILT_IN.find((b) => b[0] === sel)?.[2] || 'lib.all');
  const playable = (ids) => ids.filter((id) => libById.get(id) && !libById.get(id).missing);

  const play = (id) => {
    setMark(id);
    if (inQueue) onPlayQueued(id);
    else act.libPlay(list.filter((x) => !x.missing).map((x) => x.id), id);
  };
  const playFolder = (ids) => {
    const ok = playable(ids);
    if (!ok.length) return;
    setMark(ok[0]);
    act.libPlay(ok, ok[0]);
  };
  // 播放全部 in a folder plays its whole subtree (natural subfolder + file order).
  const allIds = tree && !searching ? playable(tree.allSubtreeIds) : list.filter((x) => !x.missing).map((x) => x.id);
  const playAll = () => {
    const ids = allIds;
    if (!ids.length) return;
    setMark(ids[0]);
    if (inQueue) onPlayQueued(ids[0]);
    else act.libPlay(ids, ids[0]);
  };
  // Bring the remembered track into view once (growing the 200-row page if needed).
  const rowsRef = useRef(null);
  const scrolled = useRef(false);
  useEffect(() => {
    if (scrolled.current || !mark || searching) return;
    const i = list.findIndex((x) => x.id === mark);
    if (i < 0) return;
    if (i >= limit) {
      setLimit(Math.ceil((i + 1) / PAGE) * PAGE);
      return;
    }
    const el = rowsRef.current?.querySelector(`[data-id="${CSS.escape(mark)}"]`);
    if (!el) return;
    scrolled.current = true;
    el.scrollIntoView({ block: 'nearest' });
  }, [mark, list, limit, searching]);
  const thumbOf = (x) => thumbs[x.id] || x.thumb || libById.get(x.id)?.thumb;

  return (
    <div className="lib">
      <div className="lib-body">
        <nav className="lib-rail" aria-label={t('lib.title')}>
          {BUILT_IN.map(([id, Icon, key]) => (
            <button key={id} className="lib-nav" data-on={sel === id || undefined} aria-current={sel === id || undefined} onClick={() => setSel(id)}>
              <Icon size={14} />
              <span>{t(key)}</span>
              <em>{counts[id]}</em>
            </button>
          ))}

          <div className="lib-sec">
            <span>{t('lib.playlists')}</span>
            <button className="lib-sec-btn" title={t('lib.newPlaylist')} aria-label={t('lib.newPlaylist')} onClick={() => setCreating(true)}>
              <Plus size={13} />
            </button>
          </div>
          {creating && (
            <InlineName
              placeholder={t('lib.playlistName')}
              onCommit={async (name) => {
                setCreating(false);
                const r = await act.libCreatePlaylist(name);
                const made = r.ok && r.value?.library?.playlists.at(-1);
                if (made) setSel(made.id);
              }}
              onCancel={() => setCreating(false)}
            />
          )}
          {library.playlists.map((p) =>
            renaming === p.id ? (
              <InlineName
                key={p.id}
                initial={p.name}
                placeholder={t('lib.playlistName')}
                onCommit={(name) => {
                  setRenaming(null);
                  if (name !== p.name) act.libRenamePlaylist(p.id, name);
                }}
                onCancel={() => setRenaming(null)}
              />
            ) : (
              <div key={p.id} className="lib-nav lib-pl" data-on={sel === p.id || undefined}>
                <button className="lib-nav-main" onClick={() => setSel(p.id)} onDoubleClick={() => setRenaming(p.id)} title={p.name}>
                  <ListMusic size={14} />
                  <span>{p.name}</span>
                  <em>{p.trackIds.length}</em>
                </button>
                <button className="lib-mini" title={t('lib.rename')} aria-label={t('lib.rename')} onClick={() => setRenaming(p.id)}>
                  <Pencil size={11} />
                </button>
                <button className="lib-mini" data-danger title={t('lib.deletePlaylist')} aria-label={t('lib.deletePlaylist')} onClick={() => act.libDeletePlaylist(p.id)}>
                  <Trash2 size={11} />
                </button>
              </div>
            ),
          )}

          <div className="lib-sec">
            <span>{t('lib.folders')}</span>
            <button className="lib-sec-btn" title={t('lib.rescan')} aria-label={t('lib.rescan')} onClick={act.libRescan}>
              <RefreshCw size={12} />
            </button>
            <button className="lib-sec-btn" title={t('lib.addFolder')} aria-label={t('lib.addFolder')} onClick={act.libAddFolder}>
              <Plus size={13} />
            </button>
          </div>
          {library.folders.length === 0 && <div className="lib-rail-hint">{t('lib.noFolders')}</div>}
          {library.folders.map((f) =>
            folderConfirm === f.id ? (
              <div key={f.id} className="lib-confirm">
                <span>{t('lib.removeFolderQ', { name: f.name })}</span>
                <button onClick={() => (setFolderConfirm(null), act.libRemoveFolder(f.id, false))}>{t('lib.unlinkOnly')}</button>
                <button data-danger onClick={() => (setFolderConfirm(null), act.libRemoveFolder(f.id, true))}>
                  {t('lib.unlinkAndForget')}
                </button>
                <button onClick={() => setFolderConfirm(null)}>{t('lib.cancel')}</button>
              </div>
            ) : (
              <div key={f.id} className="lib-nav lib-folder" data-on={sel === f.id || undefined} title={f.path || f.name}>
                <button className="lib-nav-main" aria-current={sel === f.id || undefined} onClick={() => open(f.id)}>
                  <FolderOpen size={14} />
                  <span>{f.name}</span>
                  <em>{f.count}</em>
                </button>
                <button className="lib-mini" data-danger title={t('lib.removeFolder')} aria-label={t('lib.removeFolder')} onClick={() => setFolderConfirm(f.id)}>
                  <X size={11} />
                </button>
              </div>
            ),
          )}
        </nav>

        <section className="lib-main">
          <div className="lib-bar">
            <label className="lib-search">
              <Search size={13} />
              <input
                type="text"
                value={query}
                placeholder={t('lib.search')}
                aria-label={t('lib.search')}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (e.key === 'Escape') setQuery('');
                }}
              />
              {query && (
                <button className="lib-mini" aria-label={t('lib.clearSearch')} onClick={() => setQuery('')}>
                  <X size={11} />
                </button>
              )}
            </label>
            <button className="pl-chip lib-primary" onClick={playAll} disabled={allIds.length === 0}>
              <Play size={13} /> {t('lib.playAll')}
            </button>
            <button className="pl-chip" onClick={act.libAddFiles} title={t('pl.addFiles')}>
              <FilePlus2 size={13} /> <span className="lib-chip-text">{t('pl.files')}</span>
            </button>
            <button className="pl-chip" onClick={act.libAddFolder} title={t('pl.addFolder')}>
              <FolderPlus size={13} /> <span className="lib-chip-text">{t('pl.folder')}</span>
            </button>
          </div>
          {tree && !searching ? (
            <nav className="lib-crumbs" aria-label={t('lib.path')}>
              {rel && (
                <button className="lib-mini lib-up" title={t('lib.up')} aria-label={t('lib.up')} onClick={() => setRel(rel.split('/').slice(0, -1).join('/'))}>
                  <ArrowLeft size={13} />
                </button>
              )}
              {tree.breadcrumbs.map((b, i) => (
                <React.Fragment key={b.relPath}>
                  {i > 0 && <ChevronRight size={11} className="lib-crumb-sep" />}
                  <button className="lib-crumb" aria-current={b.relPath === rel ? 'location' : undefined} onClick={() => setRel(b.relPath)} title={b.name}>
                    {i === 0 ? folder.name : b.name}
                  </button>
                </React.Fragment>
              ))}
              <em>{t('pl.queueN', { n: tree.allSubtreeIds.length })}</em>
            </nav>
          ) : (
            <div className="lib-head">
              <span className="lib-head-title">{title}</span>
              <em>{t('pl.queueN', { n: list.length })}</em>
            </div>
          )}

          {list.length === 0 && subfolders.length === 0 ? (
            <div className="lib-empty">
              <Library size={22} />
              <span>{query ? t('lib.noMatch') : counts.all === 0 ? t('lib.empty') : t('lib.emptyView')}</span>
              {!query && counts.all === 0 && <em>{t('lib.emptySub')}</em>}
            </div>
          ) : (
            <ol
              ref={rowsRef}
              className="lib-rows"
              onScroll={(e) => {
                const el = e.currentTarget;
                if (limit < list.length && el.scrollTop + el.clientHeight > el.scrollHeight - 200) setLimit((n) => n + PAGE);
              }}
            >
              {subfolders.map((sub) => (
                <li key={sub.relPath} className="lib-row lib-sub">
                  <button className="lib-sub-open" onClick={() => setRel(sub.relPath)} title={sub.name}>
                    <span className="lib-art lib-folder-art">
                      <Folder size={15} />
                    </span>
                    <span className="lib-row-title">{sub.name}</span>
                    <em className="lib-badge">{sub.trackCount}</em>
                  </button>
                  <span className="lib-row-acts">
                    <button className="lib-act" title={t('lib.playFolder')} aria-label={t('lib.playFolder')} disabled={playable(sub.trackIds).length === 0} onClick={() => playFolder(sub.trackIds)}>
                      <Play size={13} />
                    </button>
                    <button className="lib-act" title={t('lib.enqueueFolder')} aria-label={t('lib.enqueueFolder')} onClick={() => act.libEnqueue(playable(sub.trackIds))}>
                      <ListPlus size={13} />
                    </button>
                  </span>
                </li>
              ))}
              {subfolders.length > 0 && list.length > 0 && <li className="lib-divider" role="separator" aria-hidden="true" />}
              {list.slice(0, limit).map((x) => {
                const on = x.id === currentId;
                const th = thumbOf(x);
                const Icon = x.missing ? TriangleAlert : x.mediaKind === 'video' ? Video : Music2;
                const isFav = fav.has(x.id);
                return (
                  <li key={x.id} data-id={x.id} className="lib-row" data-on={on || undefined} data-last={(!on && x.id === mark) || undefined} data-missing={x.missing || undefined} onDoubleClick={() => !x.missing && play(x.id)}>
                    <span className="lib-art">{th ? <img src={th} alt="" draggable={false} /> : <Icon size={14} />}</span>
                    <span className="lib-row-text">
                      <span className="lib-row-title" title={x.title}>
                        {cleanTitle(x.title)}
                      </span>
                      <span className="lib-row-sub">
                        {x.missing ? <b className="lib-tag">{t('lib.missing')}</b> : null}
                        {[tree ? (searching ? (relDirOf.get(x.id) || '').split('/').join(' › ') || tree.breadcrumbs.at(-1).name : null) : x.folder, x.durationSec ? formatTime(x.durationSec) : null, x.ext?.toUpperCase()].filter(Boolean).join(' · ')}
                      </span>
                    </span>
                    <span className="lib-row-acts">
                      <button className="lib-act" title={t(on && playing ? 'pl.pause' : 'lib.play')} aria-label={t('lib.play')} disabled={x.missing} onClick={() => (on ? onToggle() : play(x.id))}>
                        {on && playing ? <Pause size={13} /> : <Play size={13} />}
                      </button>
                      {!inQueue && (
                        <button className="lib-act" title={t('lib.enqueue')} aria-label={t('lib.enqueue')} disabled={x.missing} onClick={() => act.libEnqueue([x.id])}>
                          <ListPlus size={13} />
                        </button>
                      )}
                      <button className="lib-act" data-on={isFav || undefined} title={t(isFav ? 'lib.unfav' : 'lib.fav')} aria-label={t(isFav ? 'lib.unfav' : 'lib.fav')} aria-pressed={isFav} onClick={() => act.libFavorite(x.id)}>
                        <Heart size={13} />
                      </button>
                      {playlist ? (
                        <button className="lib-act" title={t('lib.removeFromPlaylist')} aria-label={t('lib.removeFromPlaylist')} onClick={() => act.libRemoveFromPlaylist(playlist.id, x.id)}>
                          <ListX size={13} />
                        </button>
                      ) : (
                        <span className="lib-menu-anchor">
                          <button className="lib-act" title={t('lib.addToPlaylist')} aria-label={t('lib.addToPlaylist')} aria-expanded={menu === x.id} onClick={() => setMenu(menu === x.id ? null : x.id)}>
                            {menu === x.id ? <Check size={13} /> : <ListMusic size={13} />}
                          </button>
                          {menu === x.id && (
                            <PlaylistMenu
                              t={t}
                              playlists={library.playlists}
                              onClose={() => setMenu(null)}
                              onPick={(p) => {
                                setMenu(null);
                                act.libAddToPlaylist(p.id, [x.id], p.name);
                              }}
                            />
                          )}
                        </span>
                      )}
                      <button className="lib-act" title={t('lib.reveal')} aria-label={t('lib.reveal')} disabled={x.missing} onClick={() => act.libReveal(x.id)}>
                        <FolderOpen size={13} />
                      </button>
                      <button
                        className="lib-act"
                        data-danger
                        title={t(inQueue ? 'lib.removeFromQueue' : 'lib.remove')}
                        aria-label={t(inQueue ? 'lib.removeFromQueue' : 'lib.remove')}
                        onClick={() => (inQueue ? onRemoveQueued(x.id) : act.libRemoveTrack(x.id))}
                      >
                        <X size={13} />
                      </button>
                    </span>
                  </li>
                );
              })}
              {limit < list.length && (
                <li className="lib-more">
                  <button className="pl-chip" onClick={() => setLimit((n) => n + PAGE)}>
                    {t('lib.more', { n: list.length - limit })}
                  </button>
                </li>
              )}
            </ol>
          )}
        </section>
      </div>

      {current && (
        <div className="lib-now">
          <button className="lib-now-meta" onClick={onBack} title={t('lib.backToPlayer')}>
            <span className="lib-art">{thumbOf(current) ? <img src={thumbOf(current)} alt="" draggable={false} /> : current.mediaKind === 'video' ? <Video size={14} /> : <Music2 size={14} />}</span>
            <span className="lib-now-title">{cleanTitle(current.title)}</span>
            {stopped && <span className="lib-now-state">{t('pl.stopped')}</span>}
          </button>
          <input
            className="pl-seek lib-now-seek"
            type="range"
            min={0}
            max={dur || 1}
            step={0.1}
            value={Math.min(pos, dur || 1)}
            aria-label={formatTime(pos)}
            style={{ '--p': `${progressPct(pos, dur)}%` }}
            onChange={(e) => onSeek(Number(e.target.value))}
            disabled={stopped}
          />
          <span className="lib-now-time">
            {formatTime(pos)} / {formatTime(dur)}
          </span>
          <span className="lib-now-ctl">
            <button className="pl-ib" title={t('pl.prev')} aria-label={t('pl.prev')} onClick={onPrev}>
              <SkipBack size={14} />
            </button>
            <button className="pl-play lib-now-play" title={t(playing ? 'pl.pause' : 'pl.play')} aria-label={t(playing ? 'pl.pause' : 'pl.play')} onClick={onToggle}>
              {playing ? <Pause size={14} /> : <Play size={14} />}
            </button>
            <button className="pl-ib lib-now-stop" title={t('pl.stop')} aria-label={t('pl.stop')} disabled={!canStop} onClick={onStop}>
              <Square size={12} />
            </button>
            <button className="pl-ib" title={t('pl.next')} aria-label={t('pl.next')} onClick={onNext}>
              <SkipForward size={14} />
            </button>
            {onToggleMute && (
              <button className="pl-ib pl-mute lib-now-mute" data-muted={muted || undefined} title={t(muted ? 'pl.unmute' : 'pl.mute')} aria-label={t(muted ? 'pl.unmute' : 'pl.mute')} aria-pressed={!!muted} onClick={onToggleMute}>
                {muted ? <VolumeX size={14} /> : <Volume2 size={14} />}
              </button>
            )}
          </span>
        </div>
      )}
    </div>
  );
}
