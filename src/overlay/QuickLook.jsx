import React, { useEffect, useMemo, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, Copy, ExternalLink, File, FileArchive, FileCode, FileText, Film, Folder, FolderOpen, Image as ImageIcon, MonitorPlay, Music, PackageOpen, X } from 'lucide-react';
import { createTranslator } from '../i18n/index.js';
import { formatSize } from './capsuleLogic.js';
import { clampZoom, parseMarkdown, quickLookActions, stepForKey, tokenizeLine, wheelZoom } from './quickLookLogic.js';

/**
 * v4.2-Step 2: Spacebar QuickLook (`OverlayMode::QuickLook`, inside the
 * reused `context-overlay` WebView). Paths never leave Rust except for display;
 * images / media stream from `/media/{id}`, the WebView only says "step ±1" or
 * names an action. Markdown and code render as plain React elements (no HTML
 * injection anywhere).
 */
const thumbUrl = (key) => `http://fluent-asset.localhost/thumb/${key}`;
const ACTION_ICON = { extract: PackageOpen, playInMiniPlayer: MonitorPlay, copyText: Copy, reveal: FolderOpen, open: ExternalLink };

function kindIcon(p) {
  if (p.kind === 'image') return ImageIcon;
  if (p.kind === 'archive') return FileArchive;
  if (p.kind === 'folder') return Folder;
  if (p.kind === 'media') return p.isVideo ? Film : Music;
  if (p.kind === 'text') return p.langHint === 'markdown' || p.langHint === 'plain' ? FileText : FileCode;
  return File;
}
const kindLabel = (p, t) => (p.kind === 'media' ? t(p.isVideo ? 'ql.kind.video' : 'ql.kind.audio') : t(`ql.kind.${p.kind}`));
const formatDate = (ms, lang) => (ms ? new Date(ms).toLocaleString(lang, { year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }) : '—');

// ── Markdown (safe AST → React) ────────────────────────────────────────────

function Inlines({ nodes }) {
  return nodes.map((n, i) => {
    switch (n.type) {
      case 'strong':
        return (
          <strong key={i}>
            <Inlines nodes={n.children} />
          </strong>
        );
      case 'em':
        return (
          <em key={i}>
            <Inlines nodes={n.children} />
          </em>
        );
      case 'code':
        return (
          <code key={i} className="ql-icode">
            {n.text}
          </code>
        );
      case 'link':
        // Inert: shown as a label, the URL only as a tooltip (never navigable).
        return (
          <span key={i} className="ql-link" title={n.url}>
            <Inlines nodes={n.children} />
          </span>
        );
      default:
        return <React.Fragment key={i}>{n.text}</React.Fragment>;
    }
  });
}

function Blocks({ blocks }) {
  return blocks.map((b, i) => {
    switch (b.type) {
      case 'heading': {
        const H = `h${b.level}`;
        return (
          <H key={i}>
            <Inlines nodes={b.children} />
          </H>
        );
      }
      case 'code':
        return (
          <pre key={i} className="ql-md-code">
            {b.text.split('\n').map((line, j) => (
              <div key={j}>
                <Tokens line={line} lang={b.lang} />
              </div>
            ))}
          </pre>
        );
      case 'list': {
        const L = b.ordered ? 'ol' : 'ul';
        return (
          <L key={i} start={b.ordered && b.start !== 1 ? b.start : undefined}>
            {b.items.map((it, j) => (
              <li key={j} data-task={it.checked == null ? undefined : it.checked ? 'done' : 'open'}>
                {it.checked != null && <span className="ql-task" aria-hidden="true" />}
                <Inlines nodes={it.children} />
              </li>
            ))}
          </L>
        );
      }
      case 'quote':
        return (
          <blockquote key={i}>
            <Blocks blocks={b.blocks} />
          </blockquote>
        );
      case 'hr':
        return <hr key={i} />;
      default:
        return (
          <p key={i}>
            <Inlines nodes={b.children} />
          </p>
        );
    }
  });
}

