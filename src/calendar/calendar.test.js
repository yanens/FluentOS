import { test } from 'node:test';
import assert from 'node:assert/strict';
import { toLunar, solarTerms, festival, dayName, monthName, TERMS_ZH } from './lunar.js';
import { BUILTIN, badgeFor, buildMonthGrid, sortEvents, subLabelFor, dayTitle, monthTitle, weekdayLabels } from './holidays.js';

const lunarOf = (s) => {
  const [y, m, d] = s.split('-').map(Number);
  return toLunar(y, m, d);
};
const term = (s) => {
  const y = Number(s.slice(0, 4));
  const i = solarTerms(y).get(s);
  return i == null ? null : TERMS_ZH[i];
};

test('lunar conversion: known Spring Festivals, leap months and day names', () => {
  assert.deepEqual(lunarOf('1900-01-31'), { year: 1900, month: 1, day: 1, leap: false, monthName: '正月', dayName: '初一' });
  for (const [g, ly] of [['2024-02-10', 2024], ['2025-01-29', 2025], ['2026-02-17', 2026], ['2027-02-06', 2027], ['2100-02-09', 2100]]) {
    const l = lunarOf(g);
    assert.deepEqual([l.year, l.month, l.day, l.leap], [ly, 1, 1, false], g);
  }
  // 2025 has a leap 6th month (闰六月 starts 2025-07-25).
  assert.deepEqual([lunarOf('2025-07-25').month, lunarOf('2025-07-25').leap, lunarOf('2025-07-25').monthName], [6, true, '闰六月']);
  assert.equal(lunarOf('2026-12-12').monthName + lunarOf('2026-12-12').dayName, '冬月初四');
  assert.equal(lunarOf('2026-02-16').monthName + lunarOf('2026-02-16').dayName, '腊月廿九');
  assert.deepEqual([1, 10, 11, 20, 21, 30].map(dayName), ['初一', '初十', '十一', '二十', '廿一', '三十']);
  assert.equal(monthName(12), '腊月');
  assert.equal(toLunar(1899, 12, 31), null);
  assert.equal(toLunar(1900, 1, 1), null);
});

test('solar terms land on the right Beijing dates', () => {
  assert.equal(term('2026-12-22'), '冬至');
  assert.equal(term('2026-06-21'), '夏至');
  assert.equal(term('2026-02-04'), '立春');
  assert.equal(term('2026-04-05'), '清明');
  assert.equal(term('2026-03-20'), '春分');
  assert.equal(term('2025-12-21'), '冬至');
  assert.equal(term('2027-02-04'), '立春');
  assert.equal(term('2024-01-06'), '小寒');
  assert.equal(solarTerms(2026).size, 24);
});

test('festivals: lunar, solar, 清明 and 除夕', () => {
  const f = (s) => {
    const [y, m, d] = s.split('-').map(Number);
    return festival(y, m, d)?.zh ?? null;
  };
  assert.equal(f('2026-02-17'), '春节');
  assert.equal(f('2026-02-16'), '除夕');
  assert.equal(f('2026-03-03'), '元宵');
  assert.equal(f('2026-06-19'), '端午');
  assert.equal(f('2026-08-19'), '七夕');
  assert.equal(f('2026-09-25'), '中秋');
  assert.equal(f('2026-10-18'), '重阳');
  assert.equal(f('2026-01-01'), '元旦');
  assert.equal(f('2026-04-05'), '清明');
  assert.equal(f('2026-05-01'), '劳动节');
  assert.equal(f('2026-10-01'), '国庆节');
  assert.equal(f('2027-02-06'), '春节');
  assert.equal(f('2027-02-05'), '除夕');
  assert.equal(f('2026-12-12'), null);
});

