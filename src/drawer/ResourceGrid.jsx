import React, { useEffect, useRef, useState } from 'react';
import {
  Copy, File, FileArchive, FileAudio, FileCode, FileImage, FileSpreadsheet, FileText, FileVideo, Folder, FolderOpen,
  MoreHorizontal, Plus, SquareTerminal,
} from 'lucide-react';
import { AppIcon } from './AppGrid.jsx';
import { badgeLabel, shortPath } from './drawerLogic.js';
import { formatSize } from '../overlay/capsuleLogic.js';
import { usePointerReorder, useT } from './useDrawerState.js';

const EXT_ICON = [
  [FileImage, ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg', 'ico', 'heic', 'tif', 'tiff', 'psd']],
  [FileArchive, ['zip', '7z', 'rar', 'tar', 'gz', 'tgz', 'xz', 'bz2']],
  [FileCode, ['js', 'jsx', 'ts', 'tsx', 'json', 'rs', 'py', 'c', 'cpp', 'h', 'cs', 'go', 'java', 'html', 'css', 'toml', 'yaml', 'yml', 'xml', 'ps1', 'bat', 'cmd', 'sh']],
  [FileSpreadsheet, ['xls', 'xlsx', 'csv', 'ods', 'numbers']],
  [FileVideo, ['mp4', 'mkv', 'mov', 'avi', 'webm', 'wmv']],
  [FileAudio, ['mp3', 'flac', 'wav', 'm4a', 'ogg', 'aac']],
  [FileText, ['txt', 'md', 'pdf', 'doc', 'docx', 'rtf', 'log', 'ppt', 'pptx', 'odt']],
];
export function FileGlyph({ ext, size = 22 }) {
  const I = EXT_ICON.find(([, exts]) => exts.includes(ext))?.[0] || File;
  return <I size={size} strokeWidth={1.6} />;
}

/** Thumbnail (shell, 96px) or the typed glyph; a folder always gets the folder glyph. */
function ResIcon({ r, size = 22 }) {
  const [broken, setBroken] = useState(false);
  useEffect(() => setBroken(false), [r.thumb]);
  if (r.isDir) return <Folder size={size} strokeWidth={1.6} />;
  if (r.thumb && !broken) return <img src={r.thumb} alt="" draggable={false} onError={() => setBroken(true)} />;
  return <FileGlyph ext={r.ext} size={size} />;
}

/**
 * 常用文件夹 / 常用文件 cards (2 columns). Click opens; right-click (or the …
 * button) opens the resource menu; drag reorders; the trailing card pins more.
 * Unpinning only removes the reference — nothing on disk is touched.
 */
export default function ResourceGrid({ kind, items, focus, setFocus, onOpen, onMenu, onAdd, onReorder, onTerminal, onCopy, emptyText }) {
  const t = useT();
  const refs = useRef([]);
  const { drag, onPointerDown, wasDrag } = usePointerReorder(onReorder);
  const folder = kind === 'folder';
  useEffect(() => {
    if (focus >= 0) refs.current[focus]?.focus({ preventScroll: false });
  }, [focus, items]);

  return (
    <div className="dr-res-grid" data-kind={kind} role="grid">
      {items.map((r, i) => (
        <div
          key={r.id}
          ref={(el) => (refs.current[i] = el)}
          className="dr-res-card dr-reveal"
          role="gridcell"
          tabIndex={focus === i || (focus < 0 && i === 0) ? 0 : -1}
          title={`${r.path}\n${t('res.dragHint')}`}
          data-missing={!r.exists || undefined}
          data-reorder-index={i}
          data-dragging={drag?.from === i || undefined}
          data-drop={drag && drag.over === i && drag.from !== i ? (drag.over > drag.from ? 'after' : 'before') : undefined}
          onPointerDown={(e) => onPointerDown(e, i)}
          onFocus={() => setFocus(i)}
          onClick={() => !wasDrag() && onOpen(r)}
          onKeyDown={(e) => e.key === 'Enter' && e.target === e.currentTarget && onOpen(r)}
          onContextMenu={(e) => {
            e.preventDefault();
            setFocus(i);
            onMenu(e, r);
          }}
        >
          <span className="dr-res-icon" data-thumb={(!r.isDir && !!r.thumb) || undefined}>
            <ResIcon r={r} />
          </span>
          <span className="dr-res-text">
            <span className="dr-res-name">{r.name}</span>
            <span className="dr-res-sub">
              {!r.exists ? (
                <span className="dr-res-missing">{t('res.missing')}</span>
              ) : folder ? (
                shortPath(r.path)
              ) : (
                [r.ext ? r.ext.toUpperCase() : null, formatSize(r.size), r.parentName].filter(Boolean).join(' · ')
              )}
            </span>
          </span>
          <span className="dr-res-actions" onPointerDown={(e) => e.stopPropagation()}>
            {folder && r.exists && (
              <button className="dr-res-act" title={t('res.terminal')} onClick={(e) => (e.stopPropagation(), onTerminal(r))} tabIndex={-1}>
                <SquareTerminal size={13} />
              </button>
            )}
            <button className="dr-res-act" title={t('res.copyPath')} onClick={(e) => (e.stopPropagation(), onCopy(r))} tabIndex={-1}>
              <Copy size={13} />
            </button>
            <button className="dr-res-act" title="…" onClick={(e) => (e.stopPropagation(), onMenu(e, r))} tabIndex={-1}>
              <MoreHorizontal size={13} />
            </button>
          </span>
        </div>
      ))}
      {onAdd && (
        <button className="dr-res-card dr-res-add" onClick={onAdd} tabIndex={-1}>
          <span className="dr-res-icon">
            <Plus size={18} strokeWidth={1.8} />
          </span>
          <span className="dr-res-name">{t(folder ? 'res.addFolder' : 'res.addFile')}</span>
        </button>
      )}
      {items.length === 0 && emptyText !== null && <div className="dr-empty">{emptyText ?? t(folder ? 'empty.folders' : 'empty.files')}</div>}
    </div>
  );
}

/** Unified search results: apps, folders, files and system tools with a type badge. */
export function SearchResults({ results, focus, setFocus, onOpen, onMenu, emptyText }) {
  const t = useT();
  const refs = useRef([]);
  useEffect(() => {
    if (focus >= 0) refs.current[focus]?.focus({ preventScroll: false });
  }, [focus, results]);
  return (
    <div className="dr-results" role="listbox">
      {results.map(({ type, item }, i) => (
        <button
          key={`${type}:${item.id}`}
          ref={(el) => (refs.current[i] = el)}
          className="dr-result dr-reveal"
          role="option"
          aria-selected={focus === i}
          data-top={i === 0 || undefined}
          data-missing={(type === 'folder' || type === 'file') && !item.exists ? true : undefined}
          tabIndex={focus === i || (focus < 0 && i === 0) ? 0 : -1}
          onFocus={() => setFocus(i)}
          onClick={(e) => onOpen({ type, item }, { newInstance: e.shiftKey })}
          onContextMenu={(e) => {
            e.preventDefault();
            setFocus(i);
            onMenu(e, { type, item });
          }}
        >
          <span className="dr-result-icon">
            {type === 'app' || type === 'system' ? <AppIcon app={item} size={28} /> : type === 'folder' ? <FolderOpen size={20} strokeWidth={1.6} /> : <ResIcon r={item} size={20} />}
          </span>
          <span className="dr-res-text">
            <span className="dr-res-name">{item.name}</span>
            {(type === 'folder' || type === 'file') && <span className="dr-res-sub">{item.exists ? shortPath(item.path, 3) : t('res.missing')}</span>}
          </span>
          <span className="dr-badge" data-type={type}>
            {badgeLabel(type, t)}
          </span>
        </button>
      ))}
      {results.length === 0 && <div className="dr-empty">{emptyText}</div>}
    </div>
  );
}
