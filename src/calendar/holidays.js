// FluentOS v4.1 — China statutory holidays (休 / 班) 2025–2027, user
// overrides (`holidays.json`) and the pure month grid of the calendar flyout.
// v4.1-Polish 1: named ranges, Japanese holidays (jpHolidays.js) and the
// multi-region aggregator (`holidaysForDate`, `regions` = ['CN', 'JP'] subset).
//
// Sources: 国务院办公厅关于 2025 / 2026 / 2027 年部分节假日安排的通知
// (国办发明电〔2024〕12号, 〔2025〕7号, 〔2026〕10号; gov.cn).

import { dateStr, festival, solarTerms, toLunar, TERMS_EN, TERMS_ZH } from './lunar.js';
import { jpHoliday } from './jpHolidays.js';

/** The holidays the State Council schedules (names of the ranges). */
const CN_HOLIDAYS = {
  newYear: { zh: '元旦', en: "New Year's Day" },
  spring: { zh: '春节', en: 'Spring Festival' },
  qingming: { zh: '清明节', en: 'Qingming Festival' },
  labour: { zh: '劳动节', en: 'Labour Day' },
  dragon: { zh: '端午节', en: 'Dragon Boat Festival' },
  midAutumn: { zh: '中秋节', en: 'Mid-Autumn Festival' },
  national: { zh: '国庆节', en: 'National Day' },
  nationalMid: { zh: '国庆中秋', en: 'National Day & Mid-Autumn' },
};

/** `[from, to, holiday]` inclusive ranges of days off, plus `[day, holiday]` make-up workdays. */
const SCHEDULE = {
  2025: {
    off: [['01-01', '01-01', 'newYear'], ['01-28', '02-04', 'spring'], ['04-04', '04-06', 'qingming'], ['05-01', '05-05', 'labour'], ['05-31', '06-02', 'dragon'], ['10-01', '10-08', 'nationalMid']],
    work: [['01-26', 'spring'], ['02-08', 'spring'], ['04-27', 'labour'], ['09-28', 'nationalMid'], ['10-11', 'nationalMid']],
  },
  2026: {
    off: [['01-01', '01-03', 'newYear'], ['02-15', '02-23', 'spring'], ['04-04', '04-06', 'qingming'], ['05-01', '05-05', 'labour'], ['06-19', '06-21', 'dragon'], ['09-25', '09-27', 'midAutumn'], ['10-01', '10-07', 'national']],
    work: [['01-04', 'newYear'], ['02-14', 'spring'], ['02-28', 'spring'], ['05-09', 'labour'], ['09-20', 'national'], ['10-10', 'national']],
  },
  2027: {
    off: [['01-01', '01-03', 'newYear'], ['02-05', '02-13', 'spring'], ['04-03', '04-05', 'qingming'], ['05-01', '05-05', 'labour'], ['06-09', '06-09', 'dragon'], ['09-15', '09-15', 'midAutumn'], ['10-01', '10-07', 'national']],
    work: [['01-31', 'spring'], ['02-14', 'spring'], ['05-08', 'labour'], ['09-26', 'national'], ['10-09', 'national']],
  },
};

const DAY = 86_400_000;

/** `'YYYY-MM-DD' → { kind: 'off' | 'work', holiday }` of the built-in schedule. */
const CN_DAYS = new Map();
for (const [y, { off, work }] of Object.entries(SCHEDULE)) {
  for (const [a, b, holiday] of off) {
    const [am, ad] = a.split('-').map(Number);
    const [bm, bd] = b.split('-').map(Number);
    for (let t = Date.UTC(+y, am - 1, ad); t <= Date.UTC(+y, bm - 1, bd); t += DAY) {
      const d = new Date(t);
      CN_DAYS.set(dateStr(d.getUTCFullYear(), d.getUTCMonth() + 1, d.getUTCDate()), { kind: 'off', holiday });
    }
  }
  for (const [w, holiday] of work) CN_DAYS.set(`${y}-${w}`, { kind: 'work', holiday });
}

/** `'YYYY-MM-DD' → 'off' | 'work'` of the built-in (China) schedule. */
export const BUILTIN = new Map([...CN_DAYS].map(([k, v]) => [k, v.kind]));

export const SUPPORTED_REGIONS = ['CN', 'JP'];

/** Canonical order, supported codes only (mirrors the Rust sanitizer). */
export function normalizeRegions(regions) {
  const want = new Set((Array.isArray(regions) ? regions : ['CN']).map((r) => String(r).trim().toUpperCase()));
  return SUPPORTED_REGIONS.filter((r) => want.has(r));
}

const overrideKind = (o) => {
  const k = o?.kind ?? o?.type;
  return k === 'off' || k === 'work' ? k : null;
};
export const BUILTIN_YEARS = Object.keys(SCHEDULE).map(Number);

/**
 * The 休 / 班 badge of a date: user overrides (`{kind|type, name}`) win,
 * then any enabled region's day off, then a China make-up workday.
 */
