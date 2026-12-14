import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
  ChevronsLeft,
  ChevronsRight,
  ChevronsUp,
  FilePlus2,
  FolderPlus,
  Expand,
  Library,
  Minus,
  ListMusic,
  Maximize2,
  Minimize2,
  Music2,
  Pause,
  Pin,
  PinOff,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
  Square,
  Video,
  Volume1,
  Volume2,
  VolumeX,
} from 'lucide-react';
import PlaylistDrawer from './PlaylistDrawer.jsx';
import LibraryView from './LibraryView.jsx';
import { IS_TAURI, call, usePlayerState } from './usePlayerState.js';
import {
  PLAYLIST_H,
  SEEK_STEP,
  SIZE_KEYS,
  VOLUME_STEP,
  cardWidth,
  clampTime,
  clampVolume,
  cleanTitle,
  contentHeight,
  formatRate,
  formatTime,
  nextRate,
  nextRepeat,
  prevRestarts,
  progressPct,
  resizeHandles,
  stepPlayable,
} from './playerLogic.js';
import './player.css';

const SAVE_EVERY_MS = 10_000;
const IDLE_MS = 2500;
const REPEAT_ICON = { list: Repeat, one: Repeat1, shuffle: Shuffle };
const TUCK_ICON = { Left: ChevronsLeft, Right: ChevronsRight, Top: ChevronsUp };
const isExpanded = (m) => m === 'maximized' || m === 'fullscreen';

const LIB_MIN_W = 520;
const LIB_MIN_H = 440;

/**
 * Pointer drag on the header (`move`) or a border / corner zone (`n` … `sw`)
 * → `player_drag(begin|move|end, kind)`; rAF-throttled, 3px threshold. Rust
 * reads the cursor natively, so only the phase travels.
 */
function useNativeDrag(drag, enabled) {
  const s = useRef(null);
  const onPointerDown = (e, kind = 'move') => {
    if (!enabled || e.button !== 0 || (kind === 'move' && e.target.closest('button, input'))) return;
    s.current = { id: e.pointerId, x: e.clientX, y: e.clientY, kind, on: false, raf: 0, el: e.currentTarget };
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* element gone */
    }
  };
  const onPointerMove = (e) => {
    const d = s.current;
    if (!d || d.id !== e.pointerId) return;
    if (!d.on) {
      if (Math.hypot(e.clientX - d.x, e.clientY - d.y) < 3) return;
      d.on = true;
      drag('begin', d.kind);
    }
    if (!d.raf)
      d.raf = requestAnimationFrame(() => {
        d.raf = 0;
        if (s.current === d) drag('move', d.kind);
      });
  };
  const end = (e) => {
    const d = s.current;
    if (!d || d.id !== e.pointerId) return;
    s.current = null;
    if (d.raf) cancelAnimationFrame(d.raf);
    if (d.on) drag('end', d.kind);
  };
  return { onPointerDown, onPointerMove, onPointerUp: end, onPointerCancel: end };
}

