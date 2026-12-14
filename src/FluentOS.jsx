/**
 * FluentOS · Win11 Reimagined
 * A single-file, high-fidelity desktop OS prototype.
 * React + Tailwind CSS + lucide-react.
 */
import React, { useState, useEffect, useRef, useCallback, useLayoutEffect, useMemo } from 'react';
import {
  Copy, Scissors, PencilLine, Trash2, Share2, Wand2, Sparkles, ZoomIn, RefreshCw, FileArchive, FileText,
  Folder, FolderOpen, Eye, FilePlus2, LayoutGrid, Palette, Wifi, WifiOff, Volume2, VolumeX, BatteryMedium,
  MousePointerClick, CircleDot, X, Play, Pause, SkipForward, SkipBack, Music2, Globe, Mail, Terminal, Settings,
  Download, Monitor, Search, ChevronRight, Home, Image as ImageIcon, Check, Undo2, Layers, Inbox, Minus, Square,
  ClipboardPaste, Briefcase, Package, FileDown, Magnet, Loader2, CalendarDays, StickyNote, Clock, Bell, ArrowRight,
  Copy as CopyIcon, Maximize2, Minimize2, Rows3, PanelsTopLeft, FileType2, Lightbulb,
} from 'lucide-react';

/* ────────────────────────────────────────────────────────────────────────── */
/* Constants & helpers                                                       */
/* ────────────────────────────────────────────────────────────────────────── */

const EASE = 'cubic-bezier(0.22, 1, 0.36, 1)';

const WALLPAPERS = [
  { id: 'bloom', name: 'Bloom', accent: '#6cb4ff', tint: '45,85,170', base: '#070d24', blobs: ['#2f6bff', '#7b5cff', '#00b7ff', '#1b2a7a'], petals: ['#3d8bff', '#8e7bff', '#5fd4ff'] },
  { id: 'aurora', name: 'Aurora', accent: '#45e3bb', tint: '20,105,100', base: '#03141a', blobs: ['#00b894', '#6c5ce7', '#00cec9', '#0c4a46'], petals: ['#2ee6b6', '#7d6bff', '#3ad1ff'] },
  { id: 'ember', name: 'Ember', accent: '#ff9566', tint: '150,55,45', base: '#170812', blobs: ['#ff5e62', '#ff9f43', '#c44569', '#4a1030'], petals: ['#ff7a59', '#ffb347', '#ff4f8b'] },
];

let _uid = 100;
const nid = (p = 'f') => `${p}${++_uid}`;
const extOf = (n) => (n.includes('.') ? n.split('.').pop().toLowerCase() : '');
const baseOf = (n) => (n.includes('.') ? n.slice(0, n.lastIndexOf('.')) : n);
const KIND = { png: 'image', jpg: 'image', jpeg: 'image', webp: 'image', zip: 'archive', md: 'doc', txt: 'doc', docx: 'doc', pdf: 'doc' };
const kindOf = (f) => (f.isFolder ? 'folder' : KIND[extOf(f.name)] || 'doc');
const fmtSize = (kb) => (kb >= 1024 ? `${(kb / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(kb))} KB`);
const KIND_LABEL = { image: 'Image', archive: 'Compressed archive', doc: 'Document', folder: 'Folder' };
const describe = (f) => {
  const k = kindOf(f);
  if (k === 'folder') return `Folder · ${f.children?.length ?? 0} items`;
  if (k === 'image') return `${extOf(f.name).toUpperCase()} · ${f.w}×${f.h} · ${fmtSize(f.size)}`;
  return `${extOf(f.name).toUpperCase()} ${KIND_LABEL[k]} · ${fmtSize(f.size)}`;
};

const ROADMAP = `# FluentOS Roadmap — Q1

## Goals
- Ship Desktop Shelves with spatial drag & drop
- Context-aware right-click menu (smart + radial)
- Dock auto-hide when windows are maximized

## Risks
- Acrylic blur performance on low-end GPUs
- Discoverability of double-click gestures

## Next steps
- Usability study with 12 participants
- Performance budget: 60fps on integrated graphics`;

const NOTES = `Meeting notes — Dec 2

Attendees: Design, Shell team, Perf
- Agreed the Temporary Drop Shelf should slide from the left edge
- Radial menu stays opt-in for power users
- Dock magnification capped at 1.45x to avoid layout jumps
Action items:
- Prototype capsule music controls
- Write telemetry plan for smart actions`;

const SPECS = `FluentOS Shell Specification v0.4

1. Materials: Mica for long-lived surfaces, Acrylic for transient UI.
2. Motion: all transitions use cubic-bezier(0.22, 1, 0.36, 1).
3. Context menus show at most 5 dynamic actions.
4. Dock floats 10px above the bottom edge with a 16px radius.
5. Shelves are collapsible zones restored by double-click.`;

const INITIAL_FILES = [
  { id: 'f1', name: 'Hero-Banner.png', shelf: 'projects', size: 3270, hue: 214, w: 2400, h: 1350 },
  { id: 'f2', name: 'Roadmap-Q1.md', shelf: 'projects', size: 6, content: ROADMAP },
  { id: 'f3', name: 'Brand-Portrait.png', shelf: 'projects', size: 1840, hue: 320, w: 1080, h: 1350 },
  { id: 'f4', name: 'Meeting-Notes.txt', shelf: 'projects', size: 2, content: NOTES },
  { id: 'f5', name: 'Shell-Specs.docx', shelf: 'projects', size: 148, content: SPECS },
  {
    id: 'f6', name: 'assets-pack.zip', shelf: 'drop', size: 12400,
    archive: { single: false, items: [{ name: 'icons', isFolder: true }, { name: 'logo.svg' }, { name: 'readme.txt' }, { name: 'fonts', isFolder: true }] },
  },
  {
    id: 'f7', name: 'design-system.zip', shelf: 'drop', size: 8600,
    archive: { single: true, items: [{ name: 'design-system', isFolder: true, children: ['tokens.json', 'components/', 'README.md', 'icons/'] }] },
  },
  { id: 'f8', name: 'Screenshot 2026-12-02.png', shelf: 'drop', size: 920, hue: 158, w: 1920, h: 1080 },
  { id: 'f9', name: 'Invoice-Nov.pdf', shelf: 'drop', size: 210, content: 'Invoice #2026-11\nTotal due: $4,280.00\nDue date: Dec 15, 2026\n- Design services: $3,600\n- Prototype hosting: $680' },
];

const INITIAL_DOWNLOADS = [
  { id: 'd1', name: 'wallpaper-4k.jpg', size: 5400, hue: 265, w: 3840, h: 2160 },
  { id: 'd2', name: 'setup-notes.md', size: 4, content: '# Setup notes\n- Install dependencies\n- Run the dev server\n- Open localhost' },
  { id: 'd3', name: 'trip-photos.zip', size: 48200, archive: { single: false, items: [{ name: 'IMG_001.jpg' }, { name: 'IMG_002.jpg' }, { name: 'IMG_003.jpg' }] } },
  { id: 'd4', name: 'Report-Final.pdf', size: 1320, content: 'Quarterly report\n- Revenue up 18%\n- Churn down 2 points\n- Two new enterprise customers' },
  { id: 'd5', name: 'avatar.png', size: 210, hue: 30, w: 512, h: 512 },
];

const TRACKS = [
  { title: 'Neon Drift', artist: 'Lumen Arcade', len: 214, colors: ['#ff4fd8', '#6c5cff', '#00e1ff'] },
  { title: 'Glass Horizons', artist: 'Mica Waves', len: 187, colors: ['#ffb347', '#ff5e62', '#7b2ff7'] },
  { title: 'Soft Focus', artist: 'Acrylic Dreams', len: 242, colors: ['#43e97b', '#38f9d7', '#2f6bff'] },
];

const ONBOARDING = [
  { id: 'shelves', label: 'Double-click the desktop' },
  { id: 'menu', label: 'Right-click a file' },
  { id: 'drag', label: 'Drag a file' },
  { id: 'dock', label: 'Open a dock stack' },
  { id: 'max', label: 'Maximize Explorer' },
];

