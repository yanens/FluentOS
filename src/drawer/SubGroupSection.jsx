import React, { useEffect, useRef, useState } from 'react';
import { ArrowDown, ArrowUp, ChevronDown, Pencil, Plus, Trash2 } from 'lucide-react';
import { useT } from './useDrawerState.js';

/** One-line name input: Enter commits (non-empty), Esc / blur-when-empty cancels. */
export function InlineName({ initial = '', placeholder, onDone, onCancel, className = '' }) {
  const [v, setV] = useState(initial);
  const ref = useRef(null);
  const done = useRef(false);
  useEffect(() => {
    ref.current?.focus();
    ref.current?.select();
  }, []);
  const finish = (fn) => {
    if (done.current) return;
    done.current = true;
    fn();
  };
  const commit = () => finish(() => (v.trim() && v.trim() !== initial ? onDone(v.trim()) : onCancel()));
  const cancel = () => finish(onCancel);
  return (
    <input
      ref={ref}
      className={`dr-sg-input ${className}`}
      value={v}
      maxLength={24}
      placeholder={placeholder}
      spellCheck={false}
      onChange={(e) => setV(e.target.value)}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
      onBlur={commit}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === 'Enter') commit();
        if (e.key === 'Escape') cancel();
      }}
    />
  );
}

/** "未分组 / Ungrouped" sub-header (shown only while a view has sub-groups). */
export function UngroupedHeader({ count, onAdd, addLabel }) {
  const t = useT();
  return (
    <div className="dr-sg-plain">
      <span className="dr-sg-name">{t('sg.ungrouped')}</span>
      <span className="dr-sg-count">{count}</span>
      <span className="dr-sg-fill" />
      {onAdd && (
        <button className="dr-sg-add" onClick={onAdd}>
          <Plus size={12} strokeWidth={2.2} /> {addLabel}
        </button>
      )}
    </div>
  );
}

/**
 * Collapsible sub-group of an app category, 常用文件夹 or 常用文件: header
 * (chevron · name · count · hover actions) over a `grid-template-rows`
 * 0fr ↔ 1fr body. Deleting a sub-group only releases its items.
 */
export default function SubGroupSection({ group, count, canUp, canDown, onToggle, onRename, onDelete, onMove, onAdd, addTitle, children }) {
  const t = useT();
  const [renaming, setRenaming] = useState(false);
  const open = !group.collapsed;
  const stop = (fn) => (e) => {
    e.stopPropagation();
    fn();
  };
  return (
    <section className="dr-sg" data-open={open || undefined} aria-label={group.name}>
      <div
        className="dr-sg-head dr-reveal"
        role="button"
        tabIndex={0}
        aria-expanded={open}
        onClick={() => !renaming && onToggle()}
        onKeyDown={(e) => {
          if (renaming || e.target !== e.currentTarget) return;
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            e.stopPropagation();
            onToggle();
          }
        }}
      >
        <ChevronDown size={14} className="dr-sg-chev" />
        {renaming ? (
          <InlineName
            initial={group.name}
            onCancel={() => setRenaming(false)}
            onDone={(name) => {
              setRenaming(false);
              onRename(name);
            }}
          />
        ) : (
          <span className="dr-sg-name" title={group.name}>
            {group.name}
          </span>
        )}
        <span className="dr-sg-count">{count}</span>
        <span className="dr-sg-fill" />
        <span className="dr-sg-acts" onPointerDown={(e) => e.stopPropagation()}>
          <button className="dr-sg-act" title={addTitle} onClick={stop(onAdd)} tabIndex={-1}>
            <Plus size={13} />
          </button>
          <button className="dr-sg-act" title={t('sg.up')} disabled={!canUp} onClick={stop(() => onMove(-1))} tabIndex={-1}>
            <ArrowUp size={13} />
          </button>
          <button className="dr-sg-act" title={t('sg.down')} disabled={!canDown} onClick={stop(() => onMove(1))} tabIndex={-1}>
            <ArrowDown size={13} />
          </button>
          <button className="dr-sg-act" title={t('sg.rename')} onClick={stop(() => setRenaming(true))} tabIndex={-1}>
            <Pencil size={12} />
          </button>
          <button className="dr-sg-act" data-danger title={t('sg.deleteTip')} onClick={stop(onDelete)} tabIndex={-1}>
            <Trash2 size={12} />
          </button>
        </span>
      </div>
      <div className="dr-sg-body" inert={open ? undefined : ''}>
        <div className="dr-sg-inner">{count === 0 ? <div className="dr-sg-empty">{t('sg.empty')}</div> : children}</div>
      </div>
    </section>
  );
}
