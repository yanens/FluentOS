import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createTranslator } from '../i18n/index.js';
import {
  cardWidth,
  clampTime,
  clampVolume,
  cleanTitle,
  contentHeight,
  formatRate,
  formatTime,
  nextIndex,
  nextRate,
  nextRepeat,
  playerSummary,
  prevIndex,
  prevRestarts,
  progressPct,
  stepPlayable,
  timeAtFraction,
  MIN_H,
} from './playerLogic.js';

test('time formatting', () => {
  assert.equal(formatTime(0), '00:00');
  assert.equal(formatTime(7.9), '00:07');
  assert.equal(formatTime(187), '03:07');
  assert.equal(formatTime(3599), '59:59');
  assert.equal(formatTime(3600), '1:00:00');
  assert.equal(formatTime(3723), '1:02:03');
  assert.equal(formatTime(36000 + 61), '10:01:01');
  for (const bad of [NaN, -5, Infinity, undefined, null]) assert.equal(formatTime(bad), '00:00');
});

test('progress clamping and scrubbing', () => {
  assert.equal(clampTime(-3, 100), 0);
  assert.equal(clampTime(150, 100), 100);
  assert.equal(clampTime(42, NaN), 42, 'unknown duration only clamps at 0');
  assert.equal(progressPct(25, 100), 25);
  assert.equal(progressPct(250, 100), 100);
  assert.equal(progressPct(5, 0), 0);
  assert.equal(timeAtFraction(0.5, 200), 100);
  assert.equal(timeAtFraction(1.7, 200), 200);
  assert.equal(timeAtFraction(-1, 200), 0);
  assert.equal(clampVolume(1.04), 1);
  assert.equal(clampVolume(-0.2), 0);
  assert.equal(clampVolume(0.7 + 0.05), 0.75);
});

test('list / one / shuffle navigation', () => {
  assert.equal(nextIndex(3, 0, 'list'), 1);
  assert.equal(nextIndex(3, 2, 'list'), 0, 'list wraps');
  assert.equal(prevIndex(3, 0, 'list'), 2);
  assert.equal(nextIndex(3, 1, 'one', { auto: true }), 1, 'repeat-one replays on end');
  assert.equal(nextIndex(3, 1, 'one'), 2, 'manual next moves on');
  assert.equal(prevIndex(3, 1, 'one'), 0);
  // Shuffle never repeats the current track (when there is another).
  const seq = [0, 0.4, 0.99];
  for (const r of seq) {
    const i = nextIndex(4, 2, 'shuffle', { rng: () => r });
    assert.notEqual(i, 2);
    assert.ok(i >= 0 && i < 4);
  }
  assert.equal(nextIndex(1, 0, 'shuffle'), 0);
  assert.equal(nextIndex(0, 0, 'list'), -1);
  assert.equal(nextIndex(3, -1, 'list'), 0, 'nothing current → first');
  // Missing files are skipped.
  const tracks = [{ id: 'a' }, { id: 'b', missing: true }, { id: 'c' }];
  assert.equal(stepPlayable(tracks, 'a', 'list', 1), 2);
  assert.equal(stepPlayable(tracks, 'c', 'list', 1), 0);
  assert.equal(stepPlayable(tracks, 'c', 'list', -1), 0);
  assert.equal(stepPlayable([{ id: 'x', missing: true }], 'x', 'list', 1), -1);
  assert.equal(stepPlayable(tracks, 'a', 'one', 1, { auto: true }), 0);
  assert.ok(prevRestarts(3.5));
  assert.ok(!prevRestarts(2));
  assert.deepEqual(['list', 'one', 'shuffle'].map(nextRepeat), ['one', 'shuffle', 'list']);
});

test('playback rate cycling', () => {
  assert.deepEqual([0.75, 1, 1.25, 1.5, 2].map(nextRate), [1, 1.25, 1.5, 2, 0.75]);
  assert.equal(nextRate(1.1), 1, 'off-list rate resets');
  assert.equal(formatRate(1.25), '1.25x');
  assert.equal(formatRate(1), '1x');
});

test('filename title cleanup', () => {
  assert.equal(cleanTitle('01 - Artist_-_Song.mp3'), 'Artist - Song');
  assert.equal(cleanTitle('Movie.Name.2024.1080p.mp4'), 'Movie Name 2024 1080p');
  assert.equal(cleanTitle('Lecture 03 - Linear Algebra [1080p].webm'), 'Lecture 03 - Linear Algebra');
  assert.equal(cleanTitle(String.raw`C:\Music\晴天.flac`), '晴天');
  assert.equal(cleanTitle('v1.2 notes.mp3'), 'v1.2 notes', 'dots kept when words are spaced');
  assert.equal(cleanTitle('[tag].mp3'), '[tag]', 'never empties a title');
  assert.equal(cleanTitle('2024.mp3'), '2024');
});