const summarize = (f) => {
  const lines = (f.content || '').split('\n').map((l) => l.trim()).filter(Boolean);
  const bullets = lines.filter((l) => l.startsWith('-') || /^\d+\./.test(l)).map((l) => l.replace(/^(-|\d+\.)\s*/, ''));
  const heads = lines.filter((l) => l.startsWith('#')).map((l) => l.replace(/^#+\s*/, ''));
  const out = [];
  if (heads[0]) out.push(`Topic: ${heads[0]}.`);
  bullets.slice(0, 3).forEach((b) => out.push(b));
  if (!out.length) out.push(lines[0] || 'Empty document.');
  return out;
};

/* ────────────────────────────────────────────────────────────────────────── */
/* Global styles (kept in-file so the component is fully self-contained)      */
/* ────────────────────────────────────────────────────────────────────────── */

const STYLES = `
.fx-glass{background:linear-gradient(135deg,rgba(255,255,255,.13),rgba(255,255,255,.04)),rgba(var(--tint),.16);
  backdrop-filter:blur(28px) saturate(165%);-webkit-backdrop-filter:blur(28px) saturate(165%);
  border:1px solid rgba(255,255,255,.14);box-shadow:inset 0 1px 0 rgba(255,255,255,.26),0 18px 50px -18px rgba(0,0,0,.55);}
.fx-glass-strong{background:linear-gradient(160deg,rgba(255,255,255,.10),rgba(255,255,255,.02)),rgba(16,18,30,.62);
  backdrop-filter:blur(40px) saturate(180%);-webkit-backdrop-filter:blur(40px) saturate(180%);
  border:1px solid rgba(255,255,255,.13);box-shadow:inset 0 1px 0 rgba(255,255,255,.2),0 24px 60px -16px rgba(0,0,0,.65);}
.fx-mica{background:linear-gradient(180deg,rgba(var(--tint),.22),rgba(14,16,26,.86) 140px),rgba(14,16,26,.9);
  backdrop-filter:blur(50px) saturate(150%);-webkit-backdrop-filter:blur(50px) saturate(150%);}
.fx-ease{transition-timing-function:${EASE};}
@keyframes fx-drift{0%{transform:translate(0,0) scale(1)}100%{transform:translate(70px,-50px) scale(1.18)}}
@keyframes fx-spin{to{transform:rotate(360deg)}}
@keyframes fx-bar{0%,100%{transform:scaleY(.25)}50%{transform:scaleY(1)}}
@keyframes fx-bounce{0%,100%{transform:translateY(0)}30%{transform:translateY(-16px)}55%{transform:translateY(0)}75%{transform:translateY(-6px)}}
@keyframes fx-pop{from{opacity:0;transform:scale(.92) translateY(6px)}to{opacity:1;transform:none}}
@keyframes fx-radial{from{opacity:0;transform:scale(.55) rotate(-25deg)}to{opacity:1;transform:none}}
@keyframes fx-progress{from{width:0}to{width:100%}}
@keyframes fx-toast{from{opacity:0;transform:translateX(30px) scale(.96)}to{opacity:1;transform:none}}
@keyframes fx-new{0%{box-shadow:0 0 0 0 var(--accent)}100%{box-shadow:0 0 0 14px transparent}}
@keyframes fx-shimmer{0%{background-position:-200% 0}100%{background-position:200% 0}}
@keyframes fx-breathe{0%,100%{opacity:.35}50%{opacity:.85}}
.fx-anim-pop{animation:fx-pop .32s ${EASE} both}
.fx-scroll::-webkit-scrollbar{width:8px;height:8px}.fx-scroll::-webkit-scrollbar-thumb{background:rgba(255,255,255,.15);border-radius:8px}
`;

/* ────────────────────────────────────────────────────────────────────────── */
/* Wallpaper                                                                 */
/* ────────────────────────────────────────────────────────────────────────── */

function Wallpaper({ index }) {
  return (
    <div className="absolute inset-0 overflow-hidden">
      {WALLPAPERS.map((wp, i) => (
        <div key={wp.id} className="absolute inset-0 transition-opacity duration-[1200ms]" style={{ opacity: i === index ? 1 : 0, background: wp.base }}>
          {wp.blobs.map((c, j) => (
            <div key={j} className="absolute rounded-full"
              style={{
                background: c, width: '55vmax', height: '55vmax', filter: 'blur(90px)', opacity: 0.55,
                left: ['-10%', '45%', '10%', '60%'][j], top: ['-15%', '-20%', '45%', '50%'][j],
                animation: `fx-drift ${18 + j * 5}s ease-in-out ${j * -4}s infinite alternate`,
              }} />
          ))}
          {/* Bloom petals */}
          <div className="absolute left-1/2 top-1/2" style={{ transform: 'translate(-50%,-50%)' }}>
            {[0, 1, 2, 3, 4, 5].map((p) => (
              <div key={p} className="absolute"
                style={{
                  width: '62vmin', height: '24vmin', left: '-31vmin', top: '-12vmin', borderRadius: '50%',
                  background: `linear-gradient(90deg, transparent 5%, ${wp.petals[p % 3]}aa 55%, ${wp.petals[(p + 1) % 3]}ee)`,
                  transform: `rotate(${p * 30}deg) translateX(18vmin)`, mixBlendMode: 'screen', opacity: 0.38, filter: 'blur(1.5px)',
                }} />
            ))}
          </div>
          <div className="absolute inset-0" style={{ background: 'radial-gradient(ellipse at center, transparent 40%, rgba(0,0,0,.55))' }} />
        </div>
      ))}
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* File visuals                                                              */
/* ────────────────────────────────────────────────────────────────────────── */

const DOC_COLORS = { md: '#4f9dff', txt: '#9aa4b8', pdf: '#ff5a5f', docx: '#3d6dff' };

function FileThumb({ file, size = 56 }) {
  const k = kindOf(file);
  const ext = extOf(file.name);
  if (k === 'image') {
    const h = file.hue ?? 210;
    const bg = file.cutout
      ? 'repeating-conic-gradient(rgba(255,255,255,.28) 0% 25%, rgba(255,255,255,.07) 0% 50%) 0 0 / 10px 10px'
      : `radial-gradient(circle at 28% 28%, hsl(${h + 40} 95% 80%) 0 9%, transparent 10%), linear-gradient(165deg, hsl(${h} 85% 64%), hsl(${h + 55} 70% 36%))`;
    const H = size * 0.78;
    return (
      <div className="relative rounded-lg overflow-hidden shadow-lg ring-1 ring-white/25" style={{ width: size, height: H, background: bg }}>
        {!file.cutout && (
          <div className="absolute inset-x-0 bottom-0" style={{
            height: H * 0.55,
            background: `linear-gradient(140deg, transparent 48%, hsl(${h + 70} 45% 22% / .95) 49%), linear-gradient(220deg, transparent 42%, hsl(${h + 25} 55% 30% / .9) 43%)`,
          }} />
        )}
        <div className="absolute left-1/2 -translate-x-1/2 rounded-t-full" style={{
          bottom: 0, width: size * 0.36, height: H * 0.42,
          background: `linear-gradient(hsl(${h + 180} 60% 70%), hsl(${h + 200} 55% 42%))`,
          boxShadow: file.cutout ? '0 0 0 1.5px rgba(255,255,255,.95), 0 0 12px rgba(255,255,255,.4)' : 'none',
        }} />
        <div className="absolute left-1/2 -translate-x-1/2 rounded-full" style={{
          bottom: H * 0.38, width: size * 0.21, height: size * 0.21, background: `hsl(${h + 190} 55% 74%)`,
          boxShadow: file.cutout ? '0 0 0 1.5px rgba(255,255,255,.95)' : 'none',
        }} />
        {file.upscaled && <span className="absolute top-0.5 right-0.5 text-[8px] font-bold px-1 rounded bg-black/55 text-white">4×</span>}
        {(ext === 'webp' || ext === 'jpg') && <span className="absolute bottom-0.5 left-0.5 text-[7px] font-bold px-1 rounded bg-black/55 text-white uppercase">{ext}</span>}
      </div>
    );
  }
  if (k === 'folder') {
    return (
      <div className="relative" style={{ width: size, height: size * 0.8 }}>
        <div className="absolute left-0 top-0 rounded-t-md" style={{ width: size * 0.45, height: size * 0.2, background: '#e0a526' }} />
        <div className="absolute inset-x-0 bottom-0 rounded-md" style={{ top: size * 0.1, background: 'linear-gradient(#f5c04a,#e0a526)' }} />
        <div className="absolute inset-x-0 bottom-0 rounded-md shadow-lg" style={{ top: size * 0.22, background: 'linear-gradient(#ffd769,#f2b632)', boxShadow: 'inset 0 1px 0 rgba(255,255,255,.6)' }} />
      </div>
    );
  }
  if (k === 'archive') {
    return (
      <div className="relative rounded-md shadow-lg" style={{ width: size * 0.74, height: size * 0.86, background: 'linear-gradient(160deg,#ffcf66,#e3962b)', boxShadow: 'inset 0 1px 0 rgba(255,255,255,.55), 0 6px 14px rgba(0,0,0,.35)' }}>
        <div className="absolute left-1/2 -translate-x-1/2 top-0" style={{ width: size * 0.12, height: size * 0.5, background: 'repeating-linear-gradient(180deg,#6b4310 0 3px,#f7d98c 3px 6px)' }} />
        <div className="absolute left-1/2 -translate-x-1/2 rounded-sm bg-[#6b4310]" style={{ top: size * 0.48, width: size * 0.2, height: size * 0.14 }} />
        <span className="absolute bottom-1 inset-x-0 text-center text-[8px] font-bold text-[#5a370c]">ZIP</span>
      </div>
    );
  }
  const c = DOC_COLORS[ext] || '#9aa4b8';
  return (
    <div className="relative rounded-md bg-white/95 shadow-lg overflow-hidden" style={{ width: size * 0.7, height: size * 0.88, clipPath: 'polygon(0 0, 72% 0, 100% 20%, 100% 100%, 0 100%)' }}>
      <div className="absolute right-0 top-0" style={{ width: '28%', height: '20%', background: 'linear-gradient(225deg, transparent 50%, #cfd6e4 50%)' }} />
      <div className="absolute left-[14%] right-[14%] top-[30%] space-y-[3px]">
        {[1, 0.8, 1, 0.65].map((w, i) => <div key={i} className="h-[2px] rounded bg-slate-300" style={{ width: `${w * 100}%` }} />)}
      </div>
      <div className="absolute bottom-0 inset-x-0 text-center text-[8px] font-bold text-white py-[2px] uppercase" style={{ background: c }}>{ext}</div>
      {file.summary && <Sparkles className="absolute top-1 left-1 text-violet-500" size={9} />}
    </div>
  );
}

function FileCard({ file, selected, renaming, onSelect, onCommitRename, onDragStart, onDragEnd, onOpen, isCut, compact, draggableId }) {
  const [val, setVal] = useState(file.name);
  const inputRef = useRef(null);
  useEffect(() => {
    if (renaming) {
      setVal(file.name);
      requestAnimationFrame(() => {
        const el = inputRef.current;
        if (!el) return;
        el.focus();
        const dot = file.name.lastIndexOf('.');
        el.setSelectionRange(0, dot > 0 && !file.isFolder ? dot : file.name.length);
      });
    }
  }, [renaming, file.name, file.isFolder]);

  const commit = (ok) => onCommitRename?.(file.id, ok ? val.trim() : null);

  if (compact) {
    return (
      <div data-file-id={file.id} draggable onDragStart={(e) => onDragStart(e, draggableId || file.id)} onDragEnd={onDragEnd}
        className="group flex items-center gap-2 px-2 py-1.5 rounded-lg hover:bg-white/10 cursor-grab active:cursor-grabbing fx-anim-pop">
        <div className="w-8 h-8 grid place-items-center shrink-0"><FileThumb file={file} size={30} /></div>
        <div className="min-w-0 flex-1">
          <div className="text-[12px] text-white truncate">{file.name}</div>
          <div className="text-[10px] text-white/50 truncate">{describe(file)}</div>
        </div>
      </div>
    );
  }

  return (
    <div
      data-file-id={file.id}
      draggable={!renaming}
      onDragStart={(e) => onDragStart(e, draggableId || file.id)}
      onDragEnd={onDragEnd}
      onMouseDown={(e) => { if (e.button === 0) onSelect?.(file.id); }}
      onDoubleClick={(e) => { e.stopPropagation(); onOpen?.(file); }}
      className={`relative w-[92px] flex flex-col items-center gap-1.5 px-1.5 pt-2 pb-1.5 rounded-xl cursor-default transition-all duration-300 fx-ease
        ${selected ? 'bg-white/[.16] ring-1 ring-white/35 shadow-[inset_0_1px_0_rgba(255,255,255,.25)]' : 'hover:bg-white/[.08]'}
        ${isCut ? 'opacity-40' : ''}`}
      style={file.isNew ? { animation: `fx-pop .45s ${EASE} both, fx-new 1.4s ease-out 2` } : undefined}
      title={describe(file)}
    >
      <div className="h-[52px] w-full grid place-items-center transition-transform duration-300 fx-ease hover:-translate-y-0.5">
        <FileThumb file={file} size={54} />
      </div>
      {renaming ? (
        <input
          ref={inputRef}
          value={val}
          onChange={(e) => setVal(e.target.value)}
          onKeyDown={(e) => { e.stopPropagation(); if (e.key === 'Enter') commit(true); if (e.key === 'Escape') commit(false); }}
          onBlur={() => commit(true)}
          onMouseDown={(e) => e.stopPropagation()}
          className="w-[88px] text-[11px] text-center rounded-md bg-black/50 text-white outline-none ring-1 px-1 py-0.5 select-text"
          style={{ '--tw-ring-color': 'var(--accent)' }}
        />
      ) : (
        <div className="text-[11px] leading-tight text-center text-white line-clamp-2 [overflow-wrap:anywhere] [text-shadow:0_1px_3px_rgba(0,0,0,.6)]">{file.name}</div>
      )}
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Desktop Shelves & Temporary Drop Shelf                                    */
/* ────────────────────────────────────────────────────────────────────────── */

function Shelf({ id, title, icon: Icon, subtitle, files, dragOver, setDragOver, onDrop, children, accentHint }) {
  return (
    <div
      data-shelf={id}
      onDragOver={(e) => { e.preventDefault(); e.dataTransfer.dropEffect = 'move'; if (dragOver !== id) setDragOver(id); }}
      onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget)) setDragOver(null); }}
      onDrop={(e) => { e.preventDefault(); onDrop(id); }}
      className="fx-glass rounded-2xl p-3 transition-all duration-500 fx-ease"
      style={dragOver === id ? { boxShadow: `inset 0 1px 0 rgba(255,255,255,.3), 0 0 0 2px var(--accent), 0 20px 60px -10px var(--accent)`, transform: 'scale(1.015)' } : undefined}
    >
      <div className="flex items-center gap-2 px-1 pb-2">
        <div className="w-7 h-7 rounded-lg grid place-items-center" style={{ background: 'color-mix(in srgb, var(--accent) 28%, transparent)' }}>
          <Icon size={15} className="text-white" />
        </div>
        <div className="flex-1 min-w-0">
          <div className="text-[13px] font-semibold text-white leading-tight">{title}</div>
          <div className="text-[10.5px] text-white/55 leading-tight">{subtitle}</div>
        </div>
        <span className="text-[10.5px] text-white/60 px-2 py-0.5 rounded-full bg-white/10">{files.length}</span>
      </div>
      <div className="flex flex-wrap gap-1 min-h-[96px] content-start">
        {children}
        {!files.length && (
          <div className="w-full h-[96px] grid place-items-center rounded-xl border border-dashed border-white/20 text-white/45 text-[12px]">
            {accentHint}
          </div>
        )}
      </div>
    </div>
  );
}

function TempShelf({ visible, collapsed, magnet, dragOver, setDragOver, onDrop, items, renderItem, onSendAll, onClear, onCollapse, dragging }) {
  const show = visible && !collapsed;
  return (
    <>
      <div
        data-ui
        data-shelf="temp"
        onDragOver={(e) => { e.preventDefault(); if (dragOver !== 'temp') setDragOver('temp'); }}
        onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget)) setDragOver(null); }}
        onDrop={(e) => { e.preventDefault(); onDrop('temp'); }}
        className="absolute left-3 top-1/2 z-40 w-[214px] fx-glass-strong rounded-2xl flex flex-col transition-all duration-500 fx-ease"
        style={{
          height: 'min(62vh, 520px)',
          transform: `translateY(-50%) translateX(${show ? (magnet ? 8 : 0) : -260}px) scale(${magnet || dragOver === 'temp' ? 1.03 : 1})`,
          opacity: show ? 1 : 0,
          boxShadow: magnet || dragOver === 'temp'
            ? 'inset 0 1px 0 rgba(255,255,255,.3), 0 0 0 2px var(--accent), 0 0 60px -6px var(--accent)'
            : undefined,
        }}
      >
        <div className="flex items-center gap-2 px-3 pt-3 pb-2">
          <div className="w-7 h-7 rounded-lg grid place-items-center" style={{ background: 'var(--accent)' }}>
            <Magnet size={15} className="text-black/80" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="text-[12.5px] font-semibold text-white leading-tight">Temporary Drop Shelf</div>
            <div className="text-[10px] text-white/50">{items.length} staged · cross-app</div>
          </div>
          {!dragging && (
            <button onClick={onCollapse} className="w-6 h-6 grid place-items-center rounded-md hover:bg-white/10 text-white/60"><ChevronRight size={14} className="rotate-180" /></button>
          )}
        </div>
        <div className="flex-1 overflow-y-auto fx-scroll px-1.5">
          {items.map(renderItem)}
          {(!items.length || dragging) && (
            <div className={`m-1.5 rounded-xl border-2 border-dashed grid place-items-center text-center px-3 transition-all duration-300 ${items.length ? 'h-16' : 'h-[calc(100%-12px)]'}`}
              style={{ borderColor: magnet || dragOver === 'temp' ? 'var(--accent)' : 'rgba(255,255,255,.2)' }}>
              <div className="text-white/60 text-[11px]">
                <Inbox size={18} className="mx-auto mb-1 opacity-70" />
                {magnet || dragOver === 'temp' ? 'Release to stage here' : 'Drop files here to collect them from anywhere'}
              </div>
            </div>
          )}
        </div>
        <div className="p-2 border-t border-white/10 grid grid-cols-2 gap-1.5">
          <button disabled={!items.length} onClick={() => onSendAll('projects')} className="text-[10.5px] text-white rounded-lg py-1.5 bg-white/10 hover:bg-white/20 disabled:opacity-40 flex items-center justify-center gap-1"><ArrowRight size={11} />Projects</button>
          <button disabled={!items.length} onClick={() => onSendAll('drop')} className="text-[10.5px] text-white rounded-lg py-1.5 bg-white/10 hover:bg-white/20 disabled:opacity-40 flex items-center justify-center gap-1"><ArrowRight size={11} />Quick Drop</button>
          <button disabled={!items.length} onClick={onClear} className="col-span-2 text-[10.5px] text-white/80 rounded-lg py-1.5 hover:bg-white/10 disabled:opacity-40 flex items-center justify-center gap-1"><Undo2 size={11} />Clear · return to origin</button>
        </div>
      </div>
      {/* Collapsed edge tab */}
      <button
        data-ui
        onClick={onCollapse}
        className="absolute left-0 top-1/2 z-40 fx-glass-strong rounded-r-xl py-3 pl-1 pr-1.5 flex flex-col items-center gap-1 text-white transition-all duration-500 fx-ease"
        style={{ transform: `translateY(-50%) translateX(${visible && collapsed && !dragging ? 0 : -60}px)` }}
      >
        <Magnet size={14} />
        <span className="text-[10px] font-semibold">{items.length}</span>
      </button>
    </>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Widgets                                                                   */