test('sub-label priority: festival > term > lunar day (zh + en)', () => {
  assert.equal(subLabelFor(2026, 2, 17, 'zh-CN').text, '春节');
  assert.equal(subLabelFor(2026, 12, 22, 'zh-CN').text, '冬至');
  assert.equal(subLabelFor(2026, 12, 12, 'zh-CN').text, '初四');
  assert.equal(subLabelFor(2026, 12, 9, 'zh-CN').text, '冬月', 'the 1st shows the month');
  assert.equal(subLabelFor(2026, 9, 25, 'en-US').text, 'Moon Fest.');
  assert.equal(holidaysForDate('2026-09-25', ['CN'], {}, 'en-US')[0].title, 'Mid-Autumn Festival', 'cards use the full name');
  assert.equal(subLabelFor(2026, 12, 22, 'en-US').text, 'Solstice');
  assert.equal(subLabelFor(2026, 12, 12, 'en-US').text, '11/4');
  assert.equal(subLabelFor(2026, 12, 12, 'zh-CN', { '2026-12-12': { kind: 'off', name: '纪念日' } }).text, '纪念日');
});

test('2026 / 2027 statutory 休 / 班 badges and override precedence', () => {
  for (const d of ['2026-01-01', '2026-02-15', '2026-02-23', '2026-04-06', '2026-05-05', '2026-06-19', '2026-09-25', '2026-10-07', '2027-02-05', '2027-02-13', '2027-06-09', '2027-09-15']) {
    assert.equal(badgeFor(d), 'off', d);
  }
  for (const d of ['2026-01-04', '2026-02-14', '2026-02-28', '2026-05-09', '2026-09-20', '2026-10-10', '2027-01-31', '2027-02-14', '2027-05-08', '2027-09-26', '2027-10-09']) {
    assert.equal(badgeFor(d), 'work', d);
  }
  assert.equal(badgeFor('2026-12-12'), null);
  assert.equal(badgeFor('2026-02-14', { '2026-02-14': { kind: 'off' } }), 'off', 'override wins');
  assert.equal(badgeFor('2026-12-12', { '2026-12-12': { type: 'work' } }), 'work', '`type` accepted');
  assert.equal(badgeFor('2026-10-01', { '2026-10-01': { kind: 'bogus' } }), 'off', 'invalid override ignored');
  assert.equal([...BUILTIN.values()].filter((k) => k === 'off').length > 60, true);
});

test('month grid: 42 Monday-first cells, flags and the event dot cap', () => {
  const events = [
    { date: '2026-12-12', color: 'coral', time: '14:30', createdMs: 1 },
    { date: '2026-12-12', color: 'blue', allDay: true, createdMs: 2 },
    { date: '2026-12-12', color: 'amber', time: '09:00', createdMs: 3 },
    { date: '2026-12-12', color: 'purple', time: '20:00', createdMs: 4 },
  ];
  const g = buildMonthGrid(2026, 12, events, {}, 'zh-CN', '2026-12-12');
  assert.equal(g.length, 42);
  assert.equal(g[0].dateStr, '2026-11-30', 'Dec 1 2026 is a Tuesday → Monday Nov 30 leads');
  assert.equal(g[0].inMonth, false);
  assert.equal(g[1].dateStr, '2026-12-01');
  const today = g.find((c) => c.isToday);
  assert.equal(today.dateStr, '2026-12-12');
  assert.equal(today.isWeekend, true);
  assert.deepEqual(today.eventColors, ['blue', 'amber', 'coral'], 'sorted, capped at 3');
  assert.equal(g.find((c) => c.dateStr === '2026-12-22').subLabel, '冬至');
  for (let i = 0; i < 42; i += 7) assert.equal(new Date(`${g[i].dateStr}T00:00:00Z`).getUTCDay(), 1);
  const feb = buildMonthGrid(2026, 2, [], {}, 'zh-CN', '2026-12-12');
  assert.equal(feb.find((c) => c.dateStr === '2026-02-14').badge, 'work');
  assert.equal(feb.find((c) => c.dateStr === '2026-02-17').badge, 'off');
  assert.equal(feb.filter((c) => c.isToday).length, 0);
});

