// FluentOS v4.1 — offline Chinese lunar calendar (1900–2100), 24 solar terms
// and traditional festivals. Zero dependencies, zero network.
//
// Lunar months: the classic 1900–2100 table (bits 15..4 = months 1..12 long
// (30) / short (29), bits 3..0 = leap month, bit 16 = the leap month is long).
// Solar terms: the Sun's apparent longitude (Meeus, ch. 25, ~0.01°) solved for
// each 15° step, converted to Beijing time (UTC+8) — accurate to the day.

const LUNAR_INFO = [
  0x04bd8, 0x04ae0, 0x0a570, 0x054d5, 0x0d260, 0x0d950, 0x16554, 0x056a0, 0x09ad0, 0x055d2, // 1900
  0x04ae0, 0x0a5b6, 0x0a4d0, 0x0d250, 0x1d255, 0x0b540, 0x0d6a0, 0x0ada2, 0x095b0, 0x14977, // 1910
  0x04970, 0x0a4b0, 0x0b4b5, 0x06a50, 0x06d40, 0x1ab54, 0x02b60, 0x09570, 0x052f2, 0x04970, // 1920
  0x06566, 0x0d4a0, 0x0ea50, 0x16a95, 0x05ad0, 0x02b60, 0x186e3, 0x092e0, 0x1c8d7, 0x0c950, // 1930
  0x0d4a0, 0x1d8a6, 0x0b550, 0x056a0, 0x1a5b4, 0x025d0, 0x092d0, 0x0d2b2, 0x0a950, 0x0b557, // 1940
  0x06ca0, 0x0b550, 0x15355, 0x04da0, 0x0a5b0, 0x14573, 0x052b0, 0x0a9a8, 0x0e950, 0x06aa0, // 1950
  0x0aea6, 0x0ab50, 0x04b60, 0x0aae4, 0x0a570, 0x05260, 0x0f263, 0x0d950, 0x05b57, 0x056a0, // 1960
  0x096d0, 0x04dd5, 0x04ad0, 0x0a4d0, 0x0d4d4, 0x0d250, 0x0d558, 0x0b540, 0x0b6a0, 0x195a6, // 1970
  0x095b0, 0x049b0, 0x0a974, 0x0a4b0, 0x0b27a, 0x06a50, 0x06d40, 0x0af46, 0x0ab60, 0x09570, // 1980
  0x04af5, 0x04970, 0x064b0, 0x074a3, 0x0ea50, 0x06b58, 0x05ac0, 0x0ab60, 0x096d5, 0x092e0, // 1990
  0x0c960, 0x0d954, 0x0d4a0, 0x0da50, 0x07552, 0x056a0, 0x0abb7, 0x025d0, 0x092d0, 0x0cab5, // 2000
  0x0a950, 0x0b4a0, 0x0baa4, 0x0ad50, 0x055d9, 0x04ba0, 0x0a5b0, 0x15176, 0x052b0, 0x0a930, // 2010
  0x07954, 0x06aa0, 0x0ad50, 0x05b52, 0x04b60, 0x0a6e6, 0x0a4e0, 0x0d260, 0x0ea65, 0x0d530, // 2020
  0x05aa0, 0x076a3, 0x096d0, 0x04afb, 0x04ad0, 0x0a4d0, 0x1d0b6, 0x0d250, 0x0d520, 0x0dd45, // 2030
  0x0b5a0, 0x056d0, 0x055b2, 0x049b0, 0x0a577, 0x0a4b0, 0x0aa50, 0x1b255, 0x06d20, 0x0ada0, // 2040
  0x14b63, 0x09370, 0x049f8, 0x04970, 0x064b0, 0x168a6, 0x0ea50, 0x06b20, 0x1a6c4, 0x0aae0, // 2050
  0x092e0, 0x0d2e3, 0x0c960, 0x0d557, 0x0d4a0, 0x0da50, 0x05d55, 0x056a0, 0x0a6d0, 0x055d4, // 2060
  0x052d0, 0x0a9b8, 0x0a950, 0x0b4a0, 0x0b6a6, 0x0ad50, 0x055a0, 0x0aba4, 0x0a5b0, 0x052b0, // 2070
  0x0b273, 0x06930, 0x07337, 0x06aa0, 0x0ad50, 0x14b55, 0x04b60, 0x0a570, 0x054e4, 0x0d160, // 2080
  0x0e968, 0x0d520, 0x0daa0, 0x16aa6, 0x056d0, 0x04ae0, 0x0a9d4, 0x0a2d0, 0x0d150, 0x0f252, // 2090
  0x0d520, // 2100
];