test('card geometry reported to Rust', () => {
  assert.equal(cardWidth({ sizePreset: 'compact' }), 280);
  assert.equal(cardWidth({ sizePreset: 'standard' }), 340);
  assert.equal(cardWidth({ sizePreset: 'wide' }), 440);
  assert.equal(cardWidth({ sizePreset: 'wide', customWidth: 512 }), 512);
  assert.equal(cardWidth(null), 340);
  assert.equal(contentHeight({ kind: 'audio', width: 340 }), 148);
  assert.equal(contentHeight({ kind: 'audio', width: 340, playlistOpen: true }), 368);
  assert.equal(contentHeight({ kind: 'video', width: 340 }), 191, '16:9');
  assert.equal(contentHeight({ kind: 'video', width: 440, playlistOpen: true }), 248 + 220);
  assert.equal(contentHeight({ empty: true, width: 280 }), 150);
  assert.equal(contentHeight({ kind: 'video', width: 2400, playlistOpen: true }), 1570, 'tall but under MAX_H');
  assert.equal(contentHeight({ kind: 'video', width: 3840, playlistOpen: true }), 2160, 'clamped to MAX_H');
  assert.equal(MIN_H, 128);
});

test('settings summary in both languages', () => {
  const p = { enabled: true, edge: 'Right', sizePreset: 'standard', hotkeysEnabled: true };
  assert.equal(playerSummary(p, createTranslator('zh-CN')), '已启用 · 右键已开启');
  assert.equal(playerSummary(p, createTranslator('en-US')), 'Enabled · Context menu on');
  assert.equal(playerSummary({ ...p, showInContextMenu: false }, createTranslator('zh-CN')), '已启用 · 右键已关闭');
  assert.equal(playerSummary({ ...p, showInContextMenu: false }, createTranslator('en-US')), 'Enabled · Context menu off');
  assert.equal(playerSummary({ ...p, enabled: false }, createTranslator('zh-CN')), '已停用');
  assert.equal(playerSummary({ ...p, enabled: false }, createTranslator('en-US')), 'Disabled');
});

// ── v3.1-Polish 1: resize handles + Media Library ─────────────────────────
import { resizeHandles, matchesQuery, libraryTracks, libraryCounts, LIB_VIEWS } from './playerLogic.js';

test('resize handles skip the border flush with the screen edge', () => {
  assert.deepEqual(resizeHandles('Right'), ['n', 's', 'w', 'nw', 'sw']);
  assert.deepEqual(resizeHandles('Left'), ['n', 's', 'e', 'ne', 'se']);
  assert.deepEqual(resizeHandles('Top'), ['s', 'e', 'w', 'se', 'sw']);
  for (const edge of ['Left', 'Right', 'Top']) assert.equal(resizeHandles(edge).length, 5);
});

const LIB = {
  tracks: [
    { id: 'a', title: 'Linear Algebra Lecture 01.mp4', mediaKind: 'video', folder: 'Courses', ext: 'mp4' },
    { id: 'b', title: 'Café del Mar.mp3', mediaKind: 'audio', folder: 'Chill', ext: 'mp3' },
    { id: 'c', title: '01 - Night_Drive.flac', mediaKind: 'audio', folder: 'Synthwave', ext: 'flac' },
    { id: 'd', title: '晴天.mp3', mediaKind: 'audio', folder: '周杰伦', ext: 'mp3' },
  ],
  favoriteIds: ['b', 'zz'],
  playlists: [{ id: 'pl-1', name: 'Mix', trackIds: ['c', 'gone', 'a'] }],
};

test('library views filter by kind, favorites, queue and playlist order', () => {
  assert.deepEqual(LIB_VIEWS, ['all', 'audio', 'video', 'favorites', 'queue']);
  const ids = (list) => list.map((t) => t.id);
  assert.deepEqual(ids(libraryTracks(LIB, [], 'all')), ['a', 'b', 'c', 'd']);
  assert.deepEqual(ids(libraryTracks(LIB, [], 'audio')), ['b', 'c', 'd']);
  assert.deepEqual(ids(libraryTracks(LIB, [], 'video')), ['a']);
  assert.deepEqual(ids(libraryTracks(LIB, [], 'favorites')), ['b']);
  assert.deepEqual(ids(libraryTracks(LIB, [{ id: 'q', title: 'Q.mp3' }], 'queue')), ['q']);
  assert.deepEqual(ids(libraryTracks(LIB, [], 'pl-1')), ['c', 'a'], 'playlist order, dangling ids dropped');
  assert.deepEqual(ids(libraryTracks(LIB, [], 'pl-missing')), []);
  assert.deepEqual(ids(libraryTracks(null, null, 'all')), []);
});