test('sortEvents: all-day first, then time, then creation', () => {
  const s = sortEvents([
    { id: 'c', time: '14:30', createdMs: 1 },
    { id: 'a', allDay: true, createdMs: 9 },
    { id: 'b', time: '09:05', createdMs: 5 },
    { id: 'd', time: '09:05', createdMs: 2 },
    { id: 'e', allDay: true, createdMs: 3 },
  ]);
  assert.deepEqual(s.map((e) => e.id), ['e', 'a', 'd', 'b', 'c']);
  assert.deepEqual(sortEvents(undefined), []);
});

test('titles in both languages', () => {
  assert.equal(dayTitle('2026-12-12', 'zh-CN'), '12月12日 周六 · 农历冬月初四');
  assert.equal(dayTitle('2026-12-12', 'en-US'), 'Sat, Dec 12');
  assert.equal(monthTitle(2026, 12, 'zh-CN'), '2026年12月');
  assert.equal(monthTitle(2026, 12, 'en-US'), 'December 2026');
  assert.deepEqual(weekdayLabels('zh-CN'), ['一', '二', '三', '四', '五', '六', '日']);
  assert.equal(weekdayLabels('en-US')[6], 'Sun');
});

// ───────────── v4.1-Polish 1 ─────────────
import { jpHolidays, jpHoliday, equinoxDays, nthMonday } from './jpHolidays.js';
import { holidaysForDate, normalizeRegions, regionsBadge, regionTag } from './holidays.js';
import { parseTime, formatTime, clampInt, stepTime, fromMinutes } from './time.js';

const jpKey = (ds) => jpHoliday(ds)?.ja ?? null;

test('JP 2026: fixed, Happy Monday, equinoxes, 振替休日 and 国民の休日', () => {
  assert.equal(jpKey('2026-01-01'), '元日');
  assert.equal(jpKey('2026-01-12'), '成人の日');
  assert.equal(jpKey('2026-02-11'), '建国記念の日');
  assert.equal(jpKey('2026-02-23'), '天皇誕生日');
  assert.equal(jpKey('2026-03-20'), '春分の日');
  assert.equal(jpKey('2026-04-29'), '昭和の日');
  assert.equal(jpKey('2026-05-03'), '憲法記念日'); // Sunday
  assert.equal(jpKey('2026-05-04'), 'みどりの日');
  assert.equal(jpKey('2026-05-05'), 'こどもの日');
  assert.equal(jpKey('2026-05-06'), '振替休日', 'May 3 (Sun) → the first free weekday after Golden Week');
  assert.equal(jpKey('2026-07-20'), '海の日');
  assert.equal(jpKey('2026-08-11'), '山の日');
  assert.equal(jpKey('2026-09-21'), '敬老の日');
  assert.equal(jpKey('2026-09-22'), '国民の休日', 'sandwiched between 敬老の日 and 秋分の日');
  assert.equal(jpKey('2026-09-23'), '秋分の日');
  assert.equal(jpKey('2026-10-12'), 'スポーツの日');
  assert.equal(jpKey('2026-11-03'), '文化の日');
  assert.equal(jpKey('2026-11-23'), '勤労感謝の日');
  assert.equal(jpHolidays(2026).size, 18, '16 祝日 + 振替休日 + 国民の休日');
  assert.equal(jpKey('2026-05-07'), null);
  assert.equal(jpKey('2026-09-24'), null);
});

