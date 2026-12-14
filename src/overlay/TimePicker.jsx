import React, { useEffect, useRef, useState } from 'react';
import { Clock } from 'lucide-react';
import { clampInt, formatTime, parseTime, stepHour, stepMinute } from '../calendar/time.js';

const WHEEL_MS = 60;
const pad = (n) => String(n).padStart(2, '0');
const digitsOf = (s) => String(s ?? '').replace(/\D/g, '');

/**
 * v4.1-Polish 3: minimalist inline 24-hour time picker — just the pill
 * `[🕑 HH : MM]`, edited in place (no dropdown). A click selects the field;
 * 2 digits in HH jump to MM (3–4 digits split into HH:MM); `:` / → at the end
 * go to MM, ← at the start / Backspace on an empty MM go back; ↑/↓ step
 * (HH ±1, MM ±1, Shift ±5). The wheel works on each field only: HH ±1,
 * MM ±5 (Shift ±1), wrapping inside the field; the flyout never scrolls.
 */
export default function TimePicker({ value, disabled, onChange, t }) {
  const cur = parseTime(value) ?? { h: 9, m: 0 };
  const [hh, setHh] = useState(pad(cur.h));
  const [mm, setMm] = useState(pad(cur.m));
  const hhRef = useRef(null);
  const mmRef = useRef(null);
  // HH already committed by an auto-jump: its blur must not re-commit with a
  // stale minute (the `1427` burst).
  const skipBlur = useRef(false);
  const valueRef = useRef(value);
  valueRef.current = value;
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;

  // Drafts follow the value (wheel, arrows) — never under the caret.
  useEffect(() => {
    if (document.activeElement !== hhRef.current) setHh(pad(cur.h));
    if (document.activeElement !== mmRef.current) setMm(pad(cur.m));
  }, [cur.h, cur.m]);

  // Per-field wheel (non-passive so the flyout never scrolls underneath).
  useEffect(() => {
    if (disabled) return undefined;
    const bind = (el, part) => {
      if (!el) return () => {};
      let last = 0;
      const wheel = (e) => {
        const d = e.deltaY || e.deltaX; // Shift+wheel arrives as deltaX in Chromium
        if (Math.abs(d) < 1) return;
        e.preventDefault();
        const now = performance.now();
        if (now - last < WHEEL_MS) return;
        last = now;
        const dir = d < 0 ? 1 : -1;
        const next = part === 'h' ? stepHour(valueRef.current, dir) : stepMinute(valueRef.current, dir, e.shiftKey ? 1 : 5);
        const p = parseTime(next);
        (part === 'h' ? setHh : setMm)(pad(part === 'h' ? p.h : p.m));
        onChangeRef.current(next);
      };
      el.addEventListener('wheel', wheel, { passive: false });
      return () => el.removeEventListener('wheel', wheel);
    };
    const a = bind(hhRef.current, 'h');
    const b = bind(mmRef.current, 'm');
    return () => {
      a();
      b();
    };
  }, [disabled]);

  const set = (h, m) => onChange(formatTime(h, m));
  const focusSel = (el) => {
    el?.focus();
    el?.select();
  };

  /** Blur / Enter: the DOM value (its first 2 digits) wins; empty reverts. */
  const commit = (el) => {
    const isH = el === hhRef.current;
    if (isH && skipBlur.current) {
      skipBlur.current = false;
      return;
    }
    const v = digitsOf(el.value).slice(0, 2);
    if (!v) {
      (isH ? setHh : setMm)(pad(isH ? cur.h : cur.m));
      return;
    }
    const n = isH ? clampInt(v, 0, 23) : clampInt(v, 0, 59);
    (isH ? setHh : setMm)(pad(n));
    if (isH) set(n, cur.m);
    else set(cur.h, n);
  };

  const onHh = (e) => {
    const raw = digitsOf(e.target.value);
    const whole = raw.length >= 3 ? parseTime(raw.slice(0, 4)) : null;
    if (whole) {
      setHh(pad(whole.h));
      setMm(pad(whole.m));
      set(whole.h, whole.m);
      skipBlur.current = true;
      focusSel(mmRef.current);
      return;
    }
    setHh(raw);
    if (raw.length === 2) {
      const h = clampInt(raw, 0, 23);
      setHh(pad(h));
      set(h, cur.m);
      skipBlur.current = true;
      focusSel(mmRef.current);
    }
  };

  const onMm = (e) => {
    const raw = digitsOf(e.target.value).slice(0, 2);
    setMm(raw);
    if (raw.length === 2) set(cur.h, clampInt(raw, 0, 59));
  };

  const keyCommon = (e, part) => {
    if (e.key === 'Enter') {
      e.preventDefault(); // commits only; never submits the half-typed form
      commit(e.currentTarget);
      return true;
    }
    if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
      e.preventDefault();
      const el = e.currentTarget;
      const dir = e.key === 'ArrowUp' ? 1 : -1;
      const next = part === 'h' ? stepHour(value, dir) : stepMinute(value, dir, e.shiftKey ? 5 : 1);
      const p = parseTime(next);
      (part === 'h' ? setHh : setMm)(pad(part === 'h' ? p.h : p.m));
      onChange(next);
      requestAnimationFrame(() => el.select());
      return true;
    }
    return false;
  };

  const hhKey = (e) => {
    if (keyCommon(e, 'h')) return;
    const el = e.currentTarget;
    const atEnd = el.selectionStart === el.value.length && el.selectionEnd === el.value.length;
    if (e.key === ':' || e.key === '：' || (e.key === 'ArrowRight' && atEnd)) {
      e.preventDefault();
      commit(el);
      focusSel(mmRef.current);
    }
  };

  const mmKey = (e) => {
    if (keyCommon(e, 'm')) return;
    const el = e.currentTarget;
    const atStart = el.selectionStart === 0 && el.selectionEnd === 0;
    if ((e.key === 'Backspace' && el.value === '') || (e.key === 'ArrowLeft' && atStart)) {
      e.preventDefault();
      focusSel(hhRef.current);
    }
  };

  const seg = (part) => ({
    className: 'tp-seg',
    inputMode: 'numeric',
    maxLength: part === 'h' ? 4 : 2,
    disabled,
    'aria-label': t(part === 'h' ? 'cal.tpHour' : 'cal.tpMinute'),
    placeholder: '--',
    onFocus: (e) => {
      if (part === 'h') skipBlur.current = false;
      e.target.select();
    },
    onMouseUp: (e) => e.preventDefault(), // keep the select-all from focus
    onBlur: (e) => commit(e.currentTarget),
  });

  return (
    <div className="tp-field" data-disabled={disabled || undefined} title={t('cal.tpHint')}>
      <Clock size={13} className="tp-clock" />
      <input {...seg('h')} ref={hhRef} value={disabled ? '' : hh} onChange={onHh} onKeyDown={hhKey} />
      <span className="tp-colon">:</span>
      <input {...seg('m')} ref={mmRef} value={disabled ? '' : mm} onChange={onMm} onKeyDown={mmKey} />
    </div>
  );
}