export const MIN_YEAR = 1900;
export const MAX_YEAR = 2100;
const DAY = 86_400_000;
/** 1900-01-31 = lunar 1900 正月初一. */
const BASE_UTC = Date.UTC(1900, 0, 31);

const leapMonth = (y) => LUNAR_INFO[y - 1900] & 0xf;
const leapDays = (y) => (leapMonth(y) ? (LUNAR_INFO[y - 1900] & 0x10000 ? 30 : 29) : 0);
const monthDays = (y, m) => (LUNAR_INFO[y - 1900] & (0x10000 >> m) ? 30 : 29);
const yearDays = (y) => {
  let sum = 348;
  for (let bit = 0x8000; bit > 0x8; bit >>= 1) sum += LUNAR_INFO[y - 1900] & bit ? 1 : 0;
  return sum + leapDays(y);
};

export const MONTH_NAMES = ['正', '二', '三', '四', '五', '六', '七', '八', '九', '十', '冬', '腊'];
const TENS = ['初', '十', '廿', '三'];
const DIGITS = ['一', '二', '三', '四', '五', '六', '七', '八', '九', '十'];

/** 1..30 → 初一 … 初十, 十一 … 二十, 廿一 … 三十. */
export function dayName(d) {
  if (d === 10) return '初十';
  if (d === 20) return '二十';
  if (d === 30) return '三十';
  return TENS[Math.floor(d / 10)] + DIGITS[(d - 1) % 10];
}

/** 1..12 → 正月 … 冬月 / 腊月 (`leap` → 闰…). */
export function monthName(m, leap = false) {
  return `${leap ? '闰' : ''}${MONTH_NAMES[m - 1]}月`;
}

const pad = (n) => String(n).padStart(2, '0');
export const dateStr = (y, m, d) => `${y}-${pad(m)}-${pad(d)}`;

/**
 * Gregorian → lunar. `{ year, month, day, leap, monthName, dayName }`, or
 * `null` outside 1900-01-31 … 2100-12-31.
 */
export function toLunar(y, m, d) {
  if (y < MIN_YEAR || y > MAX_YEAR) return null;
  let offset = Math.round((Date.UTC(y, m - 1, d) - BASE_UTC) / DAY);
  if (offset < 0) return null;
  let ly = 1900;
  for (; ly <= MAX_YEAR; ly++) {
    const n = yearDays(ly);
    if (offset < n) break;
    offset -= n;
  }
  if (ly > MAX_YEAR) return null;
  const lp = leapMonth(ly);
  let month = 1;
  let leap = false;
  for (;;) {
    const n = leap ? leapDays(ly) : monthDays(ly, month);
    if (offset < n) break;
    offset -= n;
    if (!leap && lp === month) leap = true;
    else {
      leap = false;
      month += 1;
    }
  }
  const day = offset + 1;
  return { year: ly, month, day, leap, monthName: monthName(month, leap), dayName: dayName(day) };
}

/** Days in a lunar month (for 除夕 = the last day of 腊月). */
export function lunarMonthDays(ly, m, leap = false) {
  return leap ? leapDays(ly) : monthDays(ly, m);
}

// ── 24 solar terms ─────────────────────────────────────────────────────────

export const TERMS_ZH = ['小寒', '大寒', '立春', '雨水', '惊蛰', '春分', '清明', '谷雨', '立夏', '小满', '芒种', '夏至', '小暑', '大暑', '立秋', '处暑', '白露', '秋分', '寒露', '霜降', '立冬', '小雪', '大雪', '冬至'];
export const TERMS_EN = [
  'Minor Cold', 'Major Cold', 'Lichun', 'Rain Water', 'Jingzhe', 'Equinox', 'Qingming', 'Grain Rain',
  'Lixia', 'Grain Buds', 'Grain in Ear', 'Solstice', 'Minor Heat', 'Major Heat', 'Liqiu', 'Heat Ends',
  'White Dew', 'Equinox', 'Cold Dew', 'Frost', 'Lidong', 'Minor Snow', 'Major Snow', 'Solstice',
];