test('JP rules across years: equinoxes, Happy Mondays, Olympic moves, substitutes', () => {
  assert.deepEqual(equinoxDays(2025), { vernal: 20, autumnal: 23 });
  assert.deepEqual(equinoxDays(2027), { vernal: 21, autumnal: 23 });
  assert.deepEqual(equinoxDays(2030), { vernal: 20, autumnal: 23 });
  assert.equal(nthMonday(2027, 1, 2), 11);
  assert.equal(jpKey('2020-07-24'), 'スポーツの日');
  assert.equal(jpKey('2021-08-09'), '振替休日', '2021 山の日 moved to Sun 8/8');
  assert.equal(jpKey('2025-02-24'), '振替休日', '2025 天皇誕生日 on Sunday');
  assert.equal(jpKey('2025-05-06'), '振替休日', '2025 みどりの日 on Sunday (5/4) → after こどもの日');
  assert.equal(jpKey('2032-09-21'), '国民の休日', 'Silver Week 2032 (9/20 敬老 – 9/22 秋分)');
  assert.equal(jpHolidays(2019).size, 0, 'rules start in 2020');
});

test('holidaysForDate: CN off / festival / make-up workday, JP, both, none', () => {
  const zh = (ds, r = ['CN']) => holidaysForDate(ds, r, {}, 'zh-CN');
  assert.deepEqual(zh('2026-02-17').map((h) => [h.region, h.kind, h.title, h.subtitle]), [['CN', 'off', '春节', '法定节假日 · 休']]);
  assert.deepEqual(zh('2026-02-18').map((h) => h.title), ['春节假期']);
  assert.deepEqual(zh('2026-02-14').map((h) => [h.kind, h.title, h.subtitle]), [['work', '春节调休补班', '调休 · 班']]);
  assert.deepEqual(zh('2026-10-10').map((h) => h.title), ['国庆节调休补班']);
  assert.deepEqual(zh('2026-03-03').map((h) => [h.kind, h.title]), [['festival', '元宵']], 'non-statutory festival');
  assert.deepEqual(zh('2026-03-04'), []);
  const both = zh('2026-01-01', ['CN', 'JP']);
  assert.deepEqual(both.map((h) => [h.region, h.title]), [['CN', '元旦'], ['JP', '元旦']]);
  assert.equal(both[1].subtitle, '元日 · 国民祝日');
  assert.deepEqual(zh('2026-02-14', ['JP']), [], 'JP only: no China 班');
  assert.deepEqual(zh('2026-01-01', []), [], '[] = no built-in holidays');
  const en = holidaysForDate('2026-09-21', ['CN', 'JP'], {}, 'en-US');
  assert.deepEqual(en.map((h) => [h.region, h.title, h.subtitle]), [['JP', 'Respect for the Aged Day', '敬老の日 · National Holiday']]);
  assert.equal(holidaysForDate('2026-09-22', ['JP'], {}, 'zh-CN')[0].subtitle, '国民の休日 · 休息日');
  assert.deepEqual(holidaysForDate('2026-02-17', ['CN'], {}, 'en-US').map((h) => h.title), ['Spring Festival']);
  assert.deepEqual(holidaysForDate('2026-02-18', ['CN'], {}, 'en-US').map((h) => h.title), ['Spring Festival holiday']);
  // A holidays.json override replaces the statutory entry, shows with no regions.
  const ov = { '2026-02-14': { kind: 'off', name: '年假' }, '2026-12-24': { type: 'off', name: '平安夜' } };
  assert.deepEqual(holidaysForDate('2026-02-14', ['CN'], ov, 'zh-CN').map((h) => [h.region, h.kind, h.title]), [['CUSTOM', 'off', '年假']]);
  assert.deepEqual(holidaysForDate('2026-12-24', [], ov, 'en-US').map((h) => [h.region, h.subtitle]), [['CUSTOM', 'Custom · Off']]);
});