export function badgeFor(ds, overrides, regions = ['CN']) {
  const k = overrideKind(overrides?.[ds]);
  if (k) return k;
  const cn = regions.includes('CN') ? BUILTIN.get(ds) : undefined;
  if (cn === 'off') return 'off';
  if (regions.includes('JP') && jpHoliday(ds)) return 'off';
  return cn ?? null;
}

const pad = (n) => String(n).padStart(2, '0');
const isEn = (lang) => lang === 'en-US';

/** Today as `YYYY-MM-DD` in local time. */
export function todayStr(now = new Date()) {
  return dateStr(now.getFullYear(), now.getMonth() + 1, now.getDate());
}

/**
 * A cell's sub-label: an enabled region's holiday (China festival first,
 * then Japan) or a user-override name > solar term > lunar day (the month
 * name on 初一). en-US: short English names, lunar as `11/4` (`L11` on the 1st).
 */
export function subLabelFor(y, m, d, lang, overrides, regions = ['CN']) {
  const en = isEn(lang);
  const lunar = toLunar(y, m, d);
  const ds = dateStr(y, m, d);
  const f = regions.includes('CN') ? festival(y, m, d, lunar) : null;
  if (f) return { text: en ? f.en : f.zh, kind: 'festival' };
  const name = overrides?.[ds]?.name;
  if (name) return { text: name, kind: 'festival' };
  const jp = regions.includes('JP') ? jpHoliday(ds) : null;
  if (jp) return { text: en ? jp.enShort : jp.zhShort, kind: 'festival' };
  const ti = solarTerms(y).get(dateStr(y, m, d));
  if (ti != null) return { text: en ? TERMS_EN[ti] : TERMS_ZH[ti], kind: 'term' };
  if (!lunar) return { text: '', kind: 'lunar' };
  if (en) return { text: lunar.day === 1 ? `L${lunar.leap ? '+' : ''}${lunar.month}` : `${lunar.month}/${lunar.day}`, kind: 'lunar' };
  return { text: lunar.day === 1 ? lunar.monthName : lunar.dayName, kind: 'lunar' };
}

/** All-day first, then `HH:MM` ascending, then creation time. */
export function sortEvents(list) {
  const key = (e) => (e.allDay || !e.time ? '' : e.time);
  return [...(list ?? [])].sort((a, b) => {
    const ka = key(a);
    const kb = key(b);
    if (ka !== kb) return ka < kb ? -1 : 1;
    return (a.createdMs ?? 0) - (b.createdMs ?? 0);
  });
}

/**
 * The 6 × 7 Monday-first grid of `month` (1–12): 42 cells of
 * `{ dateStr, year, month, day, inMonth, isToday, isWeekend, subLabel,
 *    subKind, badge, eventColors }`.
 */
export function buildMonthGrid(year, month, events, overrides, lang, today = todayStr(), regions = ['CN']) {
  const byDate = new Map();
  for (const e of sortEvents(events)) {
    if (!byDate.has(e.date)) byDate.set(e.date, []);
    byDate.get(e.date).push(e.color || 'blue');
  }
  const first = new Date(Date.UTC(year, month - 1, 1));
  const lead = (first.getUTCDay() + 6) % 7; // Monday = 0
  const start = first.getTime() - lead * DAY;
  const cells = [];
  for (let i = 0; i < 42; i++) {
    const d = new Date(start + i * DAY);
    const y = d.getUTCFullYear();
    const m = d.getUTCMonth() + 1;
    const day = d.getUTCDate();
    const ds = dateStr(y, m, day);
    const sub = subLabelFor(y, m, day, lang, overrides, regions);
    const dow = d.getUTCDay();
    cells.push({
      dateStr: ds,
      year: y,
      month: m,
      day,
      inMonth: m === month,
      isToday: ds === today,
      isWeekend: dow === 0 || dow === 6,
      subLabel: sub.text,
      subKind: sub.kind,
      badge: badgeFor(ds, overrides, regions),
      eventColors: (byDate.get(ds) ?? []).slice(0, 3),
    });
  }
  return cells;
}

const WEEK_ZH = ['日', '一', '二', '三', '四', '五', '六'];
const WEEK_EN = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const MONTH_EN = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const MONTH_EN_LONG = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];

/** Weekday header row, Monday first. */
export function weekdayLabels(lang) {
  return isEn(lang) ? ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] : ['一', '二', '三', '四', '五', '六', '日'];
}

/** `2026年12月` / `December 2026`. */
export function monthTitle(year, month, lang) {
  return isEn(lang) ? `${MONTH_EN_LONG[month - 1]} ${year}` : `${year}年${month}月`;
}

/** `12月12日 周六 · 农历十一月初四` / `Sat, Dec 12`. */
export function dayTitle(ds, lang) {
  const [y, m, d] = ds.split('-').map(Number);
  const dow = new Date(Date.UTC(y, m - 1, d)).getUTCDay();
  if (isEn(lang)) return `${WEEK_EN[dow]}, ${MONTH_EN[m - 1]} ${d}`;
  const l = toLunar(y, m, d);
  return `${m}月${d}日 周${WEEK_ZH[dow]}${l ? ` · 农历${l.monthName}${l.dayName}` : ''}`;
}

