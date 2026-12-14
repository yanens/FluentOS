import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createTranslator, DICTS, placeholders } from '../i18n/index.js';
import { DEFAULT_RULES, ISSUES, applyRules, batchFolder, canApply, compileFind, defaultTemplate, isReservedName, nameIssue, normalizeRules, plan, splitName } from './batchRenameLogic.js';

const DIR = 'C:\\x';
const item = (name, isDir = false, dir = DIR) => ({ path: `${dir}\\${name}`, name, isDir, parentDir: dir });
const r = (patch) => ({ ...DEFAULT_RULES, ...patch });
const names = (items, rules, siblings) => plan(items, rules, siblings).rows.map((x) => x.to);

test('defaults mirror Rust RenameRules::default()', () => {
  assert.deepEqual(normalizeRules({}), { ...DEFAULT_RULES });
  assert.deepEqual([DEFAULT_RULES.numberingStart, DEFAULT_RULES.numberingPad, DEFAULT_RULES.numberingStep, DEFAULT_RULES.numberingMode], [1, 2, 1, 'append']);
  assert.equal(defaultTemplate('append'), '{name}_{n}');
  assert.equal(defaultTemplate('replace'), 'File_{n}');
  assert.deepEqual([normalizeRules({ numberingPad: 9 }).numberingPad, normalizeRules({ numberingStep: 0 }).numberingStep, normalizeRules({ numberingStep: 500 }).numberingStep], [4, 1, 100]);
});

test('split keeps extensions, dot-files and folders', () => {
  assert.deepEqual(splitName('photo.jpg', false, false), ['photo', '.jpg']);
  assert.deepEqual(splitName('a.tar.gz', false, false), ['a.tar', '.gz']);
  assert.deepEqual(splitName('.gitignore', false, false), ['.gitignore', '']);
  assert.deepEqual(splitName('Folder.v2', true, false), ['Folder.v2', '']);
  assert.deepEqual(splitName('photo.jpg', false, true), ['photo.jpg', '']);
});

test('pipeline: find/replace → prefix + suffix → numbering (same cases as Rust)', () => {
  const items = [item('photo.jpg'), item('Photo-2.JPG'), item('notes.md')];
  let rules = r({ find: 'photo', replace: 'img' });
  assert.deepEqual(names(items, rules), ['img.jpg', 'img-2.JPG', 'notes.md'], 'case-insensitive by default');
  rules = { ...rules, caseSensitive: true };
  assert.deepEqual(names(items, rules), ['img.jpg', 'Photo-2.JPG', 'notes.md']);
  rules = { ...rules, prefix: '2026_', suffix: '_v' };
  assert.equal(names(items, rules)[0], '2026_img_v.jpg');
  rules = { ...rules, numberingEnabled: true, numberingStart: 9, numberingStep: 2 };
  assert.deepEqual(names(items, rules), ['2026_img_v_09.jpg', '2026_Photo-2_v_11.JPG', '2026_notes_v_13.md']);
  rules = { ...rules, numberingMode: 'replace', numberingPad: 3 };
  assert.deepEqual(names(items, rules), ['File_009.jpg', 'File_011.JPG', 'File_013.md']);
  rules = { ...rules, numberingTemplate: 'Trip-' };
  assert.equal(names(items, rules)[0], 'Trip-009.jpg', 'a template without {n} gets the number appended');
  rules = { ...rules, numberingPad: 9 };
  assert.equal(names(items, rules)[0], 'Trip-0009.jpg', 'pad clamps to 4');
});

test('regex vs literal replacement', () => {
  const items = [item('IMG_1234.jpg'), item('IMG_0042.jpg')];
  assert.deepEqual(names(items, r({ find: 'IMG_(\\d+)', replace: 'Shot $1', useRegex: true })), ['Shot 1234.jpg', 'Shot 0042.jpg']);
  assert.equal(names(items, r({ find: 'IMG_', replace: '$1-' }))[0], '$1-1234.jpg', 'plain mode never expands $1');
  assert.equal(names(items, r({ find: 'IMG_', replace: '$&!' }))[0], '$&!1234.jpg');
  assert.equal(names(items, r({ find: '.', replace: '_' }))[0], 'IMG_1234.jpg', 'plain "." is literal (stem has none)');
  const bad = plan(items, r({ find: '(', useRegex: true }));
  assert.ok(bad.error && !canApply(bad), 'invalid regex blocks Apply');
  assert.ok(compileFind(r({ find: '(', useRegex: true })).error);
  assert.equal(names(items, r({ find: 'jpg', replace: 'png', useRegex: true, includeExt: true }))[0], 'IMG_1234.png');
  assert.equal(names([item('a.b.c')], r({ find: 'b', replace: 'X' }))[0], 'a.X.c');
});