test('multi-region month grid: badges and labels follow the enabled regions', () => {
  const sep = (r) => new Map(buildMonthGrid(2026, 9, [], {}, 'zh-CN', '2026-09-01', r).map((c) => [c.dateStr, c]));
  const cn = sep(['CN']);
  const jp = sep(['JP']);
  const both = sep(['CN', 'JP']);
  const none = sep([]);
  assert.equal(cn.get('2026-09-21').badge, null);
  assert.equal(jp.get('2026-09-22').badge, 'off');
  assert.equal(jp.get('2026-09-22').subLabel, '国民休息');
  assert.equal(jp.get('2026-09-20').badge, null, 'JP only: no China 班 on 9/20');
  assert.equal(cn.get('2026-09-20').badge, 'work');
  assert.equal(both.get('2026-09-25').badge, 'off');
  assert.equal(both.get('2026-09-25').subLabel, '中秋');
  assert.equal(both.get('2026-09-23').subLabel, '秋分日', 'the JP holiday beats the solar term');
  assert.equal(cn.get('2026-09-23').subLabel, '秋分');
  assert.equal(none.get('2026-09-25').badge, null);
  assert.equal(none.get('2026-09-25').subLabel, '十五', 'no regions: lunar day only');
  assert.deepEqual(normalizeRegions(['jp', 'cn', 'JP', 'us']), ['CN', 'JP']);
  assert.deepEqual(normalizeRegions(undefined), ['CN']);
  assert.deepEqual([regionsBadge(['CN', 'JP'], 'zh-CN'), regionsBadge([], 'zh-CN'), regionsBadge(['JP'], 'en-US'), regionsBadge(['CN', 'JP'], 'en-US')], ['中·日', '无', 'JP', 'CN·JP']);
  assert.deepEqual([regionTag('CUSTOM', 'zh-CN'), regionTag('CUSTOM', 'en-US')], ['自', 'MY']);
});

test('TimePicker helpers: parse, clamp, format, step, presets', () => {
  assert.deepEqual(parseTime('14:27'), { h: 14, m: 27 });
  assert.deepEqual(parseTime('9:05'), { h: 9, m: 5 });
  assert.deepEqual(parseTime('1427'), { h: 14, m: 27 });
  assert.deepEqual(parseTime('25:70'), { h: 23, m: 59 });
  assert.deepEqual(parseTime('14：30'), { h: 14, m: 30 });
  assert.equal(parseTime(''), null);
  assert.equal(parseTime('ab:cd'), null);
  assert.deepEqual([clampInt('42', 0, 23), clampInt('-3', 0, 59), clampInt('x', 0, 23)], [23, 0, 0]);
  assert.equal(formatTime(7, 5), '07:05');
  assert.equal(stepTime('09:00', 1), '09:15');
  assert.equal(stepTime('09:07', 1), '09:15');
  assert.equal(stepTime('09:07', -1), '09:00');
  assert.equal(stepTime('23:50', 1), '00:00');
  assert.equal(stepTime('00:00', -1, 60), '23:00');
  assert.equal(stepTime('', 1), '09:15');
  assert.equal(fromMinutes(-15), '23:45');
});

import { stepHour, stepMinute } from './time.js';

test('v4.1-Polish 2: per-field hour / minute stepping wraps within its field', () => {
  assert.equal(stepHour('09:30', 1), '10:30');
  assert.equal(stepHour('23:45', 1), '00:45', 'wraps, minute kept');
  assert.equal(stepHour('00:05', -1), '23:05');
  assert.equal(stepHour('12:00', 25), '13:00');
  assert.equal(stepHour('', 1), '10:00');
  assert.equal(stepMinute('09:30', 1), '09:31');
  assert.equal(stepMinute('09:59', 1), '09:00', 'wraps without touching the hour');
  assert.equal(stepMinute('09:00', -1), '09:59');
  assert.equal(stepMinute('09:27', 1, 5), '09:30', 'snaps to the 5-min grid');
  assert.equal(stepMinute('09:27', -1, 5), '09:25');
  assert.equal(stepMinute('09:30', 1, 5), '09:35');
  assert.equal(stepMinute('09:55', 1, 5), '09:00');
  assert.equal(stepMinute('09:00', -1, 5), '09:55');
  assert.equal(stepMinute('09:30', 0, 5), '09:30');
});
