import React, { useEffect, useRef } from 'react';
import { Lock, Moon, Power, RotateCcw, Settings } from 'lucide-react';
import { useT } from './useDrawerState.js';

const POWER_ITEMS = [
  { id: 'lock', Icon: Lock },
  { id: 'sleep', Icon: Moon },
  { id: 'restart', Icon: RotateCcw, confirmKey: 'power.confirmRestart' },
  { id: 'shutdown', Icon: Power, confirmKey: 'power.confirmShutdown' },
];

/**
 * v4-Step 2: the drawer's 36 px footer — Windows Settings (left) and the
 * power popover (right). Restart / Shut down need a second click (`confirm`).
 * `power`: null (closed) | { confirm: null | 'restart' | 'shutdown' }.
 */
export default function DrawerFooter({ power, setPower, onPowerItem, onWinSettings }) {
  const t = useT();
  const popRef = useRef(null);
  const btnRef = useRef(null);

  // Outside click closes the popover (Esc is handled by the drawer's key handler).
  useEffect(() => {
    if (!power) return undefined;
    const down = (e) => {
      if (popRef.current?.contains(e.target) || btnRef.current?.contains(e.target)) return;
      setPower(null);
    };
    window.addEventListener('pointerdown', down, true);
    return () => window.removeEventListener('pointerdown', down, true);
  }, [power, setPower]);

  return (
    <footer className="dr-foot">
      <button className="dr-foot-btn" onClick={onWinSettings} title={t('foot.winSettings')}>
        <Settings size={14} />
        <span>{t('foot.winSettings')}</span>
      </button>
      <button
        ref={btnRef}
        className="dr-foot-btn dr-foot-power"
        data-on={power ? true : undefined}
        aria-haspopup="menu"
        aria-expanded={!!power}
        title={t('foot.power')}
        aria-label={t('foot.power')}
        onClick={() => setPower(power ? null : { confirm: null })}
      >
        <Power size={15} />
      </button>
      {power && (
        <div ref={popRef} className="dr-power" role="menu">
          {POWER_ITEMS.map(({ id, Icon, confirmKey }) => {
            const armed = power.confirm === id;
            return (
              <button key={id} role="menuitem" className="dr-power-item" data-danger={armed || undefined} onClick={() => onPowerItem(id)}>
                <Icon size={14} />
                <span>{armed ? t(confirmKey) : t(`power.${id}`)}</span>
              </button>
            );
          })}
        </div>
      )}
    </footer>
  );
}
