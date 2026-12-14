import React, { useEffect, useRef, useState } from 'react';
import {
  BookOpen, Box, Briefcase, Camera, Code, Cpu, Database, FileText, Film, Folder, FolderOpen, Gamepad2, Globe, Heart, LayoutGrid,
  MessageCircle, Music, Palette, Plus, SlidersHorizontal, Star, Terminal, Wrench, Zap,
} from 'lucide-react';
import { CATEGORY_ICONS, railEntries } from './drawerLogic.js';
import { usePointerReorder, useT } from './useDrawerState.js';

export const ICONS = {
  star: Star, 'layout-grid': LayoutGrid, folder: Folder, code: Code, 'gamepad-2': Gamepad2, palette: Palette,
  'message-circle': MessageCircle, wrench: Wrench, briefcase: Briefcase, globe: Globe, music: Music, film: Film,
  camera: Camera, 'book-open': BookOpen, terminal: Terminal, database: Database, cpu: Cpu, heart: Heart, zap: Zap, box: Box,
  'sliders-horizontal': SlidersHorizontal, 'folder-open': FolderOpen, 'file-text': FileText,
};
export const CatIcon = ({ name, size = 15 }) => {
  const I = ICONS[name] || Folder;
  return <I size={size} strokeWidth={1.9} />;
};

function IconPicker({ value, onPick }) {
  const t = useT();
  return (
    <div className="dr-icon-picker" role="listbox" aria-label={t('rail.iconAria')}>
      {CATEGORY_ICONS.map((k) => (
        <button key={k} className="dr-icon-opt" data-on={k === value || undefined} title={k} onClick={() => onPick(k)}>
          <CatIcon name={k} size={15} />
        </button>
      ))}
    </div>
  );
}

/** Inline name editor (new category / rename). Enter commits, Esc cancels. */
function NameEditor({ initial, icon: initialIcon, onDone, onCancel }) {
  const t = useT();
  const [name, setName] = useState(initial);
  const [icon, setIcon] = useState(initialIcon);
  const ref = useRef(null);
  useEffect(() => {
    ref.current?.focus();
    ref.current?.select();
  }, []);
  const commit = () => (name.trim() ? onDone(name.trim(), icon) : onCancel());
  return (
    <div className="dr-cat-editor" onPointerDown={(e) => e.stopPropagation()}>
      <div className="dr-cat-editor-row">
        <CatIcon name={icon} />
        <input
          ref={ref}
          value={name}
          maxLength={24}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === 'Enter') commit();
            if (e.key === 'Escape') onCancel();
          }}
        />
      </div>
      <IconPicker value={icon} onPick={setIcon} />
      <div className="dr-cat-editor-actions">
        <button onClick={onCancel}>{t('common.cancel')}</button>
        <button className="dr-primary" onClick={commit}>
          {t('common.ok')}
        </button>
      </div>
    </div>
  );
}

/**
 * Category rail in three sections — 快速访问 (★ 常用, 常用文件夹, 常用文件),
 * 应用分类 (user categories: drag to reorder, right-click to rename / change
 * icon / delete, + 新建分类) and 系统 (系统工具, 全部应用). `editing` is 'new'
 * or the id of the category being renamed.
 */
export default function CategoryRail({ apps, config, resources, active, onSelect, editConfig, onContextMenu, editing, setEditing }) {
  const t = useT();
  const entries = railEntries(apps, config, t, resources);
  const { drag, onPointerDown, wasDrag } = usePointerReorder((from, to) => editConfig('reorder_categories', { from, to }), { axis: 'y' });
  const quick = entries.filter((e) => e.section === 'quick');
  const user = entries.filter((e) => e.section === 'cats');
  const system = entries.filter((e) => e.section === 'system');

  const item = (e, extra = {}) => (
    <button
      key={e.id}
      className="dr-cat"
      data-active={active === e.id || undefined}
      title={e.name}
      onClick={() => !wasDrag() && onSelect(e.id)}
      onContextMenu={(ev) => {
        ev.preventDefault();
        if (!e.fixed) onContextMenu(ev, e);
      }}
      {...extra}
    >
      <CatIcon name={e.icon} />
      <span className="dr-cat-name">{e.name}</span>
      <span className="dr-cat-count">{e.count || ''}</span>
    </button>
  );
  const heading = (key) => <div className="dr-rail-head">{t(key)}</div>;

  return (
    <nav className="dr-rail" aria-label={t('rail.aria')}>
      {heading('rail.quick')}
      {quick.map((e) => item(e))}
      {heading('rail.categories')}
      <div className="dr-rail-user">
        {user.map((e, i) =>
          editing === e.id ? (
            <NameEditor
              key={e.id}
              initial={e.name}
              icon={e.icon}
              onCancel={() => setEditing(null)}
              onDone={(name, icon) => {
                setEditing(null);
                editConfig('update_category', { id: e.id, name, icon });
              }}
            />
          ) : (
            item(e, {
              'data-reorder-index': i,
              'data-dragging': drag?.from === i || undefined,
              'data-drop': drag && drag.over === i && drag.from !== i ? (drag.over > drag.from ? 'after' : 'before') : undefined,
              onPointerDown: (ev) => onPointerDown(ev, i),
            })
          ),
        )}
      </div>
      {editing === 'new' ? (
        <NameEditor
          initial=""
          icon="folder"
          onCancel={() => setEditing(null)}
          onDone={async (name, icon) => {
            setEditing(null);
            const r = await editConfig('create_category', { name, icon });
            const created = r.ok ? r.value?.categories?.at(-1) : null;
            if (created) onSelect(created.id);
          }}
        />
      ) : (
        <button className="dr-cat dr-cat-new" onClick={() => setEditing('new')}>
          <Plus size={15} strokeWidth={2} />
          <span className="dr-cat-name">{t('rail.newCat')}</span>
        </button>
      )}
      <div className="dr-rail-spacer" />
      {heading('rail.system')}
      {system.map((e) => item(e))}
    </nav>
  );
}