export default function MiniPlayer() {
  const media = useRef(null);
  const [cur, setCur] = useState(null);
  const [playing, setPlaying] = useState(false);
  const [pos, setPos] = useState(0);
  const [dur, setDur] = useState(0);
  const [volume, setVolume] = useState(0.7);
  const [muted, setMuted] = useState(false);
  const [rate, setRate] = useState(1);
  const [repeat, setRepeat] = useState('list');
  const [listOpen, setListOpen] = useState(false);
  const [libOpen, setLibOpenState] = useState(false);
  const [idle, setIdle] = useState(false);
  const pending = useRef({ seek: 0, play: false });
  // Stopped (at 00:00, MediaSession 'none') — cleared by the next play.
  const [stopped, setStopped] = useState(false);
  const lastSave = useRef(0);
  const playingRef = useRef(false);
  playingRef.current = playing;

  const hotkey = useRef(null);
  const { view, mode, t, lang, thumbs, dropHint, toast, showToast, act } = usePlayerState({
    onHotkey: (a) => hotkey.current?.(a),
    isPlaying: () => playingRef.current,
  });

  const tracks = view?.tracks ?? [];
  const track = tracks.find((x) => x.id === cur) || null;
  const config = view?.config;
  const m = mode?.mode ?? 'tucked';
  const expanded = isExpanded(m);
  const pinned = !!mode?.pinned;
  // v3.1-Polish 2: free-floating window (pin = always on top, hide instead of tuck).
  const floating = !!mode?.floating;
  const onTop = mode?.alwaysOnTop !== false;
  const pinOn = floating ? onTop : pinned;
  const kind = track?.mediaKind === 'video' ? 'video' : 'audio';
  const empty = tracks.length === 0;
  const showList = listOpen && !expanded && !empty && !libOpen;
  const setLibOpen = useCallback(
    (open) => {
      setLibOpenState(open);
      act.setLibraryOpen(open);
    },
    [act],
  );

  // ── load / adopt from Rust ───────────────────────────────────────────────
  const load = useCallback(
    (id, play, seek = 0) => {
      pending.current = { seek, play };
      setStopped(false);
      setCur(id);
      setPos(seek);
      setDur(0);
      act.save({ currentId: id, positionSec: seek, isPlaying: play });
    },
    [act],
  );

  const first = useRef(true);
  const handled = useRef(null);
  useEffect(() => {
    if (!view) return;
    if (first.current) {
      first.current = false;
      setVolume(view.volume);
      setMuted(view.muted);
      setRate(view.playbackRate);
      setRepeat(view.repeatMode);
      pending.current = { seek: view.positionSec || 0, play: false };
      setCur(view.currentId);
      setPos(view.positionSec || 0);
      act.ready();
    }
    if (view.autoplayId && handled.current !== view) {
      handled.current = view;
      load(view.autoplayId, true);
      return;
    }
    // The current track was removed (or the queue cleared / first filled).
    setCur((c) => {
      if (c && view.tracks.some((x) => x.id === c)) return c;
      pending.current = { seek: 0, play: false };
      return view.currentId ?? null;
    });
  }, [view, act, load]);

  // Point the (single, persistent) media element at the current track.
  const src = track && !track.missing ? track.url : null;
  // Stopped = unloaded: no frame, no decoder, no file handle (queue + cur kept).
  const activeSrc = stopped ? null : src;
  useEffect(() => {
    const el = media.current;
    if (!el) return;
    if (!activeSrc) {
      el.removeAttribute('src');
      el.load();
      setPlaying(false);
      return;
    }
    el.src = activeSrc;
    el.load();
  }, [cur, activeSrc]);

  useEffect(() => {
    const el = media.current;
    if (!el) return;
    el.volume = volume;
    el.muted = muted;
    el.defaultPlaybackRate = rate;
    el.playbackRate = rate;
  }, [volume, muted, rate, src]);

  // ── transport ────────────────────────────────────────────────────────────
  const play = useCallback(() => {
    const el = media.current;
    if (!el) return;
    if (!src) {
      const i = stepPlayable(tracks, cur, 'list', 1);
      if (i >= 0) load(tracks[i].id, true);
      return;
    }
    if (stopped) {
      // Re-load the stopped track (the media effect sees activeSrc return) and play from 00:00.
      pending.current = { seek: 0, play: true };
      setStopped(false);
      return;
    }
    el.play().catch(() => {});
  }, [src, stopped, tracks, cur, load]);
  const pause = useCallback(() => media.current?.pause(), []);
  // Stop: pause, rewind to 00:00, cancel a pending autoplay, persist, and let
  // Windows' media flyout / the edge pill go idle (MediaSession 'none').
  const stop = useCallback(() => {
    const el = media.current;
    pending.current = { seek: 0, play: false };
    if (el) {
      el.pause();
      el.removeAttribute('src');
      el.load();
    }
    setPlaying(false);
    setPos(0);
    setDur(0);
    setStopped(true);
    act.save({ isPlaying: false, positionSec: 0 });
    if (navigator.mediaSession) navigator.mediaSession.playbackState = 'none';
  }, [act]);
  const canStop = Boolean(src && !stopped);
  const toggle = useCallback(() => (media.current && !media.current.paused ? pause() : play()), [play, pause]);

  const step = useCallback(
    (dir, auto = false) => {
      const el = media.current;
      if (dir < 0 && el && prevRestarts(el.currentTime)) {
        el.currentTime = 0;
        return;
      }
      const i = stepPlayable(tracks, cur, repeat, dir, { auto });
      if (i < 0) {
        setPlaying(false);
        return;
      }
      if (tracks[i].id === cur && el && !stopped) {
        el.currentTime = 0;
        el.play().catch(() => {});
        return;
      }
      load(tracks[i].id, auto || playingRef.current);
    },
    [tracks, cur, repeat, load, stopped],
  );

  const seekTo = useCallback(
    (sec) => {
      const el = media.current;
      if (!el || !activeSrc) return;
      el.currentTime = clampTime(sec, el.duration);
      setPos(el.currentTime);
    },
    [activeSrc],
  );
  const setVol = useCallback(
    (v) => {
      const nv = clampVolume(v);
      setVolume(nv);
      const nm = nv === 0 ? muted : false;
      setMuted(nm);
      act.save({ volume: nv, muted: nm });
    },
    [act, muted],
  );
  const toggleMute = useCallback(() => {
    setMuted((v) => {
      act.save({ muted: !v });
      return !v;
    });
  }, [act]);
  const cycleRate = () => {
    const r = nextRate(rate);
    setRate(r);
    act.save({ playbackRate: r });
  };
  const cycleRepeat = () => {
    const r = nextRepeat(repeat);
    setRepeat(r);
    act.save({ repeatMode: r });
  };

  // ── window modes ─────────────────────────────────────────────────────────
  // Esc: close the library / leave Maximized·Fullscreen; tuck only a docked,
  // peeked card. A floating window is never hidden or minimized by Esc.
  const restoreOrTuck = () => {
    if (libOpen) setLibOpen(false);
    else if (expanded) act.restore();
    else if (!floating && m === 'peeked') act.setWindowMode('tucked');
  };
  const toggleFullscreen = () => (m === 'fullscreen' ? act.restore() : act.setWindowMode('fullscreen'));
  const toggleMaximize = () => (expanded ? act.restore() : act.setWindowMode('maximized'));

  // Global hotkeys (Rust) and media keys (MediaSession) share these handlers.
  hotkey.current = (a) => {
    if (a === 'play_pause') toggle();
    else if (a === 'pause') pause();
    else if (a === 'stop') stop();
    else if (a === 'prev') step(-1);
    else if (a === 'next') step(1);
    else if (a === 'vol_up') setVol(volume + VOLUME_STEP);
    else if (a === 'vol_down') setVol(volume - VOLUME_STEP);
    else if (a === 'mute') toggleMute(); // v3.3: the taskbar bar's speaker
  };

  // Local keys (focused card).
  const keyRef = useRef(null);
  keyRef.current = (e) => {
    if (e.target.closest?.('input[type=text], textarea') || e.ctrlKey || e.altKey || e.metaKey) return;
    const k = e.key;
    if (k === ' ') toggle();
    else if (k === 'f' || k === 'F') toggleFullscreen();
    else if (k === 'Escape') restoreOrTuck();
    else if (k === 'ArrowLeft') seekTo((media.current?.currentTime || 0) - SEEK_STEP);
    else if (k === 'ArrowRight') seekTo((media.current?.currentTime || 0) + SEEK_STEP);
    else if (k === 'ArrowUp') setVol(volume + VOLUME_STEP);
    else if (k === 'ArrowDown') setVol(volume - VOLUME_STEP);
    else if (k === 'm' || k === 'M') toggleMute();
    else if (k === 's' || k === 'S') stop();
    else return;
    e.preventDefault();
  };
  useEffect(() => {
    const h = (e) => keyRef.current(e);
    window.addEventListener('keydown', h);
    return () => window.removeEventListener('keydown', h);
  }, []);

  // MediaSession: hardware media keys + the Windows media flyout.
  const msRef = useRef({});
  msRef.current = { play, pause, stop, prev: () => step(-1), next: () => step(1), seekTo };
  useEffect(() => {
    const ms = navigator.mediaSession;
    if (!ms) return;
    const set = (a, fn) => {
      try {
        ms.setActionHandler(a, fn);
      } catch {
        /* unsupported action */
      }
    };
    set('play', () => msRef.current.play());
    set('pause', () => msRef.current.pause());
    set('stop', () => msRef.current.stop());
    set('previoustrack', () => msRef.current.prev());
    set('nexttrack', () => msRef.current.next());
    set('seekto', (d) => msRef.current.seekTo(d.seekTime));
    set('seekbackward', () => msRef.current.seekTo((media.current?.currentTime || 0) - SEEK_STEP));
    set('seekforward', () => msRef.current.seekTo((media.current?.currentTime || 0) + SEEK_STEP));
  }, []);
  const thumb = track ? thumbs[track.id] || track.thumb : null;
  useEffect(() => {
    const ms = navigator.mediaSession;
    if (!ms || typeof window.MediaMetadata !== 'function') return;
    ms.metadata = track ? new window.MediaMetadata({ title: cleanTitle(track.title), artist: 'FluentOS', artwork: thumb ? [{ src: thumb, sizes: '256x256' }] : [] }) : null;
  }, [track, thumb]);
  useEffect(() => {
    if (navigator.mediaSession) navigator.mediaSession.playbackState = !track || (stopped && !playing) ? 'none' : playing ? 'playing' : 'paused';
  }, [track, playing, stopped]);

  // ── media element events ─────────────────────────────────────────────────
  const ev = {
    onLoadedMetadata: (e) => {
      const el = e.currentTarget;
      const d = Number.isFinite(el.duration) ? el.duration : 0;
      setDur(d);
      const p = pending.current;
      if (p.seek > 0 && (!d || p.seek < d - 1)) el.currentTime = p.seek;
      if (track && d && Math.abs((track.durationSec || 0) - d) > 0.5) act.save({ durationFor: track.id, durationSec: d });
      if (p.play) el.play().catch(() => {});
      pending.current = { seek: 0, play: false };
    },
    onPlay: () => {
      setPlaying(true);
      setStopped(false);
      lastSave.current = Date.now();
      act.save({ isPlaying: true, currentId: cur });
    },
    onPause: (e) => {
      setPlaying(false);
      if (!e.currentTarget.ended) act.save({ isPlaying: false, positionSec: e.currentTarget.currentTime });
    },
    onTimeUpdate: (e) => {
      const tm = e.currentTarget.currentTime;
      setPos(tm);
      if (Date.now() - lastSave.current > SAVE_EVERY_MS) {
        lastSave.current = Date.now();
        act.save({ positionSec: tm, isPlaying: !e.currentTarget.paused });
      }
    },
    onSeeked: (e) => act.save({ positionSec: e.currentTarget.currentTime }),
    onEnded: () => {
      setPlaying(false);
      act.save({ isPlaying: false, positionSec: 0 });
      step(1, true);
    },
    onError: () => {
      if (!src) return;
      setPlaying(false);
      act.save({ isPlaying: false });
      showToast(t('pl.error'));
    },
  };

  // ── v3.2 taskbar bar sync ─────────────────────────────────────────────────
  // Track / play / pause / stop / end / queue-empty go out at once; progress
  // alone (timeupdate, seek) at most 1×/s, with a trailing update so the bar
  // never keeps a stale position.
  const tbSync = useRef({ key: null, at: 0, timer: 0, latest: null });
  useEffect(() => {
    if (!IS_TAURI || !view) return;
    const s = tbSync.current;
    const id = track ? cur : null;
    s.latest = {
      trackId: id,
      title: track?.title || '',
      playing: playing && !stopped,
      stopped: stopped || !track,
      progress: !stopped && dur > 0 ? Math.min(1, Math.max(0, pos / dur)) : 0,
      muted,
    };
    const send = () => {
      clearTimeout(s.timer);
      s.timer = 0;
      s.at = Date.now();
      call('player_sync_taskbar', s.latest);
    };
    const key = `${id}|${s.latest.title}|${s.latest.playing}|${s.latest.stopped}|${muted}`; // mute syncs at once
    if (key !== s.key) {
      s.key = key;
      send();
    } else if (Date.now() - s.at >= 1000) {
      send();
    } else if (!s.timer) {
      s.timer = setTimeout(send, 1000 - (Date.now() - s.at));
    }
  }, [view, cur, track, playing, stopped, pos, dur, muted]);
  useEffect(() => () => clearTimeout(tbSync.current.timer), []);

  // ── geometry reported to Rust ────────────────────────────────────────────
  const width = cardWidth(config);
  const natural = contentHeight({ kind, width, playlistOpen: showList, empty });
  const height = config?.customHeight ? Math.max(config.customHeight, showList ? PLAYLIST_H + 96 : 0) : natural;
  const reported = useRef(0);
  useEffect(() => {
    if (!view || expanded || libOpen || reported.current === natural) return;
    reported.current = natural;
    act.contentHeight(natural);
  }, [view, natural, expanded, libOpen, act]);

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.classList.toggle('acrylic', !!view?.acrylic);
    root.lang = lang;
  }, [view?.acrylic, lang]);

  // Video controls auto-hide while playing.
  const idleTimer = useRef(0);
  const wake = useCallback(() => {
    setIdle(false);
    clearTimeout(idleTimer.current);
    idleTimer.current = setTimeout(() => setIdle(true), IDLE_MS);
  }, []);
  useEffect(() => {
    if (!playing) setIdle(false);
    else wake();
    return () => clearTimeout(idleTimer.current);
  }, [playing, wake]);

  const cardMode = m === 'peeked' || m === 'pinned';
  const headDrag = useNativeDrag(act.drag, cardMode);
  const edgeDrag = useNativeDrag(act.drag, cardMode);
  const resetSize = () => act.updateConfig({ customWidth: null, customHeight: null });

  if (!view || !config) return <div className="pl-root" data-loading />;

  const edge = config.edge || 'Right';
  const TuckIcon = TUCK_ICON[edge] || ChevronsRight;
  const RepeatIcon = REPEAT_ICON[repeat] || Repeat;
  const VolIcon = muted || volume === 0 ? VolumeX : volume < 0.5 ? Volume1 : Volume2;
  const pct = progressPct(pos, dur);
  const total = stopped ? 0 : dur || track?.durationSec || 0;
  const style = IS_TAURI || expanded ? undefined : libOpen ? { width: Math.max(width, LIB_MIN_W), height: Math.max(height, LIB_MIN_H) } : { width, height };
  // Stopped: never a (frozen) video frame — the clean audio / idle card, even expanded.
  const videoMode = !empty && !stopped && kind === 'video';

  const header = (
    <div className="pl-head" {...headDrag} title={expanded ? undefined : t('pl.dragMove')}>
      <span className="pl-head-title">
        <span className="pl-head-name">{libOpen ? t('lib.title') : t('pl.title')}</span>
        {playing && <i className="pl-live" aria-hidden="true" />}
      </span>
      {(!expanded || stopped) && (
        <button className="pl-ib pl-lib-btn" data-on={libOpen || undefined} aria-pressed={libOpen} title={t(libOpen ? 'lib.backToPlayer' : 'lib.title')} onClick={() => setLibOpen(!libOpen)}>
          <Library size={14} />
          <span>{t(libOpen ? 'lib.player' : 'lib.short')}</span>
        </button>
      )}
      {!expanded && !libOpen && (
        <div className="pl-seg" role="radiogroup" aria-label={t('pl.size')}>
          {SIZE_KEYS.map(([k, label]) => {
            const on = !config.customWidth && config.sizePreset === k;
            return (
              <button
                key={k}
                role="radio"
                aria-checked={on}
                data-on={on || undefined}
                title={t(`pl.size.${k}`)}
                onClick={() => act.updateConfig({ sizePreset: k, customWidth: null, customHeight: null })}
              >
                {label}
              </button>
            );
          })}
        </div>
      )}
      {!empty && !expanded && !libOpen && (
        <button className="pl-ib" data-on={listOpen || undefined} aria-pressed={listOpen} title={t('pl.playlist')} onClick={() => setListOpen((v) => !v)}>
          <ListMusic size={14} />
        </button>
      )}
      {!expanded && (
        <button
          className="pl-ib pin-btn"
          data-on={pinOn || undefined}
          aria-pressed={pinOn}
          title={t(floating ? (onTop ? 'pl.unsetOnTop' : 'pl.setOnTop') : pinned ? 'pl.unpin' : 'pl.pin')}
          onClick={() => act.setPinned(!pinOn)}
        >
          {pinOn ? <Pin size={14} /> : <PinOff size={14} />}
        </button>
      )}
      {!empty && !libOpen && (
        <button className="pl-ib" title={t(expanded ? 'pl.restore' : 'pl.maximize')} onClick={toggleMaximize}>
          {expanded ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
        </button>
      )}
      {!expanded && (
        <button className="pl-ib" title={t(floating ? 'pl.minimize' : 'pl.tuck')} aria-label={t(floating ? 'pl.minimize' : 'pl.tuck')} onClick={() => act.setWindowMode('tucked')}>
          {floating ? <Minus size={15} /> : <TuckIcon size={14} />}
        </button>
      )}
    </div>
  );

  const seekBar = (
    <input
      className="pl-seek"
      type="range"
      min={0}
      max={total || 1}
      step={0.1}
      value={Math.min(pos, total || 1)}
      disabled={!activeSrc}
      aria-label={formatTime(pos)}
      style={{ '--p': `${pct}%` }}
      onChange={(e) => seekTo(Number(e.target.value))}
    />
  );

  const controls = (
    <div className="pl-ctl">
      <button className="pl-ib" title={t(`pl.repeat.${repeat}`)} data-on={repeat !== 'list' || undefined} onClick={cycleRepeat}>
        <RepeatIcon size={15} />
      </button>
      <button className="pl-ib" title={t('pl.prev')} onClick={() => step(-1)}>
        <SkipBack size={16} />
      </button>
      <button className="pl-play" title={t(playing ? 'pl.pause' : 'pl.play')} aria-label={t(playing ? 'pl.pause' : 'pl.play')} onClick={toggle}>
        {playing ? <Pause size={18} /> : <Play size={18} />}
      </button>
      <button className="pl-ib pl-stop" title={`${t('pl.stop')} (S)`} aria-label={t('pl.stop')} disabled={!canStop} onClick={stop}>
        <Square size={14} />
      </button>
      <button className="pl-ib" title={t('pl.next')} onClick={() => step(1)}>
        <SkipForward size={16} />
      </button>
      <span className="pl-time">
        {formatTime(pos)} / {formatTime(total)}
      </span>
      <span className="pl-vol" onWheel={(e) => setVol(volume + (e.deltaY < 0 ? VOLUME_STEP : -VOLUME_STEP))} title={t('pl.volume', { n: Math.round(volume * 100) })}>
        <button className="pl-ib pl-mute" data-muted={muted || undefined} title={t(muted ? 'pl.unmute' : 'pl.mute')} aria-label={t(muted ? 'pl.unmute' : 'pl.mute')} aria-pressed={muted} onClick={toggleMute}>
          <VolIcon size={15} />
        </button>
        <input
          className="pl-vol-range"
          type="range"
          min={0}
          max={1}
          step={0.01}
          value={muted ? 0 : volume}
          aria-label={t('pl.volume', { n: Math.round(volume * 100) })}
          style={{ '--p': `${(muted ? 0 : volume) * 100}%` }}
          onChange={(e) => setVol(Number(e.target.value))}
        />
      </span>
      <button className="pl-rate" title={t('pl.rate')} data-on={rate !== 1 || undefined} onClick={cycleRate}>
        {formatRate(rate)}
      </button>
      {videoMode && (
        <button className="pl-ib" title={t(m === 'fullscreen' ? 'pl.restore' : 'pl.fullscreen')} onClick={toggleFullscreen}>
          {m === 'fullscreen' ? <Minimize2 size={15} /> : <Expand size={15} />}
        </button>
      )}
    </div>
  );

  return (
    <div
      className="pl-root"
      style={style}
      data-kind={empty ? 'empty' : stopped ? 'audio' : kind}
      data-stopped={stopped || undefined}
      data-mode={m}
      data-floating={floating || undefined}
      data-snap={mode?.snapEdge || undefined}
      data-expanded={expanded || undefined}
      data-list={showList || undefined}
      data-lib={libOpen || undefined}
      data-idle={(videoMode && playing && idle) || undefined}
      data-size={config.customWidth ? 'custom' : config.sizePreset}
      data-mock={IS_TAURI ? undefined : ''}
      aria-label={t('pl.title')}
      onPointerEnter={act.pointerEnter}
      onPointerLeave={act.pointerLeave}
      onPointerMove={videoMode ? wake : undefined}
      onContextMenu={(e) => e.preventDefault()}
    >
      {/* Hidden (not unmounted) while the Library is open: playback never stops. */}
      <div className="pl-stage" inert={libOpen ? '' : undefined} aria-hidden={libOpen || undefined}>
        <video
          ref={media}
          className="pl-media"
          playsInline
          preload="metadata"
          onClick={videoMode ? toggle : undefined}
          onDoubleClick={videoMode ? toggleFullscreen : undefined}
          {...ev}
        />
        {empty ? (
          <div className="pl-card">
            {header}
            <div className="pl-empty">
              <span className="pl-empty-icon" aria-hidden="true">
                <Music2 size={15} />
                <Video size={15} />
              </span>
              <span className="pl-empty-title">{t('pl.empty')}</span>
              <span className="pl-empty-sub">{t('pl.emptySub')}</span>
              <div className="pl-empty-btns">
                <button className="pl-chip lib-primary" onClick={act.pickFiles}>
                  <FilePlus2 size={13} /> {t('pl.addFiles')}
                </button>
                <button className="pl-chip" onClick={act.pickFolder}>
                  <FolderPlus size={13} /> {t('pl.addFolder')}
                </button>
              </div>
              {(view.library?.tracks?.length ?? 0) > 0 && (
                <button className="pl-link" onClick={() => setLibOpen(true)}>
                  <Library size={12} /> {t('pl.openLibrary')}
                </button>
              )}
            </div>
          </div>
        ) : videoMode ? (
          <div className="pl-overlay">
            {header}
            <div className="pl-overlay-foot">
              <div className="pl-vtitle">{cleanTitle(track?.title)}</div>
              {seekBar}
              {controls}
            </div>
          </div>
        ) : (
          <div className="pl-card">
            {header}
            <div className="pl-meta">
              <span className="pl-art" data-playing={playing || undefined}>{thumb ? <img src={thumb} alt="" draggable={false} /> : track?.mediaKind === 'video' ? <Video size={18} /> : <Music2 size={18} />}</span>
              <span className="pl-meta-text">
                <span className="pl-title" title={track?.title}>
                  {track ? cleanTitle(track.title) : t('pl.nothing')}
                </span>
                <span className="pl-sub">
                  {track?.missing ? t('pl.missing') : stopped ? t('pl.stopped') : track ? `${track.ext.toUpperCase()}${rate !== 1 ? ` · ${formatRate(rate)}` : ''}` : ''}
                </span>
              </span>
            </div>
            {seekBar}
            {controls}
          </div>
        )}
      </div>
      {showList && (
        <PlaylistDrawer
          t={t}
          tracks={tracks}
          currentId={cur}
          playing={playing}
          onPlay={(id) => (id === cur ? toggle() : load(id, true))}
          onRemove={act.remove}
          onClear={act.clear}
          onReorder={act.reorder}
          onPickFiles={act.pickFiles}
          onPickFolder={act.pickFolder}
        />
      )}
      {libOpen && (
        <div className="pl-libwrap">
          {header}
          <LibraryView
            t={t}
            view={view}
            thumbs={thumbs}
            currentId={cur}
            playing={playing}
            pos={pos}
            dur={total}
            act={act}
            onToggle={toggle}
            onStop={stop}
            canStop={canStop}
            stopped={stopped}
            onPrev={() => step(-1)}
            onNext={() => step(1)}
            muted={muted}
            onToggleMute={toggleMute}
            onSeek={seekTo}
            onPlayQueued={(id) => (id === cur ? play() : load(id, true))}
            onRemoveQueued={act.remove}
            onBack={() => setLibOpen(false)}
          />
        </div>
      )}
      {cardMode &&
        resizeHandles(floating ? null : edge).map((d) => (
          <div
            key={d}
            className="pl-rz"
            data-dir={d}
            title={t('pl.resize')}
            {...edgeDrag}
            onPointerDown={(e) => edgeDrag.onPointerDown(e, d)}
            onDoubleClick={resetSize}
          />
        ))}
      {cardMode && <span className="pl-grip" data-edge={floating ? 'Floating' : edge} aria-hidden="true" />}
      {dropHint && <div className="pl-drop">{t('pl.dropHint')}</div>}
      {toast && (
        <div className="pl-toast" key={toast.key} role="status">
          {toast.text}
        </div>
      )}
    </div>
  );
}
