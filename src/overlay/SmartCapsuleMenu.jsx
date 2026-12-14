import React, { useEffect, useState } from 'react';
import {
  AppWindow,
  Archive,
  ClipboardPaste,
  ClipboardType,
  Code,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  File,
  FilePlus2,
  FileArchive,
  Files,
  FileText,
  Folder,
  FolderPlus,
  Info,
  Image as ImageIcon,
  ImageDown,
  Link2,
  ListTree,
  Monitor,
  MonitorCog,
  PackageOpen,
  Palette,
  PenLine,
  Pin,
  PinOff,
  Play,
  RefreshCw,
  Repeat,
  Scaling,
  Scissors,
  ShieldCheck,
  Sparkles,
  SquareTerminal,
  SquareArrowOutUpRight,
  TextCursorInput,
  Trash2,
  Wand2,
} from 'lucide-react';
import { createTranslator } from '../i18n/index.js';
import { NEW_FILE_TYPES, customActions, header, nativeRow, sectionLabel, smartActions, topActions } from './capsuleLogic.js';

const ICON = {
  open: ExternalLink,
  copy: Copy,
  cut: Scissors,
  rename: PenLine,
  delete: Trash2,
  paste: ClipboardPaste,
  newFolder: FolderPlus,
  newNote: FilePlus2,
  newFile: FilePlus2,
  refresh: RefreshCw,
  copyPath: Link2,
  openWith: AppWindow,
  editor: Wand2,
  copyImage: ImageDown,
  extract: PackageOpen,
  terminal: SquareTerminal,
  vscode: Code,
  copyText: ClipboardType,
  display: MonitorCog,
  personalize: Palette,
  eye: Eye,
  eyeOff: EyeOff,
  native: ListTree,
  convert: Repeat,
  resize: Scaling,
  compress: FileArchive,
  properties: Info,
  admin: ShieldCheck,
  custom: SquareArrowOutUpRight,
  pin: Pin,
  pinned: PinOff,
  play: Play,
  batchRename: TextCursorInput,
};
const HEADER_ICON = { image: ImageIcon, archive: Archive, folder: Folder, text: FileText, other: File, files: Files, desktop: Monitor, multi: Files };
const thumbUrl = (hash) => `http://fluent-asset.localhost/thumb/${hash}`;

/** Program icon of a custom action (glyph until its icon is cached). */
function RowIcon({ row }) {
  const [broken, setBroken] = useState(false);
  const I = ICON[row.icon] || Sparkles;
  if (row.image && !broken) return <img src={row.image} alt="" width={16} height={16} draggable={false} onError={() => setBroken(true)} />;
  return <I size={15} strokeWidth={1.9} />;
}

