import React, { useEffect, useRef, useState } from 'react';
import { Plus } from 'lucide-react';
import { monogram } from './drawerLogic.js';
import { usePointerReorder, useT } from './useDrawerState.js';

export function AppIcon({ app, size = 48 }) {
  const [broken, setBroken] = useState(false);
  useEffect(() => setBroken(false), [app.icon]);
  if (app.icon && !broken) {
    return <img className="dr-icon" src={app.icon} alt="" width={size} height={size} draggable={false} onError={() => setBroken(true)} />;
  }
  // Stable hue per app while the real icon is still being extracted.
  let x = 0;
  for (const ch of app.id) x = (Math.imul(x, 31) + ch.charCodeAt(0)) | 0;
  const h = (Math.imul(x, 2654435761) >>> 0) % 360;
  return (
    <span className="dr-icon dr-icon-mono" style={{ width: size, height: size, '--mono-h': h }}>
      {monogram(app.name)}
    </span>
  );
}

/**
 * App tiles (48px icons). Click / Enter: switch to the running window or
 * launch; Shift+Enter or middle-click: new instance. Tiles reorder by drag
 * when `reorderable`; the trailing "+ 添加应用" tile opens the picker.
 */
export default function AppGrid({ apps, cols, focus, setFocus, reorderable, onReorder, onLaunch, onContextMenu, onAdd, addLabel, emptyText }) {
  const t = useT();
  const refs = useRef([]);
  const { drag, onPointerDown, wasDrag } = usePointerReorder(onReorder, { enabled: reorderable });

  useEffect(() => {
    if (focus >= 0) refs.current[focus]?.focus({ preventScroll: false });
  }, [focus, apps]);

  return (
    <div className="dr-grid" style={{ gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))` }} role="grid">
      {apps.map((a, i) => (
        <button
          key={a.id}
          ref={(el) => (refs.current[i] = el)}
          className="dr-tile"
          role="gridcell"
          title={a.running ? t('tile.running', { name: a.name }) : a.name}
          tabIndex={focus === i || (focus < 0 && i === 0) ? 0 : -1}
          data-reorder-index={i}
          data-dragging={drag?.from === i || undefined}
          data-drop={drag && drag.over === i && drag.from !== i ? (drag.over > drag.from ? 'after' : 'before') : undefined}
          onPointerDown={(e) => onPointerDown(e, i)}
          onFocus={() => setFocus(i)}
          onClick={(e) => !wasDrag() && onLaunch(a, { newInstance: e.shiftKey })}
          onAuxClick={(e) => e.button === 1 && onLaunch(a, { newInstance: true })}
          onContextMenu={(e) => {
            e.preventDefault();
            setFocus(i);
            onContextMenu(e, a);
          }}
        >
          <span className="dr-tile-icon">
            <AppIcon app={a} />
            {a.running && <span className="dr-running" aria-label={t('tile.runningAria')} />}
          </span>
          <span className="dr-tile-name">{a.name}</span>
        </button>
      ))}
      {onAdd && (
        <button className="dr-tile dr-tile-add" onClick={onAdd} tabIndex={-1}>
          <span className="dr-tile-icon">
            <span className="dr-icon dr-icon-add">
              <Plus size={22} strokeWidth={1.8} />
            </span>
          </span>
          <span className="dr-tile-name">{addLabel || t('tile.addApp')}</span>
        </button>
      )}
      {apps.length === 0 && emptyText && <div className="dr-empty">{emptyText}</div>}
    </div>
  );
}