const LANG_ALIAS = { javascript: 'js', jsx: 'js', typescript: 'ts', tsx: 'ts', rs: 'rust', py: 'python', sh: 'shell', bash: 'shell', ps1: 'shell', powershell: 'shell', yml: 'yaml', cpp: 'c', cs: 'c', java: 'c', go: 'c' };
function Tokens({ line, lang }) {
  return tokenizeLine(line, LANG_ALIAS[lang] ?? lang).map((tok, k) =>
    tok.t === 'plain' ? (
      <React.Fragment key={k}>{tok.v}</React.Fragment>
    ) : (
      <span key={k} className={`tk-${tok.t}`}>
        {tok.v}
      </span>
    ),
  );
}

function CodeView({ text, lang }) {
  const lines = useMemo(() => text.split(/\r?\n/), [text]);
  const width = String(lines.length).length;
  return (
    <div className="ql-code" style={{ '--gutter': `${width + 1}ch` }}>
      {lines.map((line, i) => (
        <div key={i} className="ql-line">
          <span className="ql-ln">{i + 1}</span>
          <span className="ql-lc">
            <Tokens line={line} lang={lang} />
          </span>
        </div>
      ))}
    </div>
  );
}

function TextView({ p, t, mdSource, setMdSource }) {
  const isMd = p.langHint === 'markdown';
  const blocks = useMemo(() => (isMd ? parseMarkdown(p.text ?? '') : null), [isMd, p.text]);
  return (
    <div className="ql-text">
      {p.truncated && <div className="ql-banner">{t('ql.truncated')}</div>}
      {isMd && (
        <div className="ql-seg" role="tablist">
          <button role="tab" aria-selected={!mdSource} data-on={!mdSource || undefined} onClick={() => setMdSource(false)}>
            {t('ql.preview')}
          </button>
          <button role="tab" aria-selected={mdSource} data-on={mdSource || undefined} onClick={() => setMdSource(true)}>
            {t('ql.source')}
          </button>
        </div>
      )}
      <div className="ql-scroll" tabIndex={-1} data-scroll>
        {isMd && !mdSource ? (
          <article className="ql-md">
            <Blocks blocks={blocks} />
          </article>
        ) : (
          <CodeView text={p.text ?? ''} lang={isMd ? 'plain' : p.langHint} />
        )}
      </div>
    </div>
  );
}

// ── image: wheel zoom, drag-to-pan, double-click = fit ─────────────────────