/* ────────────────────────────────────────────────────────────────────────── */

const EVENTS = [
  { t: 10 * 60, title: 'Shell stand-up', color: '#5ec2ff' },
  { t: 14 * 60 + 30, title: 'Design review · Shelves', color: '#c49bff' },
  { t: 17 * 60, title: 'Ship FluentOS build', color: '#4ee3a5' },
];

function ClockWidget({ now }) {
  const [open, setOpen] = useState(false);
  const mins = now.getHours() * 60 + now.getMinutes();
  const next = EVENTS.find((e) => e.t >= mins);
  const until = next ? next.t - mins : null;
  const fmtT = (t) => `${String(Math.floor(t / 60)).padStart(2, '0')}:${String(t % 60).padStart(2, '0')}`;
  return (
    <div data-widget onClick={() => setOpen((o) => !o)} className="fx-glass rounded-[28px] px-5 py-4 cursor-pointer transition-all duration-500 fx-ease hover:bg-white/5">
      <div className="flex items-end justify-between">
        <div className="text-white font-extralight tracking-tight text-[46px] leading-none tabular-nums">
          {now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })}
          <span className="text-[18px] text-white/50 ml-1">{String(now.getSeconds()).padStart(2, '0')}</span>
        </div>
        <CalendarDays size={18} className="text-white/60 mb-1" />
      </div>
      <div className="text-white/65 text-[12px] mt-1">{now.toLocaleDateString([], { weekday: 'long', month: 'long', day: 'numeric' })}</div>
      <div className="mt-3 flex items-center gap-2 rounded-full bg-white/10 px-3 py-1.5">
        <span className="w-1.5 h-1.5 rounded-full" style={{ background: next?.color || '#888' }} />
        <span className="text-[11.5px] text-white truncate flex-1">{next ? next.title : 'No more events today'}</span>
        {next && <span className="text-[10.5px] text-white/60">{until < 60 ? `in ${until}m` : `in ${Math.floor(until / 60)}h ${until % 60}m`}</span>}
      </div>
      <div className="grid transition-all duration-500 fx-ease" style={{ gridTemplateRows: open ? '1fr' : '0fr' }}>
        <div className="overflow-hidden">
          <div className="pt-3 space-y-1.5">
            {EVENTS.map((e) => (
              <div key={e.t} className={`flex items-center gap-2 text-[11.5px] ${e.t < mins ? 'text-white/35 line-through' : 'text-white/85'}`}>
                <span className="w-1 h-5 rounded-full" style={{ background: e.color }} />
                <span className="tabular-nums w-11 text-white/55">{fmtT(e.t)}</span>
                <span className="truncate">{e.title}</span>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

const NOTE_TINTS = ['255,214,102', '255,140,180', '120,220,170', '140,180,255'];

function StickyNoteWidget() {
  const [text, setText] = useState('☑ Try the radial menu\n☐ Drag files to the left edge\n☐ Maximize Explorer — watch the dock hide');
  const [tint, setTint] = useState(0);
  return (
    <div data-widget className="rounded-2xl p-3 transition-all duration-500 fx-ease rotate-[-1.2deg] hover:rotate-0"
      style={{
        background: `linear-gradient(160deg, rgba(${NOTE_TINTS[tint]},.42), rgba(${NOTE_TINTS[tint]},.18))`,
        backdropFilter: 'blur(24px) saturate(160%)', WebkitBackdropFilter: 'blur(24px) saturate(160%)',
        border: '1px solid rgba(255,255,255,.22)', boxShadow: 'inset 0 1px 0 rgba(255,255,255,.35), 0 18px 40px -16px rgba(0,0,0,.6)',
      }}>
      <div className="flex items-center gap-1.5 mb-1.5">
        <StickyNote size={13} className="text-white/85" />
        <span className="text-[11px] font-semibold text-white/90 flex-1">Sticky note</span>
        {NOTE_TINTS.map((c, i) => (
          <button key={c} onClick={() => setTint(i)} className="w-3 h-3 rounded-full ring-1 ring-white/50 transition-transform hover:scale-125"
            style={{ background: `rgb(${c})`, outline: i === tint ? '2px solid white' : 'none', outlineOffset: 1 }} />
        ))}
      </div>
      <textarea
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => e.stopPropagation()}
        spellCheck={false}
        className="w-full h-[92px] resize-none bg-transparent outline-none text-[12.5px] leading-relaxed text-white placeholder-white/50 select-text fx-scroll"
        placeholder="Write something…"
      />
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Smart Context Menu                                                        */
/* ────────────────────────────────────────────────────────────────────────── */

function SmartMenu({ menu, file, topActions, actions, onClose, onSwitchMode, menuRef }) {
  const [pos, setPos] = useState({ left: menu.x, top: menu.y, origin: 'top left' });
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const { width, height } = el.getBoundingClientRect();
    let left = menu.x, top = menu.y, ox = 'left', oy = 'top';
    if (left + width > window.innerWidth - 8) { left = Math.max(8, menu.x - width); ox = 'right'; }
    if (top + height > window.innerHeight - 8) { top = Math.max(8, menu.y - height); oy = 'bottom'; }
    setPos({ left, top, origin: `${oy} ${ox}` });
  }, [menu.x, menu.y, menuRef]);

  return (
    <div ref={menuRef} data-ui onContextMenu={(e) => e.preventDefault()}
      className="fixed z-[90] w-[304px] fx-glass-strong rounded-2xl p-1.5 text-white"
      style={{ left: pos.left, top: pos.top, transformOrigin: pos.origin, animation: `fx-pop .22s ${EASE} both` }}>
      {/* Header */}
      <div className="flex items-center gap-2.5 px-2 pt-1.5 pb-2">
        {file ? (
          <div className="w-9 h-9 grid place-items-center"><FileThumb file={file} size={34} /></div>
        ) : (
          <div className="w-9 h-9 rounded-xl grid place-items-center bg-white/10"><Monitor size={17} /></div>
        )}
        <div className="min-w-0 flex-1">
          <div className="text-[12.5px] font-semibold truncate">{file ? file.name : 'Desktop'}</div>
          <div className="text-[10.5px] text-white/50 truncate">{file ? describe(file) : 'Context-aware actions for empty space'}</div>
        </div>
      </div>
      {/* Top icon action bar */}
      <div className="grid gap-1 px-0.5" style={{ gridTemplateColumns: `repeat(${topActions.length}, minmax(0,1fr))` }}>
        {topActions.map((a) => (
          <button key={a.id} disabled={a.disabled} onClick={() => { a.run(); onClose(); }}
            className={`group flex flex-col items-center gap-1 py-2 rounded-xl transition-all duration-200 fx-ease disabled:opacity-30 disabled:pointer-events-none
              ${a.danger ? 'hover:bg-red-500/25' : 'hover:bg-white/12 hover:bg-white/10'}`}>
            <a.icon size={18} className={`transition-transform duration-200 fx-ease group-hover:scale-110 ${a.danger ? 'text-red-300' : ''}`} />
            <span className="text-[10px] text-white/70">{a.label}</span>
          </button>
        ))}
      </div>
      <div className="h-px bg-white/10 my-1.5 mx-1" />
      <div className="flex items-center gap-1.5 px-2.5 py-1 text-[10px] uppercase tracking-wider text-white/45">
        <Sparkles size={11} style={{ color: 'var(--accent)' }} />
        {file ? `Smart actions · ${KIND_LABEL[kindOf(file)]}` : 'Desktop actions'}
      </div>
      {actions.slice(0, 5).map((a) => (
        <div key={a.id}
          onClick={() => { if (!a.pills) { a.run(); onClose(); } }}
          className={`group flex items-center gap-2.5 px-2 py-1.5 rounded-xl transition-colors duration-150 ${a.pills ? '' : 'cursor-pointer hover:bg-white/10'}`}>
          <div className="w-8 h-8 shrink-0 rounded-lg grid place-items-center transition-transform duration-200 fx-ease group-hover:scale-105"
            style={{ background: a.ai ? 'linear-gradient(135deg, color-mix(in srgb, var(--accent) 70%, #a855f7), #7c3aed)' : 'rgba(255,255,255,.08)' }}>
            <a.icon size={15} />
          </div>
          <div className="min-w-0 flex-1">
            <div className="text-[12.5px] flex items-center gap-1.5">
              {a.label}
              {a.ai && <span className="text-[8.5px] font-bold px-1 py-px rounded bg-violet-500/40 text-violet-100">AI</span>}
            </div>
            {a.sub && <div className="text-[10.5px] text-white/50 leading-snug">{a.sub}</div>}
          </div>
          {a.pills && (
            <div className="flex gap-1">
              {a.pills.map((p) => (
                <button key={p.label} onClick={(e) => { e.stopPropagation(); p.run(); onClose(); }}
                  className="text-[10.5px] px-2 py-1 rounded-lg bg-white/10 hover:bg-white/25 transition-colors">{p.label}</button>
              ))}
            </div>
          )}
          {a.kbd && <span className="text-[10px] text-white/35">{a.kbd}</span>}
        </div>
      ))}
      <div className="h-px bg-white/10 my-1.5 mx-1" />
      <button onClick={() => { onSwitchMode(); onClose(); }} className="w-full flex items-center gap-2 px-2.5 py-1.5 rounded-xl text-[11px] text-white/60 hover:bg-white/10 hover:text-white">
        <CircleDot size={13} /> Switch to Geek Radial Menu
      </button>
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Radial Pie Menu                                                           */
/* ────────────────────────────────────────────────────────────────────────── */

const R_OUT = 112, R_IN = 40, SECTORS = 6;
const polar = (r, deg) => [r * Math.cos((deg * Math.PI) / 180), r * Math.sin((deg * Math.PI) / 180)];
const sectorPath = (i) => {
  const a0 = -90 - 30 + i * 60 + 1.2, a1 = -90 + 30 + i * 60 - 1.2;
  const [x0, y0] = polar(R_OUT, a0), [x1, y1] = polar(R_OUT, a1);
  const [x2, y2] = polar(R_IN, a1), [x3, y3] = polar(R_IN, a0);
  return `M${x0},${y0} A${R_OUT},${R_OUT} 0 0 1 ${x1},${y1} L${x2},${y2} A${R_IN},${R_IN} 0 0 0 ${x3},${y3} Z`;
};

function RadialMenu({ menu, file, sectors, onClose }) {
  const [hover, setHover] = useState(null);
  const cx = Math.min(Math.max(menu.x, R_OUT + 14), window.innerWidth - R_OUT - 14);
  const cy = Math.min(Math.max(menu.y, R_OUT + 14), window.innerHeight - R_OUT - 14);
  const hoverRef = useRef(null);
  hoverRef.current = hover;

  useEffect(() => {
    const opened = Date.now();
    const pick = (e) => {
      const dx = e.clientX - cx, dy = e.clientY - cy;
      const dist = Math.hypot(dx, dy);
      if (dist < R_IN) return null;
      if (dist > R_OUT + 90) return -1;
      const ang = (Math.atan2(dy, dx) * 180) / Math.PI;
      return Math.floor((((ang + 90 + 30) % 360) + 360) % 360 / 60);
    };
    const move = (e) => { const p = pick(e); setHover(p === -1 ? null : p); };
    const up = (e) => {
      if (Date.now() - opened < 180) return;
      const p = pick(e);
      if (p === null || p === -1) { onClose(); return; }
      const s = sectors[p];
      if (!s.disabled) { s.run(); onClose(); }
    };
    const ctx = (e) => { if (Date.now() - opened > 50) { e.preventDefault(); onClose(); } };
    window.addEventListener('mousemove', move);
    window.addEventListener('mouseup', up);
    window.addEventListener('contextmenu', ctx, true);
    return () => { window.removeEventListener('mousemove', move); window.removeEventListener('mouseup', up); window.removeEventListener('contextmenu', ctx, true); };
  }, [cx, cy, sectors, onClose]);

  const active = hover != null ? sectors[hover] : null;
  return (
    <div data-ui className="fixed z-[90] pointer-events-none" style={{ left: cx - R_OUT - 8, top: cy - R_OUT - 8, width: (R_OUT + 8) * 2, height: (R_OUT + 8) * 2 }}>
      <div className="absolute inset-0" style={{ animation: `fx-radial .32s ${EASE} both` }}>
        <div className="absolute rounded-full fx-glass-strong" style={{ inset: 8 }} />
        <svg className="absolute inset-0" viewBox={`${-R_OUT - 8} ${-R_OUT - 8} ${(R_OUT + 8) * 2} ${(R_OUT + 8) * 2}`}>
          {sectors.map((s, i) => (
            <path key={i} d={sectorPath(i)}
              style={{ transition: `fill .18s ${EASE}, transform .25s ${EASE}`, transform: hover === i && !s.disabled ? `translate(${polar(5, -90 + i * 60)[0]}px, ${polar(5, -90 + i * 60)[1]}px)` : 'none' }}
              fill={hover === i && !s.disabled ? (s.danger ? 'rgba(239,68,68,.55)' : 'color-mix(in srgb, var(--accent) 60%, transparent)') : 'rgba(255,255,255,.05)'}
              stroke="rgba(255,255,255,.13)" strokeWidth="1" />
          ))}
          <circle r={R_IN - 6} fill="rgba(10,12,20,.55)" stroke="rgba(255,255,255,.15)" />
        </svg>
        {sectors.map((s, i) => {
          const [x, y] = polar((R_OUT + R_IN) / 2, -90 + i * 60);
          const lift = hover === i && !s.disabled ? polar(5, -90 + i * 60) : [0, 0];
          return (
            <div key={i} className={`absolute flex flex-col items-center gap-0.5 text-white transition-all duration-200 fx-ease ${s.disabled ? 'opacity-25' : ''}`}
              style={{ left: R_OUT + 8 + x + lift[0], top: R_OUT + 8 + y + lift[1], transform: `translate(-50%,-50%) scale(${hover === i && !s.disabled ? 1.15 : 1})` }}>
              <s.icon size={18} />
              <span className="text-[9.5px] text-white/80 whitespace-nowrap">{s.short}</span>
            </div>
          );
        })}
        <div className="absolute grid place-items-center text-center" style={{ left: R_OUT + 8 - (R_IN - 6), top: R_OUT + 8 - (R_IN - 6), width: (R_IN - 6) * 2, height: (R_IN - 6) * 2 }}>
          <div className="text-[9px] leading-tight text-white/85 px-1">
            {active ? active.label : file ? <FileThumb file={file} size={26} /> : <Monitor size={16} className="mx-auto opacity-70" />}
          </div>
        </div>
      </div>
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Dock, Stacks & Dynamic Capsule                                            */
/* ────────────────────────────────────────────────────────────────────────── */

const BASE = 46;
const magnify = (d) => 1 + 0.45 * Math.max(0, 1 - (d / 140) ** 2);

function DockIcon({ item, scale, running, active, bouncing, onClick, iconRef, hovered, onHover }) {
  const size = BASE * scale;
  return (
    <div className="relative flex flex-col items-center justify-end" style={{ width: size, height: BASE, transition: `width .22s ${EASE}` }}
      onMouseEnter={() => onHover(item.id)} onMouseLeave={() => onHover(null)}>
      <div className={`absolute -top-10 left-1/2 px-2.5 py-1 rounded-lg fx-glass-strong text-[11px] text-white whitespace-nowrap pointer-events-none transition-all duration-200 fx-ease ${hovered ? 'opacity-100' : 'opacity-0'}`}
        style={{ transform: `translate(-50%, ${hovered ? -(scale - 1) * 46 : 4}px)` }}>
        {item.label}
      </div>
      <button ref={iconRef} {...(item.stack ? { 'data-stack-btn': item.id } : {})} onClick={onClick}
        className="relative rounded-[13px] grid place-items-center text-white shrink-0"
        style={{
          width: size, height: size, background: item.bg,
          boxShadow: 'inset 0 1px 0 rgba(255,255,255,.4), inset 0 -2px 6px rgba(0,0,0,.2), 0 8px 18px -6px rgba(0,0,0,.6)',
          transition: `width .22s ${EASE}, height .22s ${EASE}`,
          animation: bouncing ? 'fx-bounce .7s ease-out' : undefined,
          transformOrigin: 'bottom center',
        }}>
        <item.icon size={size * 0.48} strokeWidth={1.8} />
        {item.badge ? <span className="absolute -top-1 -right-1 min-w-[16px] h-4 px-1 rounded-full bg-red-500 text-[9.5px] font-bold grid place-items-center">{item.badge}</span> : null}
      </button>
      <span className="absolute -bottom-[7px] h-[3px] rounded-full transition-all duration-300 fx-ease"
        style={{ width: running ? (active ? 14 : 5) : 0, opacity: running ? 1 : 0, background: active ? 'var(--accent)' : 'rgba(255,255,255,.7)' }} />
    </div>
  );
}

function Capsule({ music, onToggle, onNext, onPrev, onClose }) {
  const t = TRACKS[music.track];
  const on = music.active;
  const pct = (music.elapsed / t.len) * 100;
  const mmss = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  return (
    <div className="relative h-[46px] rounded-[14px] overflow-hidden transition-all duration-[650ms] fx-ease flex items-center"
      style={{ width: on ? 268 : 46, background: on ? 'rgba(0,0,0,.42)' : 'rgba(255,255,255,.08)', boxShadow: 'inset 0 1px 0 rgba(255,255,255,.15)' }}>
      {!on ? (
        <button onClick={onToggle} className="w-[46px] h-[46px] grid place-items-center text-white/80 hover:text-white" title="Play music">
          <Music2 size={19} />
        </button>
      ) : (
        <div className="flex items-center gap-2.5 pl-1.5 pr-2 w-[268px] fx-anim-pop">
          <div className="relative w-[34px] h-[34px] rounded-full shrink-0 shadow-lg"
            style={{ background: `conic-gradient(from 0deg, ${t.colors.join(',')}, ${t.colors[0]})`, animation: 'fx-spin 6s linear infinite', animationPlayState: music.playing ? 'running' : 'paused' }}>
            <div className="absolute inset-[13px] rounded-full bg-black/80 ring-1 ring-white/30" />
            <div className="absolute inset-0 rounded-full" style={{ background: 'repeating-radial-gradient(circle, transparent 0 2px, rgba(0,0,0,.12) 2px 3px)' }} />
          </div>
          <div className="min-w-0 flex-1">
            <div className="text-[11.5px] text-white font-medium truncate leading-tight">{t.title}</div>
            <div className="text-[10px] text-white/55 truncate leading-tight">{t.artist} · {mmss(music.elapsed)}</div>
          </div>
          <div className="flex items-end gap-[2px] h-4 w-[22px]">
            {[0, 1, 2, 3, 4].map((b) => (
              <span key={b} className="w-[3px] h-full rounded-full origin-bottom"
                style={{ background: t.colors[b % 3], animation: `fx-bar ${0.55 + b * 0.13}s ease-in-out ${b * -0.2}s infinite`, animationPlayState: music.playing ? 'running' : 'paused', transform: music.playing ? undefined : 'scaleY(.25)' }} />
            ))}
          </div>
          <div className="flex items-center text-white">
            <button onClick={onPrev} className="w-6 h-6 grid place-items-center rounded-full hover:bg-white/15"><SkipBack size={12} fill="currentColor" /></button>
            <button onClick={onToggle} className="w-7 h-7 grid place-items-center rounded-full bg-white text-black hover:scale-105 transition-transform">
              {music.playing ? <Pause size={13} fill="currentColor" /> : <Play size={13} fill="currentColor" className="ml-px" />}
            </button>
            <button onClick={onNext} className="w-6 h-6 grid place-items-center rounded-full hover:bg-white/15"><SkipForward size={12} fill="currentColor" /></button>
          </div>
          <button onClick={onClose} className="absolute top-0.5 right-0.5 w-3.5 h-3.5 grid place-items-center rounded-full text-white/40 hover:text-white"><X size={9} /></button>
          <div className="absolute bottom-0 left-0 h-[2px] transition-all duration-1000 ease-linear" style={{ width: `${pct}%`, background: `linear-gradient(90deg, ${t.colors.join(',')})` }} />
        </div>
      )}
    </div>
  );
}

function StackPopover({ stack, items, view, setView, onOpenItem, onDragStart, onDragEnd, onOpenExplorer }) {
  if (!stack) return null;
  const list = items.slice(0, 6);
  return (
    <div data-ui data-stack-popover className="fixed z-[70]" style={{ left: stack.x, bottom: 96 }}>
      {view === 'fan' ? (
        <div className="relative" style={{ width: 0, height: list.length * 62 + 40 }}>
          {list.map((f, i) => {
            const k = i; // 0 = closest to dock
            return (
              <div key={f.id} data-dl-id={f.id} draggable onDragStart={(e) => onDragStart(e, stack.id === 'downloads' ? `dl:${f.id}` : f.id)} onDragEnd={onDragEnd}
                onClick={() => onOpenItem(f)}
                className="absolute flex items-center gap-3 cursor-pointer group"
                style={{
                  bottom: k * 62, left: -27,
                  transform: `translateX(${k * k * 2.4}px) rotate(${-k * 2.2}deg)`, transformOrigin: 'left bottom',
                  animation: `fx-pop .4s ${EASE} ${k * 0.04}s both`, flexDirection: 'row-reverse',
                }}>
                <div className="w-[54px] h-[54px] grid place-items-center transition-transform duration-200 fx-ease group-hover:scale-110"><FileThumb file={f} size={50} /></div>
                <span className="text-[11.5px] text-white px-2.5 py-1 rounded-full fx-glass-strong whitespace-nowrap group-hover:bg-white/20">{f.name}</span>
              </div>
            );
          })}
          <div className="absolute flex gap-1" style={{ bottom: list.length * 62, left: -27 }}>
            <button onClick={() => setView('grid')} className="text-[10.5px] text-white px-2.5 py-1 rounded-full fx-glass-strong hover:bg-white/20 flex items-center gap-1"><LayoutGrid size={11} />Grid</button>
            <button onClick={onOpenExplorer} className="text-[10.5px] text-white px-2.5 py-1 rounded-full fx-glass-strong hover:bg-white/20 flex items-center gap-1"><FolderOpen size={11} />Open</button>
          </div>
        </div>
      ) : (
        <div className="fx-glass-strong rounded-2xl p-3 w-[300px] -translate-x-1/2" style={{ animation: `fx-pop .3s ${EASE} both`, transformOrigin: 'bottom center' }}>
          <div className="flex items-center justify-between px-1 pb-2">
            <span className="text-[12.5px] font-semibold text-white">{stack.id === 'downloads' ? 'Downloads' : 'Desktop'}</span>
            <div className="flex gap-1">
              <button onClick={() => setView('fan')} className="text-[10.5px] text-white/80 px-2 py-0.5 rounded-full bg-white/10 hover:bg-white/20 flex items-center gap-1"><Rows3 size={11} />Fan</button>
              <button onClick={onOpenExplorer} className="text-[10.5px] text-white/80 px-2 py-0.5 rounded-full bg-white/10 hover:bg-white/20 flex items-center gap-1"><FolderOpen size={11} />Open</button>
            </div>
          </div>
          <div className="grid grid-cols-3 gap-1">
            {items.slice(0, 9).map((f, i) => (
              <div key={f.id} draggable onDragStart={(e) => onDragStart(e, stack.id === 'downloads' ? `dl:${f.id}` : f.id)} onDragEnd={onDragEnd}
                onClick={() => onOpenItem(f)}
                className="flex flex-col items-center gap-1 p-1.5 rounded-xl hover:bg-white/10 cursor-pointer" style={{ animation: `fx-pop .35s ${EASE} ${i * 0.03}s both` }}>
                <div className="h-11 grid place-items-center"><FileThumb file={f} size={42} /></div>
                <span className="text-[10px] text-white/85 text-center line-clamp-2 break-all leading-tight">{f.name}</span>
              </div>
            ))}
          </div>
          <div className="absolute left-1/2 -bottom-1.5 w-3 h-3 rotate-45 -translate-x-1/2 bg-[rgba(30,32,44,.9)] border-r border-b border-white/10" />
        </div>
      )}
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Spatial File Explorer window                                              */
/* ────────────────────────────────────────────────────────────────────────── */

const LOCATIONS = [
  { id: 'Home', icon: Home }, { id: 'Desktop', icon: Monitor }, { id: 'Downloads', icon: Download },
  { id: 'Documents', icon: FileText }, { id: 'Pictures', icon: ImageIcon },
];
const CLUSTERS = [
  { kind: 'folder', label: 'Folders', color: '#ffc83d' }, { kind: 'image', label: 'Images', color: '#ff7ab6' },
  { kind: 'doc', label: 'Documents', color: '#5ea8ff' }, { kind: 'archive', label: 'Archives', color: '#ffad42' },
];

function Explorer({ win, setWin, files, downloads, renderCard, dockHidden, onMaximize }) {
  const dragRef = useRef(null);
  const onPointerDown = (e) => {
    if (win.max || e.target.closest('button,input')) return;
    dragRef.current = { sx: e.clientX, sy: e.clientY, x: win.x, y: win.y };
    const move = (ev) => {
      const d = dragRef.current;
      if (!d) return;
      setWin((w) => ({ ...w, x: d.x + ev.clientX - d.sx, y: Math.max(56, d.y + ev.clientY - d.sy) }));
    };
    const up = () => { dragRef.current = null; window.removeEventListener('pointermove', move); window.removeEventListener('pointerup', up); };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  const q = win.q.toLowerCase();
  let pool;
  if (win.loc === 'Downloads') pool = downloads;
  else if (win.loc === 'Documents') pool = files.filter((f) => kindOf(f) === 'doc');
  else if (win.loc === 'Pictures') pool = files.filter((f) => kindOf(f) === 'image');
  else pool = files;
  pool = pool.filter((f) => f.name.toLowerCase().includes(q));
  const isDl = win.loc === 'Downloads';

  const style = win.max
    ? { left: 0, top: 54, width: '100%', height: 'calc(100% - 54px)', borderRadius: '14px 14px 0 0' }
    : { left: win.x, top: win.y, width: win.w, height: win.h, borderRadius: 14 };

  return (
    <div data-ui
      className="absolute z-30 fx-mica overflow-hidden flex flex-col text-white border border-white/12"
      style={{
        ...style,
        boxShadow: 'inset 0 1px 0 rgba(255,255,255,.18), 0 40px 90px -20px rgba(0,0,0,.75)',
        transition: dragRef.current ? 'none' : `left .5s ${EASE}, top .5s ${EASE}, width .5s ${EASE}, height .5s ${EASE}, border-radius .5s ${EASE}, transform .5s ${EASE}, opacity .4s ${EASE}`,
        transform: win.min ? 'translateY(70vh) scale(.12)' : 'none',
        transformOrigin: 'bottom center',
        opacity: win.min ? 0 : 1,
        pointerEvents: win.min ? 'none' : 'auto',
        animation: `fx-pop .4s ${EASE} both`,
      }}>
      {/* Title bar */}
      <div onPointerDown={onPointerDown} onDoubleClick={onMaximize} className="h-11 shrink-0 flex items-center gap-3 pl-3.5 pr-1 cursor-default">
        <div className="w-6 h-6 rounded-md grid place-items-center" style={{ background: 'linear-gradient(#ffd769,#e0a526)' }}><Folder size={13} className="text-[#6b4310]" fill="#6b4310" /></div>
        <span className="text-[12.5px] font-medium">Spatial File Explorer</span>
        <div className="flex items-center gap-1 text-[11.5px] text-white/50">
          <ChevronRight size={12} /> This PC <ChevronRight size={12} /> <span className="text-white/85">{win.loc}</span>
        </div>
        <div className="flex-1" />
        <div className="flex items-center gap-2 rounded-lg bg-white/[.07] border border-white/10 px-2.5 h-7 w-[220px]">
          <Search size={13} className="text-white/50" />
          <input value={win.q} onChange={(e) => setWin((w) => ({ ...w, q: e.target.value }))} onKeyDown={(e) => e.stopPropagation()}
            placeholder={`Search ${win.loc}`} className="bg-transparent outline-none text-[12px] flex-1 placeholder-white/40 select-text" />
        </div>
        <div className="flex">
          <button onClick={() => setWin((w) => ({ ...w, min: true }))} className="w-11 h-9 grid place-items-center rounded-md hover:bg-white/10"><Minus size={15} /></button>
          <button onClick={onMaximize} className="w-11 h-9 grid place-items-center rounded-md hover:bg-white/10">{win.max ? <Minimize2 size={13} /> : <Square size={12} />}</button>
          <button onClick={() => setWin((w) => ({ ...w, open: false, max: false, min: false }))} className="w-11 h-9 grid place-items-center rounded-md hover:bg-red-500/80"><X size={15} /></button>
        </div>
      </div>
      <div className="flex-1 flex min-h-0">
        {/* Sidebar */}
        <div className="w-[176px] shrink-0 p-2 space-y-0.5 border-r border-white/[.06]">
          {LOCATIONS.map((l) => (
            <button key={l.id} onClick={() => setWin((w) => ({ ...w, loc: l.id }))}
              className={`relative w-full flex items-center gap-2.5 px-3 py-1.5 rounded-lg text-[12.5px] transition-colors ${win.loc === l.id ? 'bg-white/10 text-white' : 'text-white/70 hover:bg-white/5'}`}>
              {win.loc === l.id && <span className="absolute left-0 top-1/2 -translate-y-1/2 w-[3px] h-4 rounded-full" style={{ background: 'var(--accent)' }} />}
              <l.icon size={15} /> {l.id}
            </button>
          ))}
          <div className="pt-4 px-3 text-[10px] uppercase tracking-wider text-white/35">Storage</div>
          <div className="px-3 pt-1">
            <div className="text-[11px] text-white/65 mb-1">Local Disk (C:) · 312 GB free</div>
            <div className="h-1.5 rounded-full bg-white/10 overflow-hidden"><div className="h-full w-[62%] rounded-full" style={{ background: 'var(--accent)' }} /></div>
          </div>
        </div>
        {/* Spatial content */}
        <div className="flex-1 overflow-y-auto fx-scroll p-4">
          <div className="flex items-center gap-2 mb-3">
            <PanelsTopLeft size={14} style={{ color: 'var(--accent)' }} />
            <span className="text-[13px] font-semibold">Spatial view</span>
            <span className="text-[11px] text-white/45">Files are clustered by type · drag any card onto the desktop shelves</span>
          </div>
          <div className="grid gap-3" style={{ gridTemplateColumns: 'repeat(auto-fill, minmax(300px, 1fr))' }}>
            {CLUSTERS.map((c) => {
              const items = pool.filter((f) => kindOf(f) === c.kind);
              if (!items.length) return null;
              return (
                <div key={c.kind} className="rounded-xl bg-white/[.045] border border-white/[.07] p-2.5">
                  <div className="flex items-center gap-2 px-1 pb-1.5">
                    <span className="w-2 h-2 rounded-full" style={{ background: c.color }} />
                    <span className="text-[12px] font-medium">{c.label}</span>
                    <span className="text-[10.5px] text-white/40">{items.length}</span>
                  </div>
                  <div className="flex flex-wrap gap-1">{items.map((f) => renderCard(f, isDl ? `dl:${f.id}` : undefined))}</div>
                </div>
              );
            })}
            {!pool.length && <div className="text-white/45 text-[12px] p-6">No items match “{win.q}”.</div>}
          </div>
        </div>
      </div>
      {/* Status bar at the very bottom: this is what the auto-hiding dock protects */}
      <div className="h-8 shrink-0 flex items-center gap-4 px-4 text-[11px] text-white/55 border-t border-white/[.06] bg-black/20">
        <span>{pool.length} items</span>
        <span className="flex items-center gap-1.5">
          <span className="w-1.5 h-1.5 rounded-full" style={{ background: dockHidden ? '#4ee3a5' : 'rgba(255,255,255,.35)' }} />
          {win.max ? (dockHidden ? 'Dock auto-hidden · hover the bottom edge to reveal' : 'Dock revealed') : 'Maximize to see smart dock avoidance'}
        </span>
        <div className="flex-1" />
        <LayoutGrid size={13} /> <Rows3 size={13} className="opacity-50" />
      </div>
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Toasts & Preview modal                                                    */
/* ────────────────────────────────────────────────────────────────────────── */

function Toasts({ toasts, onDismiss }) {
  return (
    <div data-ui className="fixed right-4 bottom-[92px] z-[95] flex flex-col gap-2 items-end pointer-events-none">
      {toasts.map((t) => (
        <div key={t.id} className="pointer-events-auto w-[340px] fx-glass-strong rounded-2xl p-3 text-white transition-all duration-300 fx-ease"
          style={{ animation: `fx-toast .45s ${EASE} both`, opacity: t.leaving ? 0 : 1, transform: t.leaving ? 'translateX(30px) scale(.96)' : undefined }}>
          <div className="flex gap-3">
            <div className="w-9 h-9 shrink-0 rounded-xl grid place-items-center"
              style={{ background: t.progress ? 'rgba(255,255,255,.08)' : t.danger ? 'rgba(239,68,68,.3)' : 'color-mix(in srgb, var(--accent) 35%, transparent)' }}>
              {t.progress ? <Loader2 size={17} className="animate-spin" style={{ color: 'var(--accent)' }} /> : t.success ? <Check size={17} /> : t.icon ? <t.icon size={17} /> : <Bell size={17} />}
            </div>
            <div className="min-w-0 flex-1">
              <div className="text-[12.5px] font-semibold leading-snug">{t.title}</div>
              {(t.progress && t.steps) ? (
                <div className="text-[11px] text-white/60 mt-0.5">{t.steps[t.step || 0]}…</div>
              ) : t.desc ? (
                <div className="text-[11px] text-white/65 mt-0.5 leading-snug">{t.desc}</div>
              ) : null}
              {t.progress && (
                <div className="mt-2 h-1 rounded-full bg-white/10 overflow-hidden">
                  <div className="h-full rounded-full" style={{ background: 'linear-gradient(90deg, var(--accent), #c084fc)', animation: `fx-progress ${t.duration}ms ${EASE} both` }} />
                </div>
              )}
              {t.action && !t.progress && (
                <button onClick={() => { t.action.fn(); onDismiss(t.id); }} className="mt-2 text-[11px] px-2.5 py-1 rounded-lg bg-white/12 bg-white/10 hover:bg-white/20 flex items-center gap-1">
                  {t.action.icon && <t.action.icon size={11} />}{t.action.label}
                </button>
              )}
            </div>
            {!t.progress && <button onClick={() => onDismiss(t.id)} className="self-start text-white/40 hover:text-white"><X size={14} /></button>}
          </div>
        </div>
      ))}
    </div>
  );
}

function PreviewModal({ file, onClose, onExtract }) {
  if (!file) return null;
  const k = kindOf(file);
  return (
    <div data-ui className="fixed inset-0 z-[85] grid place-items-center bg-black/35" onMouseDown={onClose} style={{ animation: `fx-pop .25s ${EASE} both` }}>
      <div onMouseDown={(e) => e.stopPropagation()} className="w-[560px] max-h-[76vh] fx-glass-strong rounded-2xl text-white overflow-hidden flex flex-col" style={{ animation: `fx-pop .38s ${EASE} both` }}>
        <div className="flex items-center gap-3 px-4 py-3 border-b border-white/10">
          <div className="w-8 h-8 grid place-items-center"><FileThumb file={file} size={30} /></div>
          <div className="min-w-0 flex-1">
            <div className="text-[13px] font-semibold truncate">{file.name}</div>
            <div className="text-[10.5px] text-white/50">{describe(file)} · Quick Preview</div>
          </div>
          <span className="text-[10px] text-white/40 px-1.5 py-0.5 rounded border border-white/15">Esc</span>
          <button onClick={onClose} className="w-7 h-7 grid place-items-center rounded-lg hover:bg-white/10"><X size={15} /></button>
        </div>
        <div className="p-4 overflow-y-auto fx-scroll">
          {k === 'image' && (
            <div className="grid place-items-center py-2">
              <FileThumb file={file} size={420} />
              <div className="text-[11px] text-white/55 mt-3">{file.w}×{file.h}{file.cutout ? ' · transparent background' : ''}{file.upscaled ? ' · AI upscaled 4×' : ''}</div>
            </div>
          )}
          {k === 'doc' && (
            <>
              {file.summary && (
                <div className="mb-3 rounded-xl p-3 border border-violet-400/30" style={{ background: 'linear-gradient(135deg, rgba(139,92,246,.22), rgba(59,130,246,.12))' }}>
                  <div className="flex items-center gap-1.5 text-[11px] font-semibold text-violet-200 mb-1.5"><Sparkles size={12} />AI Summary</div>
                  <ul className="space-y-1 text-[12px] text-white/90">{file.summary.map((s, i) => <li key={i} className="flex gap-2"><span className="text-violet-300">•</span>{s}</li>)}</ul>
                </div>
              )}
              <pre className="whitespace-pre-wrap text-[12.5px] leading-relaxed text-white/85 font-[inherit] select-text">{file.content || '(empty)'}</pre>
            </>
          )}
          {k === 'archive' && (
            <>
              <div className="text-[11px] text-white/55 mb-2 flex items-center gap-1.5">
                <Lightbulb size={12} className="text-amber-300" />
                {file.archive.single ? 'Single top-level folder — Smart Extract will unpack it directly (no double nesting).' : `${file.archive.items.length} loose items — Smart Extract will create a “${baseOf(file.name)}/” wrapper folder.`}
              </div>
              <div className="rounded-xl bg-black/25 p-2 space-y-0.5">
                {file.archive.items.map((it) => (
                  <div key={it.name}>
                    <div className="flex items-center gap-2 px-2 py-1 text-[12px]">{it.isFolder ? <Folder size={13} className="text-amber-300" /> : <FileText size={13} className="text-white/60" />}{it.name}{it.isFolder ? '/' : ''}</div>
                    {it.children?.map((c) => <div key={c} className="flex items-center gap-2 pl-8 py-0.5 text-[11.5px] text-white/65"><ChevronRight size={11} />{c}</div>)}
                  </div>
                ))}
              </div>
              <button onClick={() => { onExtract(file); onClose(); }} className="mt-3 text-[12px] px-3 py-1.5 rounded-lg flex items-center gap-1.5 text-black font-medium" style={{ background: 'var(--accent)' }}>
                <Package size={13} /> Smart Extract
              </button>
            </>
          )}
          {k === 'folder' && (
            <div className="grid grid-cols-4 gap-2">
              {(file.children || []).map((c) => (
                <div key={c} className="flex flex-col items-center gap-1 p-2 rounded-xl bg-white/5">
                  {c.endsWith('/') || !c.includes('.') ? <Folder size={26} className="text-amber-300" fill="currentColor" /> : <FileText size={24} className="text-white/70" />}
                  <span className="text-[10.5px] text-white/80 text-center break-all">{c}</span>
                </div>
              ))}
              {!file.children?.length && <div className="text-white/50 text-[12px]">This folder is empty.</div>}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

/* ────────────────────────────────────────────────────────────────────────── */
/* Main                                                                      */
/* ────────────────────────────────────────────────────────────────────────── */

export default function FluentOS() {
  const [wpIndex, setWpIndex] = useState(0);
  const wp = WALLPAPERS[wpIndex];
  const [now, setNow] = useState(new Date());
  const [files, setFiles] = useState(INITIAL_FILES);
  const [downloads] = useState(INITIAL_DOWNLOADS);
  const [shelvesOn, setShelvesOn] = useState(true);
  const [menuMode, setMenuMode] = useState('smart');
  const [menu, setMenu] = useState(null);
  const [selected, setSelected] = useState(null);
  const [renamingId, setRenamingId] = useState(null);
  const [clipboard, setClipboard] = useState(null);
  const [dragging, setDragging] = useState(null);
  const [dragOver, setDragOver] = useState(null);
  const [magnet, setMagnet] = useState(false);
  const [tempCollapsed, setTempCollapsed] = useState(false);
  const [toasts, setToasts] = useState([]);
  const [preview, setPreview] = useState(null);
  const [stack, setStack] = useState(null);
  const [stackView, setStackView] = useState('fan');
  const [win, setWin] = useState({ open: false, max: false, min: false, x: 0, y: 90, w: 880, h: 540, loc: 'Desktop', q: '' });
  const [dockReveal, setDockReveal] = useState(false);
  const [music, setMusic] = useState({ active: false, playing: false, track: 0, elapsed: 0 });
  const [sys, setSys] = useState({ wifi: true, vol: true });
  const [steps, setSteps] = useState([]);
  const [hintOn, setHintOn] = useState(true);
  const [running, setRunning] = useState({ browser: true });
  const [bouncing, setBouncing] = useState(null);
  const [dockHover, setDockHover] = useState(null);
  const [mx, setMx] = useState(null);
  const [scanning, setScanning] = useState(false);
  const menuRef = useRef(null);
  const iconRefs = useRef({});
  const restCenters = useRef({});
  const toastSeq = useRef(0);

  const markStep = useCallback((s) => setSteps((st) => (st.includes(s) ? st : [...st, s])), []);
  const fileById = useCallback((id) => files.find((f) => f.id === id), [files]);

  /* ── clocks & music ── */
  useEffect(() => { const t = setInterval(() => setNow(new Date()), 1000); return () => clearInterval(t); }, []);
  useEffect(() => {
    if (!music.playing) return;
    const t = setInterval(() => setMusic((m) => {
      const len = TRACKS[m.track].len;
      return m.elapsed + 1 >= len ? { ...m, track: (m.track + 1) % TRACKS.length, elapsed: 0 } : { ...m, elapsed: m.elapsed + 1 };
    }), 1000);
    return () => clearInterval(t);
  }, [music.playing]);
  useEffect(() => { if (steps.length === ONBOARDING.length) { const t = setTimeout(() => setHintOn(false), 2600); return () => clearTimeout(t); } }, [steps.length]);

  /* ── toasts ── */
  const dismissToast = useCallback((id) => {
    setToasts((ts) => ts.map((t) => (t.id === id ? { ...t, leaving: true } : t)));
    setTimeout(() => setToasts((ts) => ts.filter((t) => t.id !== id)), 320);
  }, []);
  const patchToast = useCallback((id, p) => setToasts((ts) => ts.map((t) => (t.id === id ? { ...t, ...p } : t))), []);
  const toast = useCallback((t) => {
    const id = ++toastSeq.current;
    setToasts((ts) => [...ts.slice(-3), { id, ...t }]);
    if (!t.progress) setTimeout(() => dismissToast(id), t.ttl || 4200);
    return id;
  }, [dismissToast]);
  const runTask = useCallback(({ title, steps: st, duration = 2200, done }) => {
    const id = toast({ title, steps: st, step: 0, progress: true, duration });
    st?.forEach((_, i) => i > 0 && setTimeout(() => patchToast(id, { step: i }), (duration * i) / st.length));
    setTimeout(() => {
      const r = done();
      patchToast(id, { progress: false, success: true, ...r });
      setTimeout(() => dismissToast(id), r.ttl || 5600);
    }, duration);
  }, [toast, patchToast, dismissToast]);

  /* ── file ops ── */
  const updateFile = useCallback((id, p) => setFiles((fs) => fs.map((f) => (f.id === id ? { ...f, ...(typeof p === 'function' ? p(f) : p) } : f))), []);
  const addFile = useCallback((f, afterId) => {
    const nf = { ...f, isNew: true };
    setFiles((fs) => {
      const i = fs.findIndex((x) => x.id === afterId);
      const n = [...fs];
      n.splice(i < 0 ? n.length : i + 1, 0, nf);
      return n;
    });
    setTimeout(() => updateFile(nf.id, { isNew: false }), 3000);
    return nf;
  }, [updateFile]);
  const uniqueName = useCallback((name) => {
    const names = new Set(files.map((f) => f.name));
    if (!names.has(name)) return name;
    const b = baseOf(name), e = extOf(name);
    for (let i = 2; ; i++) { const n = `${b} (${i})${e ? '.' + e : ''}`; if (!names.has(n)) return n; }
  }, [files]);

  const deleteFile = (id) => {
    const f = fileById(id); if (!f) return;
    const idx = files.findIndex((x) => x.id === id);
    setFiles((fs) => fs.filter((x) => x.id !== id));
    setSelected(null);
    toast({ icon: Trash2, title: 'Moved to Recycle Bin', desc: f.name, danger: true, action: { label: 'Undo', icon: Undo2, fn: () => setFiles((fs) => { const n = [...fs]; n.splice(idx, 0, f); return n; }) } });
  };
  const commitRename = (id, name) => {
    setRenamingId(null);
    if (!name) return;
    const f = fileById(id);
    if (f && name !== f.name) { updateFile(id, { name }); toast({ icon: PencilLine, title: 'Renamed', desc: `${f.name} → ${name}`, ttl: 2600 }); }
  };
  const doPaste = (shelf) => {
    if (!clipboard) return;
    const f = fileById(clipboard.id);
    if (!f) { setClipboard(null); return; }
    if (clipboard.mode === 'cut') { updateFile(f.id, { shelf }); setClipboard(null); toast({ icon: ClipboardPaste, title: 'Moved', desc: `${f.name} → ${shelf === 'projects' ? 'Active Projects' : 'Quick Drop Zone'}`, ttl: 2600 }); }
    else { const b = baseOf(f.name), e = extOf(f.name); addFile({ ...f, id: nid(), shelf, name: uniqueName(f.isFolder ? `${f.name} - Copy` : `${b} - Copy.${e}`) }); toast({ icon: ClipboardPaste, title: 'Pasted copy', desc: f.name, ttl: 2600 }); }
  };
  const newFile = (ext) => {
    const f = addFile({ id: nid(), name: uniqueName(`Untitled.${ext}`), shelf: 'drop', size: 0, content: ext === 'md' ? '# Untitled\n\n- ' : '' });
    setShelvesOn(true);
    setSelected(f.id);
    setTimeout(() => setRenamingId(f.id), 60);
  };
  const organize = () => {
    const order = { folder: 0, doc: 1, image: 2, archive: 3 };
    let moved = 0;
    setFiles((fs) => fs.map((f) => {
      if (f.shelf === 'temp') return f;
      const k = kindOf(f);
      const target = k === 'doc' || k === 'folder' ? 'projects' : 'drop';
      if (target !== f.shelf) moved++;
      return { ...f, shelf: target };
    }).sort((a, b) => order[kindOf(a)] - order[kindOf(b)] || a.name.localeCompare(b.name)));
    setShelvesOn(true);
    setScanning(true);
    setTimeout(() => setScanning(false), 900);
    setTimeout(() => toast({ icon: LayoutGrid, title: 'Desktop organized', desc: `Documents & folders → Active Projects · Images & archives → Quick Drop. Sorted by type and name.` }), 50);
    return moved;
  };
  const switchWallpaper = () => { setWpIndex((i) => (i + 1) % WALLPAPERS.length); toast({ icon: Palette, title: `Theme: ${WALLPAPERS[(wpIndex + 1) % WALLPAPERS.length].name}`, desc: 'Glass surfaces re-tinted from the wallpaper ambient color', ttl: 2600 }); };

  /* AI / smart actions */
  const removeBg = (f) => runTask({
    title: 'AI Remove Background', steps: ['Detecting subject', 'Refining hair & edges', 'Compositing alpha matte'], duration: 2600,
    done: () => { const n = addFile({ ...f, id: nid(), name: uniqueName(`${baseOf(f.name)}-cutout.png`), cutout: true, size: Math.round(f.size * 0.7) }, f.id); return { title: 'Background removed', desc: `Saved ${n.name} · transparent PNG next to the original`, action: { label: 'Preview', icon: Eye, fn: () => setPreview(n.id) } }; },
  });
  const upscale = (f) => runTask({
    title: '4× Lossless Upscale', steps: ['Analyzing texture detail', 'Super-resolving 4×', 'Sharpening & denoising'], duration: 3000,
    done: () => { updateFile(f.id, (x) => ({ w: x.w * 4, h: x.h * 4, size: Math.round(x.size * 3.6), upscaled: true })); return { title: 'Upscaled 4×', desc: `${f.w}×${f.h} → ${f.w * 4}×${f.h * 4} · ${f.name}` }; },
  });
  const convert = (f, to) => runTask({
    title: `Converting to ${to.toUpperCase()}`, steps: ['Re-encoding', 'Optimizing'], duration: 1400,
    done: () => { const ratio = to === 'webp' ? 0.36 : 0.58; const n = addFile({ ...f, id: nid(), name: uniqueName(`${baseOf(f.name)}.${to}`), size: Math.round(f.size * ratio) }, f.id); return { title: `Converted to ${to.toUpperCase()}`, desc: `${n.name} · ${fmtSize(n.size)} (−${Math.round((1 - ratio) * 100)}% smaller)` }; },
  });
  const smartExtract = (f) => runTask({
    title: `Smart Extract · ${f.name}`, steps: ['Reading archive index', 'Analyzing folder structure', 'Extracting files'], duration: 2200,
    done: () => {
      const a = f.archive;
      if (a.single) {
        const top = a.items[0];
        addFile({ id: nid(), name: uniqueName(top.name), isFolder: true, children: top.children || [], shelf: f.shelf, size: 0 }, f.id);
        return { title: 'Extracted directly', desc: `Single top-level folder detected → “${top.name}/” placed here without an extra nested folder.`, ttl: 7000 };
      }
      const name = uniqueName(baseOf(f.name));
      addFile({ id: nid(), name, isFolder: true, children: a.items.map((i) => (i.isFolder ? `${i.name}/` : i.name)), shelf: f.shelf, size: 0 }, f.id);
      return { title: 'Extracted into wrapper folder', desc: `${a.items.length} loose items detected → auto-created “${name}/” so your desktop stays clean.`, ttl: 7000 };
    },
  });
  const summarizeDoc = (f) => runTask({
    title: `Summarizing ${f.name}`, steps: ['Reading document', 'Extracting key points', 'Writing summary'], duration: 2400,
    done: () => { const s = summarize(f); updateFile(f.id, { summary: s }); return { title: 'AI summary ready', desc: s.slice(0, 2).join(' · '), action: { label: 'Open summary', icon: Sparkles, fn: () => setPreview(f.id) }, ttl: 8000 }; },
  });
  const exportPdf = (f) => runTask({
    title: 'Exporting as PDF', steps: ['Laying out pages', 'Embedding fonts'], duration: 1600,
    done: () => { const n = addFile({ ...f, id: nid(), name: uniqueName(`${baseOf(f.name)}.pdf`), size: Math.max(40, f.size * 8), summary: undefined }, f.id); return { title: 'PDF exported', desc: n.name }; },
  });
  const compress = (f) => runTask({
    title: `Compressing ${f.name}`, steps: ['Collecting files', 'Deflating'], duration: 1500,
    done: () => { const n = addFile({ id: nid(), name: uniqueName(`${f.name}.zip`), shelf: f.shelf, size: 640, archive: { single: true, items: [{ name: f.name, isFolder: true, children: f.children }] } }, f.id); return { title: 'Archive created', desc: n.name }; },
  });

  const openExplorer = (loc) => { setWin((w) => ({ ...w, open: true, min: false, loc: loc || w.loc, x: w.open ? w.x : Math.max(20, window.innerWidth / 2 - w.w / 2) })); setStack(null); };
  const toggleShelves = () => { setShelvesOn((s) => !s); markStep('shelves'); };

  const smartActionsFor = (f) => {
    if (!f) {
      return [
        { id: 'new', icon: FilePlus2, label: 'New file', sub: 'Created in Quick Drop, ready to rename', pills: [{ label: 'Markdown', run: () => newFile('md') }, { label: 'TXT', run: () => newFile('txt') }] },
        { id: 'shelves', icon: Layers, label: shelvesOn ? 'Hide Desktop Shelves' : 'Show Desktop Shelves', sub: 'Or double-click empty wallpaper', run: toggleShelves },
        { id: 'org', icon: LayoutGrid, label: 'Auto-Organize Desktop', sub: 'Sort files into shelves by type', ai: true, run: organize },
        { id: 'wp', icon: Palette, label: 'Switch Wallpaper Theme', sub: `Next: ${WALLPAPERS[(wpIndex + 1) % WALLPAPERS.length].name}`, run: switchWallpaper },
      ];
    }
    const k = kindOf(f);
    if (k === 'image') return [
      { id: 'rmbg', icon: Wand2, label: 'AI Remove Background', sub: 'One-click cutout · keeps original', ai: true, run: () => removeBg(f) },
      { id: 'up', icon: ZoomIn, label: '4× Lossless Upscale', sub: `${f.w}×${f.h} → ${f.w * 4}×${f.h * 4}`, ai: true, run: () => upscale(f) },
      { id: 'conv', icon: FileType2, label: 'Convert', sub: 'Smaller, web-ready copy', pills: [{ label: 'WebP', run: () => convert(f, 'webp') }, { label: 'JPG', run: () => convert(f, 'jpg') }] },
      { id: 'cpimg', icon: CopyIcon, label: 'Copy Image', sub: 'Pixels to clipboard, paste anywhere', run: () => toast({ icon: CopyIcon, title: 'Image copied', desc: `${f.name} · ${f.w}×${f.h} bitmap on clipboard`, ttl: 2600 }) },
      { id: 'pv', icon: Eye, label: 'Quick Preview', kbd: 'Space', run: () => setPreview(f.id) },
    ];
    if (k === 'archive') return [
      { id: 'ext', icon: Package, label: 'Smart Extract', sub: 'Single-folder archives extract directly; multi-file archives get an auto wrapper folder', ai: true, run: () => smartExtract(f) },
      { id: 'pvz', icon: Eye, label: 'Preview Contents', sub: `${f.archive.items.length} top-level item${f.archive.items.length > 1 ? 's' : ''} · no extraction needed`, run: () => setPreview(f.id) },
    ];
    if (k === 'folder') return [
      { id: 'open', icon: FolderOpen, label: 'Open in Spatial Explorer', run: () => openExplorer('Desktop') },
      { id: 'pvf', icon: Eye, label: 'Quick Preview', sub: `${f.children?.length || 0} items`, run: () => setPreview(f.id) },
      { id: 'zip', icon: FileArchive, label: 'Compress to ZIP', run: () => compress(f) },
    ];
    return [
      { id: 'sum', icon: Sparkles, label: 'Summarize with AI', sub: 'Key points in 3 bullets', ai: true, run: () => summarizeDoc(f) },
      ...(extOf(f.name) !== 'pdf' ? [{ id: 'pdf', icon: FileDown, label: 'Export as PDF', sub: 'Print-ready copy next to the original', run: () => exportPdf(f) }] : []),
      { id: 'pvd', icon: Eye, label: 'Quick Preview', kbd: 'Space', run: () => setPreview(f.id) },
    ];
  };

  const topActionsFor = (f, shelf) => {
    if (!f) return [
      { id: 'paste', icon: ClipboardPaste, label: 'Paste', disabled: !clipboard, run: () => doPaste(shelf || 'drop') },
      { id: 'refresh', icon: RefreshCw, label: 'Refresh', run: () => { setScanning(true); setTimeout(() => setScanning(false), 900); } },
      { id: 'pers', icon: Palette, label: 'Personalize', run: switchWallpaper },
      { id: 'disp', icon: Monitor, label: 'Display', run: () => toast({ icon: Monitor, title: 'Display', desc: '2560×1440 · 120 Hz · HDR on', ttl: 2400 }) },
    ];
    return [
      { id: 'copy', icon: Copy, label: 'Copy', run: () => { setClipboard({ mode: 'copy', id: f.id }); toast({ icon: Copy, title: 'Copied', desc: `${f.name} · right-click a shelf to paste`, ttl: 2400 }); } },
      { id: 'cut', icon: Scissors, label: 'Cut', run: () => { setClipboard({ mode: 'cut', id: f.id }); toast({ icon: Scissors, title: 'Cut', desc: `${f.name} · right-click a shelf to paste`, ttl: 2400 }); } },
      { id: 'ren', icon: PencilLine, label: 'Rename', run: () => setRenamingId(f.id) },
      { id: 'del', icon: Trash2, label: 'Delete', danger: true, run: () => deleteFile(f.id) },
      { id: 'share', icon: Share2, label: 'Share', run: () => toast({ icon: Share2, title: 'Nearby Share', desc: `Link to ${f.name} copied · expires in 7 days`, ttl: 3000 }) },
    ];
  };

  const radialSectorsFor = (f, shelf) => {
    if (!f) return [
      { icon: FilePlus2, short: 'New .md', label: 'New Markdown file', run: () => newFile('md') },
      { icon: LayoutGrid, short: 'Organize', label: 'Auto-organize', run: organize },
      { icon: Palette, short: 'Theme', label: 'Switch wallpaper', run: switchWallpaper },
      { icon: Layers, short: 'Shelves', label: 'Toggle shelves', run: toggleShelves },
      { icon: ClipboardPaste, short: 'Paste', label: 'Paste', disabled: !clipboard, run: () => doPaste(shelf || 'drop') },
      { icon: RefreshCw, short: 'Refresh', label: 'Refresh', run: () => { setScanning(true); setTimeout(() => setScanning(false), 900); } },
    ];
    const t = topActionsFor(f);
    const k = kindOf(f);
    const smart = k === 'image' ? { icon: Wand2, short: 'Cutout', label: 'AI Remove BG', run: () => removeBg(f) }
      : k === 'archive' ? { icon: Package, short: 'Extract', label: 'Smart Extract', run: () => smartExtract(f) }
        : k === 'folder' ? { icon: FolderOpen, short: 'Open', label: 'Open folder', run: () => openExplorer('Desktop') }
          : { icon: Sparkles, short: 'Summarize', label: 'AI Summary', run: () => summarizeDoc(f) };
    // Order clockwise from top: Copy, Cut, Rename, Smart, Share, Delete
    return [
      { ...t[0], short: 'Copy', label: 'Copy' },
      { ...t[1], short: 'Cut', label: 'Cut' },
      { ...t[2], short: 'Rename', label: 'Rename' },
      { ...smart },
      { ...t[4], short: 'Share', label: 'Share' },
      { ...t[3], short: 'Delete', label: 'Delete' },
    ];
  };

  /* ── desktop events ── */
  const isChrome = (el) => el.closest('[data-ui],[data-shelf],[data-file-id],[data-widget],[data-dock]');
  const onContextMenu = (e) => {
    e.preventDefault();
    const fileEl = e.target.closest('[data-file-id]');
    if (!fileEl && e.target.closest('[data-ui],[data-widget],[data-dock]')) return;
    const shelfEl = e.target.closest('[data-shelf]');
    const id = fileEl?.dataset.fileId || null;
    if (id && !fileById(id)) return; // downloads items, etc.
    if (id) { setSelected(id); markStep('menu'); }
    setStack(null);
    setMenu({ x: e.clientX, y: e.clientY, fileId: id, shelf: shelfEl?.dataset.shelf, key: Date.now() });
  };
  const onDoubleClick = (e) => { if (!isChrome(e.target)) toggleShelves(); };
  const onMouseDown = (e) => { if (!e.target.closest('[data-file-id]') && !e.target.closest('[data-ui]')) setSelected(null); };
  const onMouseMove = (e) => {
    const h = window.innerHeight;
    if (e.clientY >= h - 10) setDockReveal(true);
    else if (e.clientY < h - 120) setDockReveal(false);
  };

  // Close smart menu & stacks on outside press
  useEffect(() => {
    const down = (e) => {
      if (menu && menuMode === 'smart' && menuRef.current && !menuRef.current.contains(e.target)) setMenu(null);
      if (stack && !e.target.closest('[data-stack-popover],[data-stack-btn]')) setStack(null);
    };
    window.addEventListener('mousedown', down);
    return () => window.removeEventListener('mousedown', down);
  }, [menu, menuMode, stack]);

  // Keyboard
  useEffect(() => {
    const key = (e) => {
      if (e.target.matches('input,textarea')) return;
      if (e.key === 'Escape') { setMenu(null); setPreview(null); setStack(null); }
      if (!selected) return;
      if (e.key === 'F2') { e.preventDefault(); setRenamingId(selected); }
      if (e.key === 'Delete') deleteFile(selected);
      if (e.key === ' ') { e.preventDefault(); setPreview((p) => (p ? null : selected)); }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  });

  /* ── drag & drop ── */
  const onDragStart = (e, id) => {
    e.dataTransfer.effectAllowed = 'copyMove';
    e.dataTransfer.setData('text/plain', id);
    // defer state so the browser captures the drag image first
    requestAnimationFrame(() => { setDragging(id); setTempCollapsed(false); });
    setMenu(null);
    markStep('drag');
  };
  const onDragEnd = () => { setDragging(null); setDragOver(null); setMagnet(false); };
  const onDropTo = (shelf) => {
    const id = dragging;
    setDragOver(null); setMagnet(false); setDragging(null);
    if (!id) return;
    if (id.startsWith('dl:')) {
      const d = downloads.find((x) => `dl:${x.id}` === id);
      if (d) { addFile({ ...d, id: nid(), name: uniqueName(d.name), shelf, origin: shelf === 'temp' ? 'drop' : undefined }); toast({ icon: Download, title: 'Copied from Downloads', desc: d.name, ttl: 2400 }); }
      return;
    }
    const f = fileById(id);
    if (!f || f.shelf === shelf) return;
    updateFile(id, (x) => ({ shelf, origin: shelf === 'temp' ? x.shelf : undefined }));
    setShelvesOn(true);
  };
  const onRootDragOver = (e) => { if (dragging) { const m = e.clientX < 150; if (m !== magnet) setMagnet(m); } };

  const tempItems = files.filter((f) => f.shelf === 'temp');
  const tempVisible = !!dragging || tempItems.length > 0;
  const sendAll = (shelf) => {
    setFiles((fs) => fs.map((f) => (f.shelf === 'temp' ? { ...f, shelf, origin: undefined } : f)));
    toast({ icon: ArrowRight, title: `Moved ${tempItems.length} item${tempItems.length > 1 ? 's' : ''}`, desc: `Batch transfer → ${shelf === 'projects' ? 'Active Projects' : 'Quick Drop Zone'}`, ttl: 2600 });
    setShelvesOn(true);
  };
  const clearTemp = () => {
    setFiles((fs) => fs.map((f) => (f.shelf === 'temp' ? { ...f, shelf: f.origin || 'drop', origin: undefined } : f)));
    toast({ icon: Undo2, title: 'Drop shelf cleared', desc: 'Files returned to where they came from', ttl: 2400 });
  };

  /* ── dock ── */
  const dockHidden = win.open && win.max && !win.min && !dockReveal && !stack;
  const dockItems = [
    { id: 'explorer', label: 'Spatial File Explorer', icon: Folder, bg: 'linear-gradient(160deg,#ffd769,#e09a1f)' },
    { id: 'browser', label: 'Edge Browser', icon: Globe, bg: 'linear-gradient(160deg,#4fc3ff,#1062e0)' },
    { id: 'mail', label: 'Mail', icon: Mail, bg: 'linear-gradient(160deg,#6ad6ff,#2a7fff)', badge: 3 },
    { id: 'music', label: music.playing ? 'Music · Playing' : 'Music', icon: Music2, bg: 'linear-gradient(160deg,#ff6b9a,#e4234f)' },
    { id: 'photos', label: 'Photos', icon: ImageIcon, bg: 'linear-gradient(160deg,#a78bfa,#ec4899 60%,#f59e0b)' },
    { id: 'terminal', label: 'Terminal', icon: Terminal, bg: 'linear-gradient(160deg,#3a3f4b,#16181d)' },
    { id: 'settings', label: 'Settings', icon: Settings, bg: 'linear-gradient(160deg,#9aa6b8,#535d6e)' },
    { sep: 1 },
    { id: 'downloads', label: 'Downloads', icon: Download, bg: 'linear-gradient(160deg,#79b8ff,#3b6fd8)', stack: true },
    { id: 'desktop', label: 'Desktop', icon: Monitor, bg: 'linear-gradient(160deg,#5eead4,#0f8f84)', stack: true },
    { id: 'trash', label: 'Recycle Bin', icon: Trash2, bg: 'rgba(255,255,255,.14)' },
  ];
  const appItems = dockItems.filter((d) => !d.sep);
  const onDockEnter = () => {
    markStep('dockhover');
    const c = {};
    appItems.forEach((it) => { const r = iconRefs.current[it.id]?.getBoundingClientRect(); if (r) c[it.id] = r.left + r.width / 2; });
    restCenters.current = c;
  };
  const scaleOf = (id) => (mx == null || restCenters.current[id] == null ? 1 : magnify(Math.abs(mx - restCenters.current[id])));
  const bounce = (id) => { setBouncing(id); setTimeout(() => setBouncing(null), 720); };
  const onDockClick = (it) => {
    if (it.stack) {
      const r = iconRefs.current[it.id]?.getBoundingClientRect();
      setStack((s) => (s?.id === it.id ? null : { id: it.id, x: r ? r.left + r.width / 2 : window.innerWidth / 2 }));
      markStep('dock');
      return;
    }
    if (it.id === 'explorer') {
      if (win.open && !win.min) setWin((w) => ({ ...w, min: true }));
      else { bounce(it.id); openExplorer(); }
      return;
    }
    if (it.id === 'music') { setMusic((m) => ({ ...m, active: true, playing: !m.playing })); bounce(it.id); return; }
    if (it.id === 'settings') { switchWallpaper(); bounce(it.id); return; }
    if (it.id === 'trash') { toast({ icon: Trash2, title: 'Recycle Bin', desc: 'Deleted items can be restored from their toast with Undo', ttl: 2600 }); return; }
    bounce(it.id);
    setRunning((r) => ({ ...r, [it.id]: true }));
    toast({ icon: it.icon, title: `${it.label} launched`, desc: 'Demo app — try Explorer, Music, or the folder stacks', ttl: 2400 });
  };
  const isRunning = (id) => (id === 'explorer' ? win.open : id === 'music' ? music.active : !!running[id]);
  const isActive = (id) => (id === 'explorer' ? win.open && !win.min : id === 'music' ? music.playing : false);

  const maximize = () => { setWin((w) => ({ ...w, max: !w.max, min: false })); if (!win.max) markStep('max'); };

  /* ── render helpers ── */
  const renderCard = (f, dragId) => (
    <FileCard key={f.id} file={f} selected={selected === f.id} renaming={renamingId === f.id}
      onSelect={setSelected} onCommitRename={commitRename} onDragStart={onDragStart} onDragEnd={onDragEnd}
      onOpen={(x) => (kindOf(x) === 'folder' ? setPreview(x.id) : setPreview(x.id))}
      isCut={clipboard?.mode === 'cut' && clipboard.id === f.id} draggableId={dragId} />
  );
  const previewFile = preview ? fileById(preview) || downloads.find((d) => d.id === preview) : null;
  const menuFile = menu?.fileId ? fileById(menu.fileId) : null;
  const projects = files.filter((f) => f.shelf === 'projects');
  const drops = files.filter((f) => f.shelf === 'drop');
  const closeMenu = useCallback(() => setMenu(null), []);
  const radialSectors = useMemo(() => (menu && menuMode === 'radial' ? radialSectorsFor(menuFile, menu.shelf) : []), // eslint-disable-line react-hooks/exhaustive-deps
    [menu?.key, menuMode]);

  const cssVars = { '--accent': wp.accent, '--tint': wp.tint };
  const desktopVisible = shelvesOn;
  const hintShown = hintOn && !(win.open && win.max && !win.min);

  return (
    <div className="relative w-screen h-screen overflow-hidden select-none text-white" style={{ ...cssVars, height: '100vh' }}
      onContextMenu={onContextMenu} onDoubleClick={onDoubleClick} onMouseDown={onMouseDown} onMouseMove={onMouseMove} onDragOver={onRootDragOver}>
      <style>{STYLES}</style>
      <Wallpaper index={wpIndex} />

      {/* Organize / refresh scan sweep */}
      <div className="absolute inset-0 pointer-events-none z-10 transition-opacity duration-300" style={{
        opacity: scanning ? 1 : 0,
        background: 'linear-gradient(90deg, transparent, color-mix(in srgb, var(--accent) 22%, transparent), transparent)', backgroundSize: '50% 100%', backgroundRepeat: 'no-repeat',
        animation: scanning ? 'fx-shimmer .9s ease-out' : undefined,
      }} />

      {/* ── Top floating status bar ── */}
      <div data-ui className="absolute top-2.5 left-3 right-3 z-50 h-10 fx-glass rounded-[14px] flex items-center px-2.5 gap-2 text-[12px]">
        <div className="flex items-center gap-2 pl-1 pr-2">
          <div className="grid grid-cols-2 gap-[2px]">
            {[0, 1, 2, 3].map((i) => <span key={i} className="w-[7px] h-[7px] rounded-[1.5px]" style={{ background: `color-mix(in srgb, var(--accent) ${100 - i * 12}%, white)` }} />)}
          </div>
          <span className="font-semibold tracking-tight">FluentOS</span>
          <span className="text-white/45">·</span>
          <span className="text-white/70">{win.open && !win.min ? 'Spatial File Explorer' : 'Desktop'}</span>
        </div>
        <button onClick={toggleShelves} className="flex items-center gap-1.5 px-2.5 h-7 rounded-lg hover:bg-white/10 text-white/80">
          <Layers size={13} /> Shelves <span className={`w-1.5 h-1.5 rounded-full ${shelvesOn ? '' : 'bg-white/30'}`} style={shelvesOn ? { background: 'var(--accent)' } : undefined} />
        </button>
        <div className="flex-1" />
        {/* Menu mode toggle */}
        <div className="relative flex items-center h-7 p-0.5 rounded-lg bg-black/25 border border-white/10">
          <span className="absolute top-0.5 bottom-0.5 rounded-md transition-all duration-500 fx-ease" style={{ left: menuMode === 'smart' ? 2 : '50%', width: 'calc(50% - 2px)', background: 'rgba(255,255,255,.16)', boxShadow: 'inset 0 1px 0 rgba(255,255,255,.2)' }} />
          <button onClick={() => setMenuMode('smart')} className={`relative z-10 flex items-center gap-1.5 px-2.5 h-full text-[11px] ${menuMode === 'smart' ? 'text-white' : 'text-white/55'}`}><MousePointerClick size={12} />Smart Menu</button>
          <button onClick={() => setMenuMode('radial')} className={`relative z-10 flex items-center gap-1.5 px-2.5 h-full text-[11px] ${menuMode === 'radial' ? 'text-white' : 'text-white/55'}`}><CircleDot size={12} />Radial Pie</button>
        </div>
        <div className="flex items-center gap-0.5 ml-1">
          <button onClick={() => setSys((s) => ({ ...s, wifi: !s.wifi }))} className="w-8 h-7 grid place-items-center rounded-lg hover:bg-white/10" title="Wi-Fi">{sys.wifi ? <Wifi size={14} /> : <WifiOff size={14} className="text-white/45" />}</button>
          <button onClick={() => setSys((s) => ({ ...s, vol: !s.vol }))} className="w-8 h-7 grid place-items-center rounded-lg hover:bg-white/10" title="Volume">{sys.vol ? <Volume2 size={14} /> : <VolumeX size={14} className="text-white/45" />}</button>
          <div className="flex items-center gap-1 px-2 h-7 rounded-lg text-white/80"><BatteryMedium size={15} /><span className="text-[11px]">87%</span></div>
          <button onClick={() => toast({ icon: Bell, title: 'Focus session', desc: 'Notifications are quiet until 15:00', ttl: 2400 })} className="w-8 h-7 grid place-items-center rounded-lg hover:bg-white/10"><Bell size={14} /></button>
        </div>
        <div className="text-right leading-tight pl-2 pr-1.5 border-l border-white/10">
          <div className="text-[12px] tabular-nums">{now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })}</div>
          <div className="text-[10px] text-white/55">{now.toLocaleDateString([], { month: 'short', day: 'numeric', year: 'numeric' })}</div>
        </div>
      </div>

      {/* ── Onboarding hint pill ── */}
      <div data-ui className="absolute left-1/2 top-[60px] z-40 transition-all duration-700 fx-ease"
        style={{ transform: `translateX(-50%) translateY(${hintShown ? 0 : -20}px)`, opacity: hintShown ? 1 : 0, pointerEvents: hintShown ? 'auto' : 'none' }}>
        <div className="fx-glass-strong rounded-full pl-3 pr-1.5 py-1.5 flex items-center gap-1.5 text-[11px]">
          <Sparkles size={13} style={{ color: 'var(--accent)' }} />
          <span className="text-white/70 mr-1">Try</span>
          {ONBOARDING.map((s, i) => {
            const done = steps.includes(s.id);
            return (
              <span key={s.id} className="flex items-center gap-1 px-2 py-1 rounded-full transition-all duration-500 fx-ease"
                style={{ background: done ? 'color-mix(in srgb, var(--accent) 30%, transparent)' : 'rgba(255,255,255,.07)' }}>
                {done ? <Check size={11} /> : <span className="text-white/45 tabular-nums">{i + 1}</span>}
                <span className={`whitespace-nowrap ${done ? "text-white" : "text-white/80"}`}>{s.label}</span>
              </span>
            );
          })}
          <button onClick={() => setHintOn(false)} className="w-6 h-6 grid place-items-center rounded-full hover:bg-white/15 text-white/60 ml-0.5"><X size={13} /></button>
        </div>
      </div>

      {/* ── Desktop Shelves ── */}
      <div className="absolute left-6 top-[112px] z-20 w-[min(470px,40vw)] flex flex-col gap-3 transition-all duration-700 fx-ease"
        style={{
          transform: `translateX(${tempVisible && !tempCollapsed ? 214 : 0}px) translateY(${desktopVisible ? 0 : 24}px) scale(${desktopVisible ? 1 : 0.96})`,
          opacity: desktopVisible ? 1 : 0, filter: desktopVisible ? 'none' : 'blur(8px)', pointerEvents: desktopVisible ? 'auto' : 'none',
        }}>
        <Shelf id="projects" title="Active Projects" subtitle="Pinned working set · drag to reorganize" icon={Briefcase} files={projects}
          dragOver={dragOver} setDragOver={setDragOver} onDrop={onDropTo} accentHint="Drop project files here">
          {projects.map((f) => renderCard(f))}
        </Shelf>
        <Shelf id="drop" title="Quick Drop Zone" subtitle="Downloads, screenshots & new files land here" icon={Inbox} files={drops}
          dragOver={dragOver} setDragOver={setDragOver} onDrop={onDropTo} accentHint="Drop anything here">
          {drops.map((f) => renderCard(f))}
        </Shelf>
      </div>

      {/* ── Floating micro-widgets ── */}
      <div className="absolute right-6 top-[112px] z-20 w-[270px] flex flex-col gap-3 transition-all duration-700 fx-ease"
        style={{ transform: `translateY(${desktopVisible ? 0 : 24}px) scale(${desktopVisible ? 1 : 0.96})`, opacity: desktopVisible ? 1 : 0, filter: desktopVisible ? 'none' : 'blur(8px)', pointerEvents: desktopVisible ? 'auto' : 'none', transitionDelay: desktopVisible ? '60ms' : '0ms' }}>
        <ClockWidget now={now} />
        <StickyNoteWidget />
      </div>

      {/* Clean-canvas hint */}
      <div className="absolute left-1/2 top-1/2 z-10 pointer-events-none text-center transition-all duration-700 fx-ease"
        style={{ opacity: desktopVisible ? 0 : 1, transform: `translate(-50%, ${desktopVisible ? '-40%' : '-50%'})` }}>
        <div className="text-white/70 text-[13px] px-4 py-2 rounded-full fx-glass inline-flex items-center gap-2"><MousePointerClick size={14} />Double-click to bring back your shelves</div>
      </div>

      {/* ── Temporary Drop Shelf ── */}
      <TempShelf visible={tempVisible} collapsed={tempCollapsed && !dragging} magnet={magnet} dragOver={dragOver} setDragOver={setDragOver}
        onDrop={onDropTo} items={tempItems} dragging={!!dragging}
        renderItem={(f) => (
          <div key={f.id} className="relative group">
            <FileCard compact file={f} onDragStart={onDragStart} onDragEnd={onDragEnd} />
            <button onClick={() => updateFile(f.id, { shelf: f.origin || 'drop', origin: undefined })} title="Return to origin"
              className="absolute right-1.5 top-1/2 -translate-y-1/2 w-5 h-5 rounded-md grid place-items-center bg-white/10 opacity-0 group-hover:opacity-100 hover:bg-white/25"><X size={11} /></button>
          </div>
        )}
        onSendAll={sendAll} onClear={clearTemp} onCollapse={() => setTempCollapsed((c) => !c)} />

      {/* ── Explorer window ── */}
      {win.open && <Explorer win={win} setWin={setWin} files={files.filter((f) => f.shelf !== 'temp')} downloads={downloads} renderCard={renderCard} dockHidden={dockHidden} onMaximize={maximize} />}

      {/* Bottom-edge reveal hint when dock is hidden */}
      <div className="absolute bottom-0 left-1/2 -translate-x-1/2 z-[55] h-[3px] w-40 rounded-full transition-opacity duration-500 pointer-events-none"
        style={{ background: 'var(--accent)', opacity: dockHidden ? 0.7 : 0, animation: 'fx-breathe 2.4s ease-in-out infinite', boxShadow: '0 0 16px var(--accent)' }} />

      {/* ── Dock ── */}
      <div data-dock data-ui className="absolute left-1/2 bottom-[10px] z-[60] transition-transform duration-500 fx-ease"
        style={{ transform: `translateX(-50%) translateY(${dockHidden ? 'calc(100% + 24px)' : '0'})` }}
        onMouseEnter={onDockEnter} onMouseMove={(e) => setMx(e.clientX)} onMouseLeave={() => setMx(null)}>
        <div className="fx-glass rounded-[16px] px-2 pt-2 pb-[10px] flex items-end gap-1.5" style={{ boxShadow: 'inset 0 1px 0 rgba(255,255,255,.32), 0 0 0 1px rgba(0,0,0,.15), 0 22px 50px -12px rgba(0,0,0,.6)' }}>
          {dockItems.map((it, i) => it.sep ? (
            <div key={`sep${i}`} className="w-px h-9 bg-white/20 mx-1 self-center" />
          ) : (
            <DockIcon key={it.id} item={it} scale={scaleOf(it.id)} running={isRunning(it.id)} active={isActive(it.id)} bouncing={bouncing === it.id}
              hovered={dockHover === it.id} onHover={setDockHover} onClick={() => onDockClick(it)} iconRef={(el) => { iconRefs.current[it.id] = el; }} />
          ))}
          <div className="w-px h-9 bg-white/20 mx-1 self-center" />
          <Capsule music={music}
            onToggle={() => setMusic((m) => ({ ...m, active: true, playing: !m.playing }))}
            onNext={() => setMusic((m) => ({ ...m, track: (m.track + 1) % TRACKS.length, elapsed: 0, playing: true }))}
            onPrev={() => setMusic((m) => ({ ...m, track: (m.track + TRACKS.length - 1) % TRACKS.length, elapsed: 0, playing: true }))}
            onClose={() => setMusic((m) => ({ ...m, active: false, playing: false }))} />
        </div>
      </div>

      <StackPopover stack={stack} items={stack?.id === 'downloads' ? downloads : files.filter((f) => f.shelf !== 'temp').slice().reverse()} view={stackView} setView={setStackView}
        onOpenItem={(f) => { setPreview(f.id); setStack(null); }} onDragStart={onDragStart} onDragEnd={(e) => { onDragEnd(e); }}
        onOpenExplorer={() => openExplorer(stack?.id === 'downloads' ? 'Downloads' : 'Desktop')} />

      {/* ── Menus ── */}
      {menu && menuMode === 'smart' && (
        <SmartMenu key={menu.key} menu={menu} menuRef={menuRef} file={menuFile} topActions={topActionsFor(menuFile, menu.shelf)}
          actions={smartActionsFor(menuFile)} onClose={closeMenu} onSwitchMode={() => setMenuMode('radial')} />
      )}
      {menu && menuMode === 'radial' && <RadialMenu key={menu.key} menu={menu} file={menuFile} sectors={radialSectors} onClose={closeMenu} />}

      <PreviewModal file={previewFile} onClose={() => setPreview(null)} onExtract={smartExtract} />
      <Toasts toasts={toasts} onDismiss={dismissToast} />
    </div>
  );
}