test('validation flags every bad name (same table as Rust)', () => {
  for (const [name, issue] of [
    ['', 'empty'],
    ['   ', 'empty'],
    ['a.', 'trailingDotOrSpace'],
    ['a ', 'trailingDotOrSpace'],
    ['a:b', 'illegalChars'],
    ['a|b', 'illegalChars'],
    ['a\u0001b', 'illegalChars'],
    ['con', 'reserved'],
    ['NUL.txt', 'reserved'],
    ['com1.tar.gz', 'reserved'],
    ['LPT9', 'reserved'],
    ['a'.repeat(256), 'tooLong'],
  ]) {
    assert.equal(nameIssue(name), issue, JSON.stringify(name));
  }
  for (const ok of ['COM0', 'COM10', 'console.txt', 'AUXILIARY', 'LPT', '.env', 'a b.txt']) assert.equal(nameIssue(ok), null, ok);
  assert.ok(isReservedName('prn ') && !isReservedName('prnx'));
  for (const i of ISSUES) {
    for (const lang of ['zh-CN', 'en-US']) assert.notEqual(createTranslator(lang)(`ren.issue.${i}`), `ren.issue.${i}`, `${lang} ${i}`);
  }
});

test('duplicates, disk collisions and in-batch shifts', () => {
  const items = [item('a.txt'), item('b.txt'), item('c.txt')];
  const dup = plan(items, r({ find: '[ab]', replace: 'Z', useRegex: true }));
  assert.deepEqual(dup.rows.map((x) => x.issue), ['duplicate', 'duplicate', null], 'case-insensitive duplicates');
  assert.equal(dup.conflicts, 2);
  assert.ok(!canApply(dup));
  const disk = plan(items, r({ find: 'c', replace: 'taken' }), { [DIR]: ['a.txt', 'b.txt', 'c.txt', 'taken.txt'] });
  assert.equal(disk.rows[2].issue, 'existsOnDisk');
  // 1→2, 2→3, 3→4: targets freed by the batch itself are fine.
  const shifted = [item('1.txt'), item('2.txt'), item('3.txt')];
  const shift = plan(shifted, r({ numberingEnabled: true, numberingMode: 'replace', numberingTemplate: '{n}', numberingPad: 1, numberingStart: 2 }), { [DIR]: ['1.txt', '2.txt', '3.txt'] });
  assert.deepEqual(shift.rows.map((x) => x.to), ['2.txt', '3.txt', '4.txt']);
  assert.ok(shift.rows.every((x) => !x.issue) && canApply(shift));
  // Case-only rename of an item onto itself.
  const caseOnly = plan([item('readme.md'), item('x.md')], r({ find: 'readme', replace: 'README', caseSensitive: true }), { [DIR]: ['readme.md', 'x.md'] });
  assert.deepEqual([caseOnly.rows[0].to, caseOnly.rows[0].issue, caseOnly.changed], ['README.md', null, 1]);
  // Same names in two different folders are not duplicates.
  const two = plan([item('a.txt', false, 'C:\\p'), item('a.txt', false, 'C:\\q')], r({ prefix: 'x-' }));
  assert.equal(two.conflicts, 0);
  const none = plan(items, r({}));
  assert.deepEqual([none.changed, none.conflicts, canApply(none)], [0, 0, false], 'nothing to rename');
});

test('header folder summary', () => {
  assert.deepEqual(batchFolder([item('a'), item('b')]), { name: 'x' });
  assert.deepEqual(batchFolder([item('a', false, 'C:\\p'), item('b', false, 'D:\\q')]), { many: 2 });
});

test('rename + capsule strings: both languages, same placeholders', () => {
  const keys = Object.keys(DICTS['zh-CN']).filter((k) => k.startsWith('ren.') || ['act.batchRename', 'act.batchRenameSub'].includes(k));
  assert.ok(keys.length >= 43, `${keys.length} keys`);
  for (const k of keys) {
    assert.ok(DICTS['en-US'][k], `en-US ${k}`);
    assert.deepEqual(placeholders(DICTS['en-US'][k]), placeholders(DICTS['zh-CN'][k]), k);
  }
  assert.equal(createTranslator('zh-CN')('act.batchRename', { n: 6 }), '批量重命名 (6 项)');
  assert.equal(createTranslator('en-US')('act.batchRename', { n: 6 }), 'Batch Rename (6)');
});