function ImageView({ p, t }) {
  const [zoom, setZoom] = useState(null); // null = Fit
  const [fit, setFit] = useState(1); // the Fit scale, measured from layout (never during render)
  const box = useRef(null);
  const img = useRef(null);
  const pan = useRef(null);
  const natural = () => ({ w: p.width || img.current?.naturalWidth || 1, h: p.height || img.current?.naturalHeight || 1 });
  // Fit = the scale at which the whole image fits the box (24 px breathing room), capped at 100 %.
  const measureFit = () => {
    const b = box.current;
    if (!b) return;
    const n = natural();
    setFit(Math.min(1, Math.max(0.01, (b.clientWidth - 24) / n.w), Math.max(0.01, (b.clientHeight - 24) / n.h)));
  };
  useEffect(() => {
    const b = box.current;
    if (!b) return undefined;
    measureFit();
    const ro = new ResizeObserver(measureFit);
    ro.observe(b);
    return () => ro.disconnect();
  }, [p.mediaUrl]); // eslint-disable-line react-hooks/exhaustive-deps
  const fitScale = () => fit;
  const onWheel = (e) => {
    e.preventDefault();
    const b = box.current;
    const from = zoom ?? fitScale();
    const to = wheelZoom(from, e.deltaY);
    if (!b) return setZoom(to);
    // Keep the point under the cursor in place.
    const r = b.getBoundingClientRect();
    const cx = e.clientX - r.left + b.scrollLeft;
    const cy = e.clientY - r.top + b.scrollTop;
    setZoom(to);
    requestAnimationFrame(() => {
      const k = to / from;
      b.scrollLeft = cx * k - (e.clientX - r.left);
      b.scrollTop = cy * k - (e.clientY - r.top);
    });
  };
  useEffect(() => {
    const b = box.current;
    if (!b) return undefined;
    b.addEventListener('wheel', onWheel, { passive: false });
    return () => b.removeEventListener('wheel', onWheel);
  });
  const zoomed = zoom != null;
  const n = natural();
  return (
    <div className="ql-img">
      <div
        ref={box}
        className="ql-img-box"
        data-zoomed={zoomed && zoom > fitScale() + 0.001 ? '' : undefined}
        onDoubleClick={() => setZoom(null)}
        onPointerDown={(e) => {
          if (e.button !== 0 || !zoomed) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          pan.current = { x: e.clientX, y: e.clientY, l: box.current.scrollLeft, t: box.current.scrollTop };
        }}
        onPointerMove={(e) => {
          const s = pan.current;
          if (!s) return;
          box.current.scrollLeft = s.l - (e.clientX - s.x);
          box.current.scrollTop = s.t - (e.clientY - s.y);
        }}
        onPointerUp={() => (pan.current = null)}
        onPointerCancel={() => (pan.current = null)}
      >
        <img
          ref={img}
          onLoad={measureFit}
          src={p.mediaUrl}
          alt={p.name}
          draggable={false}
          data-zoomed={zoomed || undefined}
          style={zoomed ? { width: `${Math.round(n.w * clampZoom(zoom))}px`, height: `${Math.round(n.h * clampZoom(zoom))}px` } : undefined}
        />
      </div>
      <div className="ql-zoom" title={t('ql.zoomHint')}>
        <button onClick={() => setZoom(null)} data-on={!zoomed || undefined}>
          {t('ql.fit')}
        </button>
        <span>{`${Math.round((zoomed ? clampZoom(zoom) : fit) * 100)}%`}</span>
      </div>
    </div>
  );
}

// ── media: stream /media/{id}; never leaks audio after stepping / closing ───

function MediaView({ p }) {
  const ref = useRef(null);
  useEffect(() => {
    const el = ref.current;
    return () => {
      if (!el) return;
      el.pause();
      el.removeAttribute('src');
      el.load();
    };
  }, [p.mediaUrl]);
  return (
    <div className="ql-media" data-video={p.isVideo || undefined}>
      {p.isVideo ? (
        <video ref={ref} key={p.mediaUrl} src={p.mediaUrl} controls autoPlay playsInline />
      ) : (
        <>
          <div className="ql-media-art">
            <Music size={46} strokeWidth={1.4} />
            <span>{p.name}</span>
          </div>
          <audio ref={ref} key={p.mediaUrl} src={p.mediaUrl} controls autoPlay />
        </>
      )}
    </div>
  );
}

function EntryList({ entries, total, footer, t, emptyLabel }) {
  return (
    <div className="ql-scroll" tabIndex={-1} data-scroll>
      {entries.length === 0 ? (
        <div className="ql-empty">{emptyLabel}</div>
      ) : (
        <ul className="ql-list">
          {entries.map((e, i) => (
            <li key={`${e.name}-${i}`} data-dir={e.isDir || undefined}>
              {e.isDir ? <Folder size={15} className="ql-li-icon" /> : <File size={15} className="ql-li-icon" />}
              <span className="ql-li-name" title={e.name}>
                {e.name}
              </span>
              <span className="ql-li-size">{e.isDir || e.size == null ? '' : formatSize(e.size)}</span>
            </li>
          ))}
          {total > entries.length && <li className="ql-more">{t('ql.more', { n: total - entries.length })}</li>}
        </ul>
      )}
      {footer}
    </div>
  );
}