test('search: terms, accents, folders, CJK and subsequence fuzz', () => {
  const ids = (q, view = 'all') => libraryTracks(LIB, [], view, q).map((t) => t.id);
  assert.deepEqual(ids(''), ['a', 'b', 'c', 'd']);
  assert.deepEqual(ids('cafe'), ['b'], 'accent-insensitive');
  assert.deepEqual(ids('NIGHT drive'), ['c'], 'all terms, case-insensitive, underscores cleaned');
  assert.deepEqual(ids('courses'), ['a'], 'parent folder name');
  assert.deepEqual(ids('周杰伦'), ['d']);
  assert.deepEqual(ids('晴'), ['d']);
  assert.deepEqual(ids('lnalg'), ['a'], 'subsequence');
  assert.deepEqual(ids('flac'), ['c'], 'extension');
  assert.deepEqual(ids('night', 'video'), []);
  assert.equal(matchesQuery({ title: 'Alpha' }, 'ah'), false, 'short queries are not fuzzed');
  assert.equal(matchesQuery({ title: 'Alpha' }, 'xyz'), false);
});

test('library counts', () => {
  assert.deepEqual(libraryCounts(LIB, [1, 2]), { all: 4, audio: 3, video: 1, favorites: 1, queue: 2 });
  assert.deepEqual(libraryCounts(undefined, undefined), { all: 0, audio: 0, video: 0, favorites: 0, queue: 0 });
});

// ── v3.1-Polish 2: hierarchical folder browsing ───────────────────────────
import { browseLibraryFolder } from './playerLogic.js';

const T = (id, path) => ({ id, title: path.split(/[\\/]/).pop().replace(/\.[^.]+$/, ''), path });
const TREE = [
  T('f', 'D:\\Media\\Music\\Focus.mp3'),
  T('r', 'D:\\Media\\Music\\Lo-Fi\\Rain.mp3'),
  T('n', 'd:/media/music/lo-fi/Night/Neon.mp3'),
  T('i', 'D:\\Media\\Music\\Courses\\Rust\\Intro.mp4'),
  T('l10', 'D:\\Media\\Music\\Courses\\Linear Algebra\\Lecture 10.mp4'),
  T('l2', 'D:\\Media\\Music\\Courses\\Linear Algebra\\Lecture 2.mp4'),
  T('a', 'D:\\Media\\Music\\Abba.mp3'),
  T('x', 'D:\\Media\\Music2\\Other.mp3'),
  T('v', 'D:\\Media\\Videos\\Kyoto.mp4'),
  { id: 'nopath', title: 'Loose' },
];

test('folder browser: direct subfolders + direct files, never flattened', () => {
  const b = browseLibraryFolder('D:\\Media\\Music', '', TREE);
  assert.deepEqual(b.breadcrumbs, [{ name: 'Music', relPath: '' }]);
  assert.deepEqual(
    b.subfolders.map((s) => [s.name, s.relPath, s.trackCount]),
    [
      ['Courses', 'Courses', 3],
      ['Lo-Fi', 'Lo-Fi', 2],
    ],
    'recursive counts; mixed-case separators fold into one folder',
  );
  assert.deepEqual(b.directTracks.map((x) => x.id), ['a', 'f'], 'only files right here, natural order');
  assert.ok(!b.directTracks.some((x) => x.id === 'x'), 'a sibling folder with the same prefix (Music2) is not inside');
  assert.deepEqual(b.subfolders[0].trackIds, ['l2', 'l10', 'i'], 'natural numeric order inside: Lecture 2 before Lecture 10');
  assert.deepEqual(b.allSubtreeIds, ['a', 'f', 'l2', 'l10', 'i', 'r', 'n'], 'Play All: files here, then each subfolder in natural order');
});

test('folder browser: subfolder navigation, breadcrumbs and path normalisation', () => {
  const b = browseLibraryFolder('d:/media/MUSIC/', 'Courses\\Linear Algebra', TREE);
  assert.deepEqual(b.breadcrumbs, [
    { name: 'MUSIC', relPath: '' },
    { name: 'Courses', relPath: 'Courses' },
    { name: 'Linear Algebra', relPath: 'Courses/Linear Algebra' },
  ]);
  assert.deepEqual(b.subfolders, []);
  assert.deepEqual(b.directTracks.map((x) => x.id), ['l2', 'l10']);
  const lofi = browseLibraryFolder('D:\\Media\\Music', 'Lo-Fi', TREE);
  assert.deepEqual(lofi.subfolders.map((s) => [s.name, s.relPath, s.trackIds]), [['Night', 'Lo-Fi/Night', ['n']]]);
  assert.deepEqual(lofi.directTracks.map((x) => x.id), ['r']);
  assert.deepEqual(lofi.subtree.map((e) => [e.track.id, e.relDir]), [['r', ''], ['n', 'Night']], 'search subtitles: relative subpath');
  assert.deepEqual(browseLibraryFolder('D:\\Media\\Music', 'Nope', TREE).allSubtreeIds, []);
  assert.deepEqual(browseLibraryFolder('D:\\Media\\Videos', '', TREE).directTracks.map((x) => x.id), ['v']);
  assert.deepEqual(browseLibraryFolder('D:\\Media\\Music', '', []).subfolders, []);
});

test('floating windows get all 8 resize handles', () => {
  assert.deepEqual(resizeHandles(null), ['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw']);
  assert.equal(resizeHandles('Right').length, 5);
});