const RAD = Math.PI / 180;
const norm = (a) => ((a % 360) + 360) % 360;

/** The Sun's apparent ecliptic longitude (degrees) at Julian Day `jd`. */
function sunLongitude(jd) {
  const t = (jd - 2451545.0) / 36525;
  const l0 = 280.46646 + 36000.76983 * t + 0.0003032 * t * t;
  const m = (357.52911 + 35999.05029 * t - 0.0001537 * t * t) * RAD;
  const c = (1.914602 - 0.004817 * t - 0.000014 * t * t) * Math.sin(m) + (0.019993 - 0.000101 * t) * Math.sin(2 * m) + 0.000289 * Math.sin(3 * m);
  const omega = (125.04 - 1934.136 * t) * RAD;
  return norm(l0 + c - 0.00569 - 0.00478 * Math.sin(omega));
}

const jdOf = (ms) => ms / DAY + 2440587.5;
const msOf = (jd) => (jd - 2440587.5) * DAY;

/** Beijing-time `YYYY-MM-DD` of term `i` (0 = 小寒 … 23 = 冬至) in `year`. */
function termDate(year, i) {
  const target = (285 + 15 * i) % 360;
  const month = Math.floor(i / 2); // 0-based Gregorian month
  let jd = jdOf(Date.UTC(year, month, i % 2 ? 20 : 5, 12));
  for (let k = 0; k < 8; k++) {
    const diff = ((target - sunLongitude(jd) + 540) % 360) - 180;
    jd += (diff * 365.2422) / 360;
    if (Math.abs(diff) < 1e-6) break;
  }
  // TT ≈ UTC (+~70 s is irrelevant at day precision) → Beijing time.
  const bj = new Date(msOf(jd) + 8 * 3_600_000);
  return dateStr(bj.getUTCFullYear(), bj.getUTCMonth() + 1, bj.getUTCDate());
}

const TERM_CACHE = new Map();
/** `Map<'YYYY-MM-DD', termIndex>` for a Gregorian year (cached). */
export function solarTerms(year) {
  let m = TERM_CACHE.get(year);
  if (!m) {
    m = new Map();
    for (let i = 0; i < 24; i++) m.set(termDate(year, i), i);
    TERM_CACHE.set(year, m);
  }
  return m;
}

// ── festivals ───────────────────────────────────────────────────────────────

const SOLAR_FESTIVALS = { '01-01': ['元旦', "New Year's"], '05-01': ['劳动节', 'Labor Day'], '10-01': ['国庆节', 'Natl. Day'] };
const LUNAR_FESTIVALS = { '1-1': ['春节', 'Spring Fest.'], '1-15': ['元宵', 'Lantern'], '5-5': ['端午', 'Duanwu'], '7-7': ['七夕', 'Qixi'], '8-15': ['中秋', 'Moon Fest.'], '9-9': ['重阳', 'Double 9th'] };

/**
 * The festival on a Gregorian date: `{ zh, en }` or `null`. Solar (元旦,
 * 劳动节, 国庆节), 清明 (the solar term), lunar (春节 … 重阳, never in a leap
 * month) and 除夕 (the last day of 腊月).
 */
export function festival(y, m, d, lunar = toLunar(y, m, d)) {
  const solar = SOLAR_FESTIVALS[`${pad(m)}-${pad(d)}`];
  if (solar) return { zh: solar[0], en: solar[1] };
  if (lunar && !lunar.leap) {
    const lf = LUNAR_FESTIVALS[`${lunar.month}-${lunar.day}`];
    if (lf) return { zh: lf[0], en: lf[1] };
    if (lunar.month === 12 && lunar.day === lunarMonthDays(lunar.year, 12)) return { zh: '除夕', en: 'CNY Eve' };
  }
  if (solarTerms(y).get(dateStr(y, m, d)) === 6) return { zh: '清明', en: 'Qingming' };
  return null;
}