function GenericView({ p, t }) {
  const Icon = kindIcon(p);
  const rows = [
    [t('ql.type'), p.kind === 'folder' ? t('ql.kind.folder') : p.ext ? t('ql.fileType', { ext: p.ext.toUpperCase() }) : t('ql.kind.generic')],
    p.kind !== 'folder' && [t('ql.size'), formatSize(p.size)],
    [t('ql.modified'), formatDate(p.modifiedMs, p.lang)],
    [t('ql.location'), p.parentDir],
  ].filter(Boolean);
  return (
    <div className="ql-generic">
      <div className="ql-generic-icon">{p.icon ? <img src={thumbUrl(p.icon)} alt="" draggable={false} /> : <Icon size={56} strokeWidth={1.3} />}</div>
      <div className="ql-generic-name">{p.name}</div>
      <dl className="ql-details">
        {rows.map(([k, v]) => (
          <React.Fragment key={k}>
            <dt>{k}</dt>
            <dd title={v}>{v}</dd>
          </React.Fragment>
        ))}
      </dl>
      {p.kind === 'generic' && <div className="ql-hint">{t('ql.noPreview')}</div>}
    </div>
  );
}

function Body({ p, t, mdSource, setMdSource }) {
  switch (p.kind) {
    case 'image':
      return <ImageView key={p.path} p={p} t={t} />;
    case 'text':
      return <TextView p={p} t={t} mdSource={mdSource} setMdSource={setMdSource} />;
    case 'media':
      return <MediaView key={p.path} p={p} />;
    case 'archive':
      return (
        <div className="ql-archive">
          <div className="ql-summary">
            <FileArchive size={15} />
            <span>{[t('ql.archiveTotal', { n: p.totalEntries }), p.totalUncompressed != null && t('ql.archiveSize', { size: formatSize(p.totalUncompressed) }), p.subtitle].filter(Boolean).join(' · ')}</span>
          </div>
          <EntryList entries={p.entries} total={p.totalEntries} t={t} emptyLabel={p.subtitle || '—'} />
        </div>
      );
    case 'folder':
      return (
        <div className="ql-folder">
          <div className="ql-summary">
            {p.icon ? <img className="ql-sum-thumb" src={thumbUrl(p.icon)} alt="" draggable={false} /> : <Folder size={15} />}
            <span>{t('ql.folderTotal', { n: p.totalChildren })}</span>
            <span className="ql-sum-dim">{formatDate(p.modifiedMs, p.lang)}</span>
          </div>
          <EntryList entries={p.children} total={p.totalChildren} t={t} emptyLabel={t('ql.empty')} />
        </div>
      );
    default:
      return <GenericView p={p} t={t} />;
  }
}