function Row({ r, onRun }) {
  const chooser = !!r.pills && !r.action; // pills only
  const clickable = !!r.action && !r.disabled;
  const pick = (e, p) => {
    e.stopPropagation();
    onRun(p.action, p.arg);
  };
  return (
    <div
      className="cap-row"
      data-chooser={chooser || undefined}
      data-split={(r.pills && r.action) || undefined}
      data-disabled={r.disabled || undefined}
      role={clickable ? 'button' : undefined}
      tabIndex={clickable ? 0 : undefined}
      onClick={() => clickable && onRun(r.action, r.arg)}
      onKeyDown={(e) => e.key === 'Enter' && clickable && onRun(r.action, r.arg)}
    >
      <div className="cap-row-icon">
        <RowIcon row={r} />
      </div>
      <div className="cap-row-text">
        <div className="cap-row-label">
          <span className="cap-row-name">{r.label}</span>
          {r.pills && r.action && (
            <span className="cap-inline-pills">
              {r.pills.map((p) => (
                <button key={p.id} className="cap-pill cap-pill-mini" title={p.title} onClick={(e) => pick(e, p)}>
                  {p.label}
                </button>
              ))}
            </span>
          )}
        </div>
        {r.sub && <div className="cap-row-sub">{r.sub}</div>}
        {chooser && (
          <div className="cap-pills">
            {r.pills.map((p) =>
              r.editors ? (
                <EditorPill key={p.id} pill={p} onRun={onRun} />
              ) : (
                <button key={p.id} className="cap-pill" onClick={(e) => pick(e, p)}>
                  <span className="cap-pill-label">{p.label}</span>
                </button>
              ),
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function EditorPill({ pill, onRun }) {
  const [broken, setBroken] = useState(false);
  return (
    <button className="cap-pill cap-editor" title={pill.title} onClick={() => onRun(pill.action, pill.arg)}>
      {pill.icon && !broken ? (
        <img src={pill.icon} alt="" width={18} height={18} draggable={false} onError={() => setBroken(true)} />
      ) : (
        <span className="cap-pill-letter">{pill.label.slice(0, 1)}</span>
      )}
      <span className="cap-pill-label">{pill.label}</span>
    </button>
  );
}

/**
 * The 304px Smart Capsule (visual language of FluentOS.jsx's prototype menu):
 * header, top icon bar and context-aware smart actions. Every action
 * is `onRun(action, arg)`; Rust executes it on the stored payload.
 */
export default function SmartCapsuleMenu({ payload, thumb, onRun }) {
  const h = header(payload);
  const top = topActions(payload);
  const rows = smartActions(payload);
  const custom = customActions(payload);
  const native = nativeRow(payload);
  const HIcon = HEADER_ICON[h.icon] || File;
  const shownThumb = thumb || h.thumb;
  const t = createTranslator(payload.lang);
  // v3.4: the "New file" type strip (closed again for every new menu).
  const [picker, setPicker] = useState(false);
  useEffect(() => setPicker(false), [payload.token]);

  return (
    <div className="cap-inner">
      <div className="cap-head">
        <div className="cap-thumb" data-kind={h.icon}>
          {shownThumb ? <img src={thumbUrl(shownThumb)} alt="" draggable={false} /> : <HIcon size={18} strokeWidth={1.8} />}
        </div>
        <div className="cap-titles">
          <div className="cap-title" title={h.title}>
            {h.title}
          </div>
          <div className="cap-sub" title={h.subtitle}>
            {h.subtitle}
          </div>
        </div>
      </div>

      <div className="cap-bar" style={{ gridTemplateColumns: `repeat(${top.length}, minmax(0, 1fr))` }}>
        {top.map((a) => {
          const I = ICON[a.icon];
          return (
            <button
              key={a.id}
              className="cap-bar-btn"
              data-danger={a.danger || undefined}
              data-on={(a.expandable && picker) || undefined}
              aria-expanded={a.expandable ? picker : undefined}
              title={a.expandable ? t('newFile.pick') : undefined}
              disabled={a.disabled}
              onClick={() => (a.expandable ? setPicker((v) => !v) : onRun(a.action))}
            >
              <I size={18} strokeWidth={1.8} />
              <span>{a.label}</span>
            </button>
          );
        })}
      </div>

      {picker && (
        <div className="cap-newfile" role="group" aria-label={t('newFile.pick')}>
          {NEW_FILE_TYPES.map((ft) => (
            <button key={ft.id} className="cap-newfile-pill" data-tone={ft.tone} title={t('newFile.type', { label: ft.label, ext: ft.ext })} onClick={() => onRun('newFile', ft.id)}>
              <i aria-hidden="true" />
              <span>{ft.label}</span>
              <em>{ft.ext}</em>
            </button>
          ))}
        </div>
      )}

      <div className="cap-sep" />
      <div className="cap-section">
        <Sparkles size={11} />
        {sectionLabel(payload)}
      </div>

      {rows.map((r) => (
        <Row key={r.id} r={r} onRun={onRun} />
      ))}
      {custom.length > 0 && (
        <>
          <div className="cap-sep" />
          <div className="cap-section">
            <SquareArrowOutUpRight size={11} />
            {createTranslator(payload.lang)('sec.custom')}
          </div>
          {custom.map((r) => (
            <Row key={r.id} r={r} onRun={onRun} />
          ))}
        </>
      )}
      {native && (
        <>
          <div className="cap-sep" />
          <Row r={native} onRun={onRun} />
        </>
      )}
    </div>
  );
}
