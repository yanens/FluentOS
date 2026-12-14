// FluentOS v4.1-Polish 1 — Japanese national holidays (国民の祝日), offline.
//
// Rules of the National Holidays Act as in force since 2020: fixed days,
// Happy Mondays, the NAOJ equinox approximation (valid 1980–2099), the
// 2020 / 2021 Olympic moves, 国民の休日 (a weekday sandwiched between two
// holidays) and 振替休日 (a holiday on Sunday → the next non-holiday day).
// Pure and cached per year.

import { dateStr } from './lunar.js';

export const JP_MIN_YEAR = 2020;
export const JP_MAX_YEAR = 2099;

/** `{ ja, zh, en, zhShort, enShort }` per holiday key. */
export const JP_NAMES = {
  newYear: { ja: '元日', zh: '元旦', en: "New Year's Day", zhShort: '元旦', enShort: 'New Year' },
  comingOfAge: { ja: '成人の日', zh: '成人节', en: 'Coming of Age Day', zhShort: '成人节', enShort: "Adults' Day" },
  foundation: { ja: '建国記念の日', zh: '建国纪念日', en: 'National Foundation Day', zhShort: '建国纪念', enShort: 'Foundation' },
  emperor: { ja: '天皇誕生日', zh: '天皇诞生日', en: "Emperor's Birthday", zhShort: '天皇诞辰', enShort: 'Emperor' },
  vernal: { ja: '春分の日', zh: '春分日', en: 'Vernal Equinox Day', zhShort: '春分日', enShort: 'Vernal Eq.' },
  showa: { ja: '昭和の日', zh: '昭和之日', en: 'Showa Day', zhShort: '昭和之日', enShort: 'Showa Day' },
  constitution: { ja: '憲法記念日', zh: '宪法纪念日', en: 'Constitution Memorial Day', zhShort: '宪法纪念', enShort: 'Constit.' },
  greenery: { ja: 'みどりの日', zh: '绿之日', en: 'Greenery Day', zhShort: '绿之日', enShort: 'Greenery' },
  children: { ja: 'こどもの日', zh: '儿童节', en: "Children's Day", zhShort: '儿童节', enShort: 'Children' },
  marine: { ja: '海の日', zh: '海之日', en: 'Marine Day', zhShort: '海之日', enShort: 'Marine Day' },
  mountain: { ja: '山の日', zh: '山之日', en: 'Mountain Day', zhShort: '山之日', enShort: 'Mountain' },
  aged: { ja: '敬老の日', zh: '敬老节', en: 'Respect for the Aged Day', zhShort: '敬老节', enShort: 'Aged Day' },
  autumnal: { ja: '秋分の日', zh: '秋分日', en: 'Autumnal Equinox Day', zhShort: '秋分日', enShort: 'Autumn Eq.' },
  sports: { ja: 'スポーツの日', zh: '体育节', en: 'Sports Day', zhShort: '体育节', enShort: 'Sports Day' },
  culture: { ja: '文化の日', zh: '文化节', en: 'Culture Day', zhShort: '文化节', enShort: 'Culture' },
  labor: { ja: '勤労感謝の日', zh: '勤劳感谢日', en: 'Labor Thanksgiving Day', zhShort: '勤劳感谢', enShort: 'Labor Day' },
  substitute: { ja: '振替休日', zh: '补休', en: 'Substitute Holiday', zhShort: '补休', enShort: 'Sub. Hol.' },
  citizens: { ja: '国民の休日', zh: '国民休息日', en: "Citizens' Holiday", zhShort: '国民休息', enShort: 'Citizens' },
};

const DAY = 86_400_000;
const utc = (y, m, d) => Date.UTC(y, m - 1, d);
const dsOf = (t) => {
  const d = new Date(t);
  return dateStr(d.getUTCFullYear(), d.getUTCMonth() + 1, d.getUTCDate());
};

/** Day of month of the `n`-th Monday of `month`. */
export function nthMonday(year, month, n) {
  const dow = new Date(utc(year, month, 1)).getUTCDay(); // 0 = Sun
  return 1 + ((8 - dow) % 7) + (n - 1) * 7;
}

/** NAOJ approximation of the equinox days (JST), 1980–2099. */
export function equinoxDays(year) {
  const k = year - 1980;
  const leap = Math.floor(k / 4);
  return {
    vernal: Math.floor(20.8431 + 0.242194 * k - leap),
    autumnal: Math.floor(23.2488 + 0.242194 * k - leap),
  };
}

/** Holidays named in the Act (祝日) for `year`: `[[month, day, key], …]`. */
function namedHolidays(year) {
  const { vernal, autumnal } = equinoxDays(year);
  const list = [
    [1, 1, 'newYear'],
    [1, nthMonday(year, 1, 2), 'comingOfAge'],
    [2, 11, 'foundation'],
    [2, 23, 'emperor'],
    [3, vernal, 'vernal'],
    [4, 29, 'showa'],
    [5, 3, 'constitution'],
    [5, 4, 'greenery'],
    [5, 5, 'children'],
    [9, nthMonday(year, 9, 3), 'aged'],
    [9, autumnal, 'autumnal'],
    [11, 3, 'culture'],
    [11, 23, 'labor'],
  ];
  // Tokyo 2020 (held 2021) special measures moved three holidays.
  if (year === 2020) list.push([7, 23, 'marine'], [7, 24, 'sports'], [8, 10, 'mountain']);
  else if (year === 2021) list.push([7, 22, 'marine'], [7, 23, 'sports'], [8, 8, 'mountain']);
  else list.push([7, nthMonday(year, 7, 3), 'marine'], [8, 11, 'mountain'], [10, nthMonday(year, 10, 2), 'sports']);
  return list;
}

const cache = new Map();

/**
 * `Map<'YYYY-MM-DD', { key, ja, zh, en, zhShort, enShort, type }>` of
 * `year`, `type` = `'national' | 'citizens' | 'substitute'`. Empty outside
 * 2020–2099.
 */
export function jpHolidays(year) {
  if (cache.has(year)) return cache.get(year);
  const map = new Map();
  if (year >= JP_MIN_YEAR && year <= JP_MAX_YEAR) {
    const named = new Map();
    for (const [m, d, key] of namedHolidays(year)) named.set(utc(year, m, d), key);
    for (const [t, key] of named) map.set(dsOf(t), { key, type: 'national', ...JP_NAMES[key] });
    // 国民の休日: a day (not itself a 祝日, not Sunday) between two 祝日.
    for (const t of named.keys()) {
      const mid = t + DAY;
      if (!named.has(mid) && named.has(mid + DAY) && new Date(mid).getUTCDay() !== 0) {
        map.set(dsOf(mid), { key: 'citizens', type: 'citizens', ...JP_NAMES.citizens });
      }
    }
    // 振替休日: a 祝日 on Sunday → the next day that is not a holiday.
    for (const t of [...named.keys()].sort((a, b) => a - b)) {
      if (new Date(t).getUTCDay() !== 0) continue;
      let s = t + DAY;
      while (map.has(dsOf(s))) s += DAY;
      if (new Date(s).getUTCFullYear() === year) map.set(dsOf(s), { key: 'substitute', type: 'substitute', ...JP_NAMES.substitute });
    }
  }
  cache.set(year, map);
  return map;
}

/** The Japanese holiday on `'YYYY-MM-DD'`, or `null`. */
export function jpHoliday(ds) {
  return jpHolidays(Number(ds.slice(0, 4))).get(ds) ?? null;
}