export default function QuickLook({ payload: p, call }) {
  const t = useMemo(() => createTranslator(p.lang), [p.lang]);
  const [mdSource, setMdSource] = useState(false);
  const [copied, setCopied] = useState(false);
  const [dragging, setDragging] = useState(false);
  const drag = useRef({ on: false, raf: 0 });
  const kindRef = useRef(p.kind);
  kindRef.current = p.kind;
  const root = useRef(null);

  useEffect(() => setCopied(false), [p.path]);

  const act = async (action) => {
    const r = await call('quicklook_action', { action });
    if (action === 'copyText' && r.ok) {
      setCopied(true);
      setTimeout(() => setCopied(false), 1400);
    }
  };
  const step = (delta) => call('quicklook_step', { delta });

  // Space / Esc close (focus goes back to Explorer); arrows step; Enter opens.
  useEffect(() => {
    const key = (e) => {
      if (e.isComposing || e.ctrlKey || e.altKey || e.metaKey) return;
      if (e.key === ' ' || e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        if (!e.repeat) call('quicklook_action', { action: 'close' });
        return;
      }
      if (e.key === 'Enter') {
        if (e.target.closest?.('button')) return;
        e.preventDefault();
        call('quicklook_action', { action: 'open' });
        return;
      }
      const d = stepForKey(e.key, kindRef.current);
      if (d) {
        e.preventDefault();
        call('quicklook_step', { delta: d });
      } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
        // Scrolling kinds: Up / Down scroll the content even before it is focused.
        const sc = root.current?.querySelector('[data-scroll]');
        if (sc && !sc.contains(document.activeElement)) {
          e.preventDefault();
          sc.scrollBy({ top: e.key === 'ArrowUp' ? -40 : 40 });
        }
      }
    };
    window.addEventListener('keydown', key, true);
    return () => window.removeEventListener('keydown', key, true);
  }, [call]);

  // Header drag (Rust moves the window, backdrop and hook rect together).
  const onHeadDown = (e) => {
    if (e.button !== 0 || e.target.closest('button')) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current.on = true;
    setDragging(true);
    call('overlay_drag', { phase: 'start' });
  };
  const onHeadMove = () => {
    const d = drag.current;
    if (!d.on || d.raf) return;
    d.raf = requestAnimationFrame(() => {
      d.raf = 0;
      if (d.on) call('overlay_drag', { phase: 'move' });
    });
  };
  const onHeadEnd = () => {
    const d = drag.current;
    if (!d.on) return;
    d.on = false;
    if (d.raf) cancelAnimationFrame(d.raf);
    d.raf = 0;
    setDragging(false);
    call('overlay_drag', { phase: 'end' });
  };

  const Icon = kindIcon(p);
  const meta = [
    kindLabel(p, t),
    p.kind !== 'folder' && formatSize(p.size),
    p.width && p.height && t('ql.dims', { w: p.width, h: p.height }),
    p.kind === 'text' && p.lineCount != null && t('ql.lines', { n: p.lineCount }),
  ].filter(Boolean);

  return (
    <div className="ql" ref={root} data-kind={p.kind}>
      <header
        className="ql-head"
        data-dragging={dragging || undefined}
        onPointerDown={onHeadDown}
        onPointerMove={onHeadMove}
        onPointerUp={onHeadEnd}
        onPointerCancel={onHeadEnd}
        onLostPointerCapture={onHeadEnd}
      >
        <span className="ql-badge" data-kind={p.kind}>
          {p.icon && (p.kind === 'generic' || p.kind === 'folder') ? <img src={thumbUrl(p.icon)} alt="" draggable={false} /> : <Icon size={17} strokeWidth={1.8} />}
        </span>
        <span className="ql-title">
          <span className="ql-name" title={p.path}>
            {p.name}
          </span>
          <span className="ql-meta">{meta.join(' · ')}</span>
        </span>
        {p.totalSiblings > 1 && (
          <span className="ql-nav">
            <button onClick={() => step(-1)} disabled={p.index <= 0} title={t('ql.prev')} aria-label={t('ql.prev')}>
              <ChevronLeft size={16} />
            </button>
            <span className="ql-pos">{t('ql.pos', { n: p.index + 1, total: p.totalSiblings })}</span>
            <button onClick={() => step(1)} disabled={p.index >= p.totalSiblings - 1} title={t('ql.next')} aria-label={t('ql.next')}>
              <ChevronRight size={16} />
            </button>
          </span>
        )}
        <span className="ql-actions">
          {quickLookActions(p).map((a) => {
            const AIcon = ACTION_ICON[a];
            const iconOnly = a === 'reveal';
            const label = a === 'copyText' && copied ? t('ql.copied') : t(`ql.act.${a}`);
            return (
              <button key={a} className="ql-btn" data-act={a} data-primary={a === 'open' || undefined} onClick={() => act(a)} title={t(`ql.act.${a}`)} aria-label={t(`ql.act.${a}`)}>
                <AIcon size={14} />
                {!iconOnly && <span>{label}</span>}
              </button>
            );
          })}
          <button className="ql-btn ql-close" onClick={() => call('quicklook_action', { action: 'close' })} title={t('ql.close')} aria-label={t('ql.close')}>
            <X size={15} />
          </button>
        </span>
      </header>
      <div className="ql-body" key={p.kind === 'text' ? p.path : undefined}>
        <Body p={p} t={t} mdSource={mdSource} setMdSource={setMdSource} />
      </div>
    </div>
  );
}