export const EVENT_COLORS = ['blue', 'emerald', 'amber', 'coral', 'purple'];

const T = {
  cnOff: { zh: '法定节假日 · 休', en: 'Public holiday · Off' },
  cnWork: { zh: '调休 · 班', en: 'Make-up workday · Work' },
  cnFest: { zh: '传统节日', en: 'Traditional festival' },
  jpNational: { zh: '国民祝日', en: 'National Holiday' },
  jpRest: { zh: '休息日', en: 'Day off' },
  customOff: { zh: '自定义 · 休', en: 'Custom · Off' },
  customWork: { zh: '自定义 · 班', en: 'Custom · Work' },
  customFest: { zh: '自定义', en: 'Custom' },
  dayOff: { zh: '休息日', en: 'Day off' },
  workday: { zh: '补班', en: 'Workday' },
};
const tr = (k, lang) => T[k][isEn(lang) ? 'en' : 'zh'];

/** Card titles use full English festival names (cells keep the short ones). */
const FEST_EN_LONG = {
  'Spring Fest.': 'Spring Festival',
  Lantern: 'Lantern Festival',
  Duanwu: 'Dragon Boat Festival',
  'Moon Fest.': 'Mid-Autumn Festival',
  'Double 9th': 'Double Ninth Festival',
  'Natl. Day': 'National Day',
  'CNY Eve': "Chinese New Year's Eve",
  Qingming: 'Qingming Festival',
  Qixi: 'Qixi Festival',
  "New Year's": "New Year's Day",
  'Labor Day': 'Labour Day',
};
const festTitle = (f, en) => (en ? FEST_EN_LONG[f.en] ?? f.en : f.zh);

/**
 * v4.1-Polish 1: the read-only all-day holiday entries of `ds` for the
 * enabled `regions`, plus a `holidays.json` override (shown whatever the
 * regions): `[{ id, region: 'CN'|'JP'|'CUSTOM', kind: 'off'|'work'|'festival',
 * title, subtitle }]`, custom first, then China, then Japan.
 */
export function holidaysForDate(ds, regions = ['CN'], overrides, lang) {
  const en = isEn(lang);
  const out = [];
  const o = overrides?.[ds];
  const ok = overrideKind(o);
  if (o && (ok || o.name)) {
    const kind = ok ?? 'festival';
    out.push({
      id: `custom-${ds}`,
      region: 'CUSTOM',
      kind,
      title: o.name || tr(kind === 'work' ? 'workday' : 'dayOff', lang),
      subtitle: tr(kind === 'off' ? 'customOff' : kind === 'work' ? 'customWork' : 'customFest', lang),
    });
  }
  if (regions.includes('CN')) {
    const [y, m, d] = ds.split('-').map(Number);
    const f = festival(y, m, d);
    const day = ok ? null : CN_DAYS.get(ds); // an override replaces the statutory entry
    if (day?.kind === 'off') {
      const h = CN_HOLIDAYS[day.holiday];
      const title = f ? festTitle(f, en) : en ? `${h.en} holiday` : `${h.zh}假期`;
      out.push({ id: `cn-${ds}`, region: 'CN', kind: 'off', title, subtitle: tr('cnOff', lang) });
    } else {
      if (day?.kind === 'work') {
        const h = CN_HOLIDAYS[day.holiday];
        out.push({ id: `cn-${ds}`, region: 'CN', kind: 'work', title: en ? `${h.en} make-up workday` : `${h.zh}调休补班`, subtitle: tr('cnWork', lang) });
      }
      if (f) out.push({ id: `cn-fest-${ds}`, region: 'CN', kind: 'festival', title: festTitle(f, en), subtitle: tr('cnFest', lang) });
    }
  }
  if (regions.includes('JP')) {
    const j = jpHoliday(ds);
    if (j) {
      const what = j.type === 'national' ? tr('jpNational', lang) : tr('jpRest', lang);
      out.push({ id: `jp-${ds}`, region: 'JP', kind: 'off', title: en ? j.en : j.zh, subtitle: `${j.ja} · ${what}` });
    }
  }
  return out;
}

/** The micro country tag of a holiday card. */
export function regionTag(region, lang) {
  const en = isEn(lang);
  if (region === 'CN') return en ? 'CN' : '中';
  if (region === 'JP') return en ? 'JP' : '日';
  return en ? 'MY' : '自';
}

/** The header switcher badge: `中` / `日` / `中·日` / `无` (en `CN·JP` / `Off`). */
export function regionsBadge(regions, lang) {
  const r = normalizeRegions(regions);
  if (!r.length) return isEn(lang) ? 'Off' : '无';
  return r.map((x) => regionTag(x, lang)).join('·');
}
export { pad };
