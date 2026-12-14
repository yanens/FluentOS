import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Bell, Check, ChevronLeft, ChevronRight, Globe, PenLine, Plus, Timer, Trash2 } from 'lucide-react';
import { createTranslator } from '../i18n/index.js';
import {
  buildMonthGrid,
  dayTitle,
  EVENT_COLORS,
  holidaysForDate,
  monthTitle,
  normalizeRegions,
  regionsBadge,
  regionTag,
  sortEvents,
  SUPPORTED_REGIONS,
  todayStr,
  weekdayLabels,
} from '../calendar/holidays.js';
import TimePicker from './TimePicker.jsx';

/** Next full hour (`HH:00`, capped 23:00) for a new event today, else 09:00. */
function defaultTime(selected) {
  if (selected !== todayStr()) return '09:00';
  return `${String(Math.min(23, new Date().getHours() + 1)).padStart(2, '0')}:00`;
}

const WHEEL_STEP_MS = 220;

/**
 * v4.1 phone-style calendar flyout (inside the `context-overlay` WebView,
 * `OverlayMode::Calendar`). Lunar / solar-term / festival sub-labels, 休 / 班
 * badges, offline events (`calendar_*` commands) and the Win+N bridge.
 */
export default function CalendarFlyout({ payload, call }) {
  const t = useMemo(() => createTranslator(payload.lang), [payload.lang]);
  const lang = t.lang;
  const today = todayStr();
  const [events, setEvents] = useState(payload.events ?? []);
  const [view, setView] = useState(() => ({ y: Number(today.slice(0, 4)), m: Number(today.slice(5, 7)) }));
  const [selected, setSelected] = useState(today);
  const [form, setForm] = useState(null);
  const [error, setError] = useState('');
  const [regions, setRegions] = useState(() => normalizeRegions(payload.holidayRegions));
  const [regionPop, setRegionPop] = useState(false);
  const lastWheel = useRef(0);
  const regionRef = useRef(null);
  const overrides = payload.holidayOverrides ?? {};
  const regionKey = (payload.holidayRegions ?? ['CN']).join(',');

  // Settings changed the regions while open (`calendar-regions`).
  useEffect(() => setRegions(normalizeRegions(payload.holidayRegions)), [regionKey]); // eslint-disable-line react-hooks/exhaustive-deps

  // A new open (token): back to today, fresh data, no form.
  useEffect(() => {
    const now = todayStr();
    setEvents(payload.events ?? []);
    setView({ y: Number(now.slice(0, 4)), m: Number(now.slice(5, 7)) });
    setSelected(now);
    setForm(null);
    setError('');
    setRegionPop(false);
  }, [payload.token]); // eslint-disable-line react-hooks/exhaustive-deps

  const grid = useMemo(() => buildMonthGrid(view.y, view.m, events, overrides, lang, today, regions), [view, events, overrides, lang, today, regions]);
  // Read-only all-day holiday cards (never counted as to-dos).
  const dayHolidays = useMemo(() => holidaysForDate(selected, regions, overrides, lang), [selected, regions, overrides, lang]);
  const dayEvents = useMemo(() => sortEvents(events.filter((e) => e.date === selected)), [events, selected]);
  const todayLeft = useMemo(() => events.filter((e) => e.date === today && !e.done).length, [events, today]);

  const shiftMonth = useCallback((delta) => {
    setView(({ y, m }) => {
      const i = y * 12 + (m - 1) + delta;
      const ny = Math.floor(i / 12);
      if (ny < 1901 || ny > 2100) return { y, m };
      return { y: ny, m: (i % 12) + 1 };
    });
  }, []);

  const goToday = () => {
    setView({ y: Number(today.slice(0, 4)), m: Number(today.slice(5, 7)) });
    setSelected(today);
  };

  const onWheel = (e) => {
    if (form || Math.abs(e.deltaY) < 1) return;
    const now = performance.now();
    if (now - lastWheel.current < WHEEL_STEP_MS) return;
    lastWheel.current = now;
    shiftMonth(e.deltaY > 0 ? 1 : -1);
  };

  const pick = (c) => {
    setSelected(c.dateStr);
    if (!c.inMonth) setView({ y: c.year, m: c.month });
  };

  // Esc peels one layer: time picker → region popover → form; only then
  // does ContextOverlay's own Esc dismiss the flyout.
  useEffect(() => {
    const key = (e) => {
      if (e.key !== 'Escape' || !(regionPop || form)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (regionPop) setRegionPop(false);
      else {
        setForm(null);
        setError('');
      }
    };
    window.addEventListener('keydown', key, true);
    return () => window.removeEventListener('keydown', key, true);
  }, [form, regionPop]);

  // A press outside the region popover closes it.
  useEffect(() => {
    if (!regionPop) return undefined;
    const down = (e) => {
      if (!regionRef.current?.contains(e.target)) setRegionPop(false);
    };
    window.addEventListener('pointerdown', down, true);
    return () => window.removeEventListener('pointerdown', down, true);
  }, [regionPop]);

  const toggleRegion = (r) => {
    const next = normalizeRegions(regions.includes(r) ? regions.filter((x) => x !== r) : [...regions, r]);
    setRegions(next);
    call('set_calendar_holiday_regions', { regions: next });
  };

  const apply = (r) => {
    if (r.ok && Array.isArray(r.value)) {
      setEvents(r.value);
      setError('');
      return true;
    }
    if (!r.ok) setError(r.error);
    return false;
  };

  const closeForm = () => setForm(null);
  const openAdd = () => setForm({ id: '', title: '', allDay: false, time: defaultTime(selected), color: 'blue', note: '', done: false, createdMs: 0 });
  const openEdit = (ev) => setForm({ ...ev, time: ev.time ?? defaultTime(selected), note: ev.note ?? '' });

  const save = async (e) => {
    e.preventDefault();
    if (!form.title.trim()) return;
    const event = { ...form, date: form.date ?? selected, title: form.title.trim(), time: form.allDay ? null : form.time || null };
    if (apply(await call('calendar_upsert_event', { event }))) closeForm();
  };
  const toggle = async (ev) => apply(await call('calendar_toggle_event', { id: ev.id, done: !ev.done }));
  const remove = async (ev) => {
    if (form?.id === ev.id) closeForm();
    apply(await call('calendar_delete_event', { id: ev.id }));
  };

  return (
    <div className="cal" data-lang={lang} data-enter={payload.enterFrom ?? 'bottom'} aria-label={t('cal.aria')}>
      <header className="cal-head">
        <button className="cal-icon-btn" onClick={() => shiftMonth(-1)} aria-label={t('cal.prev')} title={t('cal.prev')}>
          <ChevronLeft size={16} />
        </button>
        <div className="cal-title">{monthTitle(view.y, view.m, lang)}</div>
        <button className="cal-icon-btn" onClick={() => shiftMonth(1)} aria-label={t('cal.next')} title={t('cal.next')}>
          <ChevronRight size={16} />
        </button>
        <button className="cal-today-btn" onClick={goToday} disabled={view.y === Number(today.slice(0, 4)) && view.m === Number(today.slice(5, 7)) && selected === today}>
          {t('cal.today')}
        </button>
        <div className="cal-region" ref={regionRef}>
          <button
            className="cal-region-btn"
            aria-haspopup="dialog"
            aria-expanded={regionPop}
            aria-label={t('cal.regions')}
            title={t('cal.regions')}
            data-off={regions.length === 0 || undefined}
            onClick={() => setRegionPop((v) => !v)}
          >
            <Globe size={13} />
            <span>{regionsBadge(regions, lang)}</span>
          </button>
          {regionPop && (
            <div className="cal-region-pop" role="dialog" aria-label={t('cal.regions')}>
              <div className="cal-region-title">{t('cal.regions')}</div>
              {SUPPORTED_REGIONS.map((r) => (
                <label key={r} className="cal-region-opt">
                  <input type="checkbox" checked={regions.includes(r)} onChange={() => toggleRegion(r)} />
                  <i className="cal-hol-tag" data-region={r}>
                    {regionTag(r, lang)}
                  </i>
                  {t(`cal.region.${r}`)}
                </label>
              ))}
            </div>
          )}
        </div>
      </header>

      <div className="cal-grid-wrap" onWheel={onWheel}>
        <div className="cal-week">
          {weekdayLabels(lang).map((w, i) => (
            <span key={w} data-weekend={i >= 5 || undefined}>
              {w}
            </span>
          ))}
        </div>
        <div className="cal-grid" role="grid">
          {grid.map((c) => (
            <button
              key={c.dateStr}
              role="gridcell"
              className="cal-cell"
              data-out={!c.inMonth || undefined}
              data-today={c.isToday || undefined}
              data-selected={c.dateStr === selected || undefined}
              data-weekend={c.isWeekend || undefined}
              data-sub={c.subKind}
              aria-selected={c.dateStr === selected}
              aria-label={c.dateStr}
              onClick={() => pick(c)}
            >
              {c.badge && (
                <i className="cal-badge" data-kind={c.badge} title={c.badge === 'off' ? t('cal.offTip') : t('cal.workTip')}>
                  {c.badge === 'off' ? t('cal.off') : t('cal.work')}
                </i>
              )}
              <span className="cal-num">{c.day}</span>
              <span className="cal-sub">{c.subLabel}</span>
              <span className="cal-dots">
                {c.eventColors.map((col, i) => (
                  <i key={i} data-color={col} />
                ))}
              </span>
            </button>
          ))}
        </div>
      </div>

      <section className="cal-day">
        <div className="cal-day-head">
          <span className="cal-day-title">{dayTitle(selected, lang)}</span>
          {!form && (
            <button className="cal-add" onClick={openAdd}>
              <Plus size={13} />
              {t('cal.add')}
            </button>
          )}
        </div>

        {form && (
          <form className="cal-form" onSubmit={save}>
            <input
              className="cal-input"
              autoFocus
              maxLength={120}
              placeholder={t('cal.titlePh')}
              value={form.title}
              onChange={(e) => setForm({ ...form, title: e.target.value })}
            />
            <div className="cal-form-row">
              <label className="cal-check">
                <input type="checkbox" checked={form.allDay} onChange={(e) => setForm({ ...form, allDay: e.target.checked })} />
                {t('cal.allDay')}
              </label>
              <TimePicker value={form.time} disabled={form.allDay} onChange={(time) => setForm((f) => (f ? { ...f, time } : f))} t={t} />
              <div className="cal-colors" role="radiogroup" aria-label={t('cal.color')}>
                {EVENT_COLORS.map((c) => (
                  <button
                    type="button"
                    key={c}
                    role="radio"
                    aria-checked={form.color === c}
                    aria-label={t(`cal.c.${c}`)}
                    title={t(`cal.c.${c}`)}
                    data-color={c}
                    data-on={form.color === c || undefined}
                    onClick={() => setForm({ ...form, color: c })}
                  />
                ))}
              </div>
            </div>
            <input className="cal-input cal-note" maxLength={300} placeholder={t('cal.notePh')} value={form.note} onChange={(e) => setForm({ ...form, note: e.target.value })} />
            {error && <div className="cal-error">{error}</div>}
            <div className="cal-form-actions">
              <button type="button" className="cal-btn" onClick={closeForm}>
                {t('cal.cancel')}
              </button>
              <button type="submit" className="cal-btn" data-primary disabled={!form.title.trim()}>
                {t('cal.save')}
              </button>
            </div>
          </form>
        )}

        <div className="cal-list">
          {dayHolidays.map((h) => (
            <div key={h.id} className="cal-hol" data-kind={h.kind} data-region={h.region} title={t('cal.holidayTip')}>
              <i className="cal-hol-tag" data-region={h.region}>
                {regionTag(h.region, lang)}
              </i>
              <span className="cal-ev-time">{t('cal.allDay')}</span>
              <span className="cal-ev-text">
                <span className="cal-ev-title">{h.title}</span>
                {h.subtitle && <span className="cal-ev-note">{h.subtitle}</span>}
              </span>
            </div>
          ))}
          {dayHolidays.length === 0 && dayEvents.length === 0 && !form && <div className="cal-empty">{t('cal.empty')}</div>}
          {dayEvents.map((ev) => (
            <div key={ev.id} className="cal-ev" data-color={ev.color} data-done={ev.done || undefined}>
              <button className="cal-ev-check" role="checkbox" aria-checked={!!ev.done} aria-label={ev.done ? t('cal.undone') : t('cal.done')} onClick={() => toggle(ev)}>
                {ev.done && <Check size={10} strokeWidth={3} />}
              </button>
              <span className="cal-ev-time">{ev.allDay || !ev.time ? t('cal.allDay') : ev.time}</span>
              <span className="cal-ev-text">
                <span className="cal-ev-title">{ev.title}</span>
                {ev.note && <span className="cal-ev-note">{ev.note}</span>}
              </span>
              <span className="cal-ev-actions">
                <button className="cal-icon-btn" onClick={() => openEdit(ev)} aria-label={t('cal.edit')} title={t('cal.edit')}>
                  <PenLine size={13} />
                </button>
                <button className="cal-icon-btn" data-danger onClick={() => remove(ev)} aria-label={t('cal.delete')} title={t('cal.delete')}>
                  <Trash2 size={13} />
                </button>
              </span>
            </div>
          ))}
        </div>
      </section>

      <footer className="cal-foot">
        <span className="cal-foot-count">{todayLeft === 0 ? t('cal.todayNone') : todayLeft === 1 ? t('cal.todayOne') : t('cal.todayN', { n: todayLeft })}</span>
        <div className="cal-foot-actions">
          <button className="cal-foot-btn" title={t('cal.focusTip')} onClick={() => call('open_focus_sessions')}>
            <Timer size={13} />
            {t('cal.focus')}
          </button>
          <button className="cal-foot-btn cal-notify" title={t('cal.notifyTip')} onClick={() => call('open_notification_center')}>
            <Bell size={13} />
            {t('cal.notify')}
            <kbd>Win+N</kbd>
          </button>
        </div>
      </footer>
    </div>
  );
}
