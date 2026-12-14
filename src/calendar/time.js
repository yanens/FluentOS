// FluentOS v4.1-Polish 1 — pure helpers of the 24-hour TimePicker.

const DAY_MIN = 24 * 60;

const pad = (n) => String(n).padStart(2, '0');

/** Clamps to `[lo, hi]`; non-numbers become `lo`. */
export function clampInt(v, lo, hi) {
  const n = Number.parseInt(v, 10);
  if (!Number.isFinite(n)) return lo;
  return Math.min(hi, Math.max(lo, n));
}

/** `'H:MM'` / `'HH:MM'` / `'HHMM'` → `{ h, m }` (clamped), or `null`. */
export function parseTime(s) {
  const t = String(s ?? '').trim().replace('：', ':');
  const m = /^(\d{1,2}):?(\d{2})$/.exec(t);
  if (!m) return null;
  return { h: clampInt(m[1], 0, 23), m: clampInt(m[2], 0, 59) };
}

/** `{ h, m }` → `'HH:MM'`. */
export const formatTime = (h, m) => `${pad(clampInt(h, 0, 23))}:${pad(clampInt(m, 0, 59))}`;

/** Total minutes → `'HH:MM'`, wrapping around midnight. */
export const fromMinutes = (total) => {
  const t = ((Math.round(total) % DAY_MIN) + DAY_MIN) % DAY_MIN;
  return formatTime(Math.floor(t / 60), t % 60);
};

/**
 * Steps `value` by `dir` (±1) units of `stepMin` minutes, snapping to the
 * step grid first (09:07 +15 → 09:15, −15 → 09:00); wraps around midnight.
 */
export function stepTime(value, dir, stepMin = 15) {
  const p = parseTime(value) ?? { h: 9, m: 0 };
  const total = p.h * 60 + p.m;
  const snapped = dir > 0 ? Math.floor(total / stepMin) * stepMin + stepMin : Math.ceil(total / stepMin) * stepMin - stepMin;
  return fromMinutes(snapped);
}

const wrap = (n, size) => ((n % size) + size) % size;

/** v4.1-Polish 2: hour ±`delta`, wrapping 00..23 (the minute is kept). */
export function stepHour(value, delta) {
  const p = parseTime(value) ?? { h: 9, m: 0 };
  return formatTime(wrap(p.h + Math.trunc(delta), 24), p.m);
}

/**
 * v4.1-Polish 2: minute by `delta` steps of `step` (snapping to the step
 * grid first: 27 +5 → 30, −5 → 25), wrapping 00..59 (the hour is kept).
 */
export function stepMinute(value, delta, step = 1) {
  const p = parseTime(value) ?? { h: 9, m: 0 };
  const dir = Math.sign(delta);
  if (!dir) return formatTime(p.h, p.m);
  const n = Math.abs(Math.trunc(delta)) || 1;
  const snapped = dir > 0 ? Math.floor(p.m / step) * step + step * n : Math.ceil(p.m / step) * step - step * n;
  return formatTime(p.h, wrap(snapped, 60));
}

