import React, { useCallback, useEffect, useState } from 'react';
import { FilePlus2, FolderPlus, Music2, Trash2, TriangleAlert, Video, X } from 'lucide-react';
import { usePointerReorder } from '../drawer/useDrawerState.js';
import { cleanTitle, formatTime } from './playerLogic.js';

/**
 * Queue panel under the card: + Files · + Folder · Clear (two-step), then the
 * track list. Removing / clearing only drops references, never files.
 */
export default function PlaylistDrawer({ t, tracks, currentId, playing, onPlay, onRemove, onClear, onReorder, onPickFiles, onPickFolder }) {
  const [confirm, setConfirm] = useState(false);
  useEffect(() => {
    if (!confirm) return undefined;
    const id = setTimeout(() => setConfirm(false), 3000);
    return () => clearTimeout(id);
  }, [confirm]);

  const move = useCallback(
    (from, to) => {
      const ids = tracks.map((x) => x.id);
      const [id] = ids.splice(from, 1);
      ids.splice(to, 0, id);
      onReorder(ids);
    },
    [tracks, onReorder],
  );
  const { drag, onPointerDown, wasDrag } = usePointerReorder(move, { axis: 'y' });

  return (
    <div className="pl-list" role="region" aria-label={t('pl.queue')}>
      <div className="pl-list-bar">
        <span className="pl-list-title">
          {t('pl.queue')} <em>{t('pl.queueN', { n: tracks.length })}</em>
        </span>
        <button className="pl-chip" onClick={onPickFiles} title={t('pl.addFiles')}>
          <FilePlus2 size={13} /> {t('pl.files')}
        </button>
        <button className="pl-chip" onClick={onPickFolder} title={t('pl.addFolder')}>
          <FolderPlus size={13} /> {t('pl.folder')}
        </button>
        <button
          className="pl-chip"
          data-danger={confirm || undefined}
          disabled={!tracks.length}
          onClick={() => {
            if (confirm) {
              setConfirm(false);
              onClear();
            } else setConfirm(true);
          }}
        >
          <Trash2 size={13} /> {t(confirm ? 'pl.confirmClear' : 'pl.clear')}
        </button>
      </div>
      {tracks.length === 0 ? (
        <div className="pl-list-empty">{t('pl.queueEmpty')}</div>
      ) : (
        <ol className="pl-rows">
          {tracks.map((tr, i) => {
            const on = tr.id === currentId;
            const Icon = tr.missing ? TriangleAlert : tr.mediaKind === 'video' ? Video : Music2;
            return (
              <li
                key={tr.id}
                className="pl-row"
                data-reorder-index={i}
                data-on={on || undefined}
                data-playing={(on && playing) || undefined}
                data-missing={tr.missing || undefined}
                data-drag={drag?.from === i || undefined}
                data-over={(drag && drag.over === i && drag.from !== i) || undefined}
                title={tr.missing ? t('pl.missing') : tr.title}
                onPointerDown={(e) => onPointerDown(e, i)}
                onClick={() => !wasDrag() && !tr.missing && onPlay(tr.id)}
              >
                <span className="pl-row-icon">
                  <Icon size={13} />
                </span>
                <span className="pl-row-title">{cleanTitle(tr.title)}</span>
                <span className="pl-row-dur">{tr.missing ? t('pl.missing') : tr.durationSec ? formatTime(tr.durationSec) : '--:--'}</span>
                <button
                  className="pl-row-x"
                  aria-label={t('pl.remove')}
                  title={t('pl.remove')}
                  onPointerDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation();
                    onRemove(tr.id);
                  }}
                >
                  <X size={12} />
                </button>
              </li>
            );
          })}
        </ol>
      )}
    </div>
  );
}
