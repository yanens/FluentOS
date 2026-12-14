import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Search, X } from 'lucide-react';
import { AppIcon } from './AppGrid.jsx';
import { searchApps } from './drawerLogic.js';
import { useT } from './useDrawerState.js';

/** Multi-select picker: adds installed apps to ★ 常用 or a user category. */
export default function AddAppsModal({ apps, existing, title, onAdd, onClose }) {
  const t = useT();
  const [q, setQ] = useState('');
  const [picked, setPicked] = useState(() => new Set());
  const input = useRef(null);
  useEffect(() => input.current?.focus(), []);

  const has = useMemo(() => new Set(existing), [existing]);
  const list = useMemo(() => (q.trim() ? searchApps(apps, q, 200) : [...apps].sort((a, b) => a.name.localeCompare(b.name))), [apps, q]);
  const toggle = (id) =>
    setPicked((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });

  return (
    <div className="dr-modal-scrim" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div
        className="dr-modal"
        role="dialog"
        aria-label={title}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === 'Escape') onClose();
        }}
      >
        <div className="dr-modal-head">
          <span>{title}</span>
          <button className="dr-icon-btn" onClick={onClose} title={t('common.close')}>
            <X size={15} />
          </button>
        </div>
        <label className="dr-search dr-modal-search">
          <Search size={14} />
          <input ref={input} value={q} placeholder={t('modal.search')} onChange={(e) => setQ(e.target.value)} />
        </label>
        <div className="dr-modal-list">
          {list.map((a) => {
            const already = has.has(a.id);
            const on = picked.has(a.id);
            return (
              <button
                key={a.id}
                className="dr-modal-row"
                data-on={on || undefined}
                disabled={already}
                title={already ? undefined : t('modal.rowHint')}
                onClick={(e) => e.detail < 2 && toggle(a.id)}
                onDoubleClick={() => onAdd([a.id])}
              >
                <AppIcon app={a} size={24} />
                <span className="dr-modal-name">{a.name}</span>
                {already ? <span className="dr-modal-tag">{t('modal.added')}</span> : <span className="dr-check">{on && <Check size={12} strokeWidth={3} />}</span>}
              </button>
            );
          })}
          {list.length === 0 && <div className="dr-empty">{t('modal.noMatch')}</div>}
        </div>
        <div className="dr-modal-foot">
          <span>{picked.size ? t('modal.picked', { n: picked.size }) : t('modal.footHint')}</span>
          <button className="dr-primary" disabled={picked.size === 0} onClick={() => onAdd([...picked])}>
            {t('common.add')}
          </button>
        </div>
      </div>
    </div>
  );
}
