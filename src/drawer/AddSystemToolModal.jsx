import React, { useEffect, useRef, useState } from 'react';
import { FolderOpen, X } from 'lucide-react';
import { parseAliases } from './drawerLogic.js';
import { call, useT } from './useDrawerState.js';

/** `C:\Tools\procexp64.exe` → `procexp64` (Browse fills an empty name). */
const stemOf = (path) => (path.split(/[\\/]/).pop() || '').replace(/\.[^.]*$/, '');

/**
 * Add / Edit System Tool: same fixed-height scrim + modal geometry as
 * AddAppsModal (scrollable body, footer pinned — never clipped).
 * `tool`: the custom tool to edit (`{ id, name, target, args, keywords }`) or null.
 * `subgroupId`: preselected sub-group ('' = 未分组).
 */
export default function AddSystemToolModal({ tool, groups, subgroupId = '', onSave, onClose }) {
  const t = useT();
  const editing = !!tool;
  const [name, setName] = useState(tool?.name ?? '');
  const [target, setTarget] = useState(tool?.target ?? '');
  const [args, setArgs] = useState(tool?.args ?? '');
  const [aliases, setAliases] = useState((tool?.keywords ?? []).join(', '));
  const [group, setGroup] = useState(subgroupId ?? '');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const first = useRef(null);
  useEffect(() => first.current?.focus(), []);

  const browse = async () => {
    const r = await call('pick_system_tool_file');
    if (!r.ok || !r.value) return;
    setTarget(r.value);
    if (!name.trim()) setName(stemOf(r.value));
    setError('');
  };
  const save = async () => {
    if (!name.trim() || !target.trim()) {
      setError(t('sys.required'));
      return;
    }
    setBusy(true);
    const ok = await onSave({ id: tool?.id ?? null, name: name.trim(), target: target.trim(), args: args.trim(), keywords: parseAliases(aliases), subgroupId: group });
    setBusy(false);
    if (ok) onClose();
  };
  const title = t(editing ? 'sys.editTitle' : 'sys.addTitle');
  const field = (id, label, input) => (
    <label className="dr-form-row" htmlFor={id}>
      <span className="dr-form-label">{label}</span>
      {input}
    </label>
  );

  return (
    <div className="dr-modal-scrim" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div
        className="dr-modal dr-tool-modal"
        role="dialog"
        aria-label={title}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === 'Escape') onClose();
          if (e.key === 'Enter' && e.target.tagName === 'INPUT') save();
        }}
      >
        <div className="dr-modal-head">
          <span>{title}</span>
          <button className="dr-icon-btn" onClick={onClose} title={t('common.close')}>
            <X size={15} />
          </button>
        </div>
        <div className="dr-modal-body">
          {field('st-name', t('sys.name'), <input id="st-name" ref={first} className="dr-input" value={name} maxLength={64} placeholder={t('sys.namePh')} spellCheck={false} onChange={(e) => setName(e.target.value)} />)}
          {field(
            'st-target',
            t('sys.target'),
            <span className="dr-form-inline">
              <input id="st-target" className="dr-input" value={target} placeholder={t('sys.targetPh')} spellCheck={false} onChange={(e) => setTarget(e.target.value)} />
              <button type="button" className="dr-btn" onClick={browse}>
                <FolderOpen size={13} /> {t('common.browse')}
              </button>
            </span>,
          )}
          {field('st-args', t('sys.args'), <input id="st-args" className="dr-input" value={args} placeholder={t('sys.argsPh')} spellCheck={false} onChange={(e) => setArgs(e.target.value)} />)}
          {field('st-alias', t('sys.aliases'), <input id="st-alias" className="dr-input" value={aliases} placeholder={t('sys.aliasesPh')} spellCheck={false} onChange={(e) => setAliases(e.target.value)} />)}
          {field(
            'st-group',
            t('sys.group'),
            <select id="st-group" className="dr-input dr-select" value={group} onChange={(e) => setGroup(e.target.value)}>
              <option value="">{t('sg.ungrouped')}</option>
              {groups.map((g) => (
                <option key={g.id} value={g.id}>
                  {g.name}
                </option>
              ))}
            </select>,
          )}
          {error && (
            <div className="dr-form-error" role="alert">
              {error}
            </div>
          )}
        </div>
        <div className="dr-modal-foot">
          <button className="dr-btn" onClick={onClose}>
            {t('common.cancel')}
          </button>
          <button className="dr-primary" disabled={busy} onClick={save}>
            {t(editing ? 'common.save' : 'common.add')}
          </button>
        </div>
      </div>
    </div>
  );
}
