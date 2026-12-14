import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseMarkdown, parseInline, inlineText, tokenizeLine, clampZoom, wheelZoom, zoomLabel, stepForKey, quickLookActions } from './quickLookLogic.js';
import { DICTS } from '../i18n/index.js';

test('markdown blocks: headings, lists, code fences, quotes, rules, paragraphs', () => {
  const md = '# Title\n\nSome **bold** and *it* text\ncontinues here.\n\n## Sub\n- one\n- two `x`\n\n1. first\n2. second\n\n```rust\nfn main() {}\n```\n\n> quoted\n> more\n\n---\n#### Deep\n- [x] done\n- [ ] todo';
  const b = parseMarkdown(md);
  assert.deepEqual(b.map((x) => x.type), ['heading', 'paragraph', 'heading', 'list', 'list', 'code', 'quote', 'hr', 'heading', 'list']);
  assert.equal(b[0].level, 1);
  assert.equal(inlineText(b[0].children), 'Title');
  assert.equal(inlineText(b[1].children), 'Some bold and it text continues here.');
  assert.deepEqual(b[1].children.map((n) => n.type), ['text', 'strong', 'text', 'em', 'text']);
  assert.equal(b[3].ordered, false);
  assert.deepEqual(b[3].items.map((it) => inlineText(it.children)), ['one', 'two x']);
  assert.equal(b[3].items[1].children[1].type, 'code');
  assert.equal(b[4].ordered, true);
  assert.equal(b[4].start, 1);
  assert.deepEqual(b[5], { type: 'code', lang: 'rust', text: 'fn main() {}' });
  assert.equal(inlineText(b[6].blocks[0].children), 'quoted more');
  assert.equal(b[8].level, 3, '#### renders at level 3');
  assert.deepEqual(b[9].items.map((i) => i.checked), [true, false]);
  assert.deepEqual(parseMarkdown('```\nunterminated\ncode'), [{ type: 'code', lang: '', text: 'unterminated\ncode' }]);
  assert.deepEqual(parseMarkdown(''), []);
});

test('markdown inline: links are inert data, raw HTML stays literal text', () => {
  const n = parseInline('see [docs](https://example.com/a) and <script>alert(1)</script> <img src=x onerror=y>');
  const link = n.find((x) => x.type === 'link');
  assert.equal(link.url, 'https://example.com/a');
  assert.equal(inlineText(link.children), 'docs');
  assert.ok(n.every((x) => ['text', 'link'].includes(x.type)));
  assert.ok(inlineText(n).includes('<script>alert(1)</script>'), 'kept as text, never parsed as HTML');
  assert.deepEqual(parseInline('a \\*not em\\* b'), [{ type: 'text', text: 'a *not em* b' }]);
  assert.deepEqual(parseInline('snake_case_name'), [{ type: 'text', text: 'snake_case_name' }], 'intraword underscores');
  assert.equal(parseInline('**bold `code`**')[0].children[1].type, 'code');
  const raw = parseMarkdown('<div onclick="x">hi</div>');
  assert.deepEqual(raw, [{ type: 'paragraph', children: [{ type: 'text', text: '<div onclick="x">hi</div>' }] }]);
});

test('QuickLook never uses dangerouslySetInnerHTML', () => {
  const src = readFileSync(new URL('./QuickLook.jsx', import.meta.url), 'utf8');
  assert.ok(!src.includes('dangerouslySetInnerHTML') && !src.includes('innerHTML'));
});

test('code tokenizer: comments, strings, keywords, numbers', () => {
  const t = tokenizeLine('const x = "hi"; // note 42', 'js');
  assert.deepEqual(t.filter((x) => x.t !== 'plain'), [
    { t: 'keyword', v: 'const' },
    { t: 'string', v: '"hi"' },
    { t: 'comment', v: '// note 42' },
  ]);
  assert.equal(t.map((x) => x.v).join(''), 'const x = "hi"; // note 42', 'lossless');
  const r = tokenizeLine('let n = 0x1F + 3.5e2; let s = "a\\"b";', 'rust');
  assert.deepEqual(r.filter((x) => x.t === 'number').map((x) => x.v), ['0x1F', '3.5e2']);
  assert.deepEqual(r.filter((x) => x.t === 'string').map((x) => x.v), ['"a\\"b"']);
  assert.deepEqual(tokenizeLine('def f(): # c', 'python').map((x) => x.t), ['keyword', 'plain', 'comment']);
  assert.ok(tokenizeLine('SELECT id FROM t -- x', 'sql').some((x) => x.t === 'keyword' && x.v === 'SELECT'));
  assert.ok(tokenizeLine('<a href="x">', 'html').some((x) => x.t === 'tag' && x.v === '<a'));
  assert.deepEqual(tokenizeLine('var2 = x1', 'js').filter((x) => x.t === 'number'), [], 'digits inside identifiers');
  assert.deepEqual(tokenizeLine('anything', 'plain'), [{ t: 'plain', v: 'anything' }]);
  assert.deepEqual(tokenizeLine('x', 'unknown-lang'), [{ t: 'plain', v: 'x' }]);
});

test('zoom clamps to 0.25–5 and keys step by kind', () => {
  assert.equal(clampZoom(0.1), 0.25);
  assert.equal(clampZoom(9), 5);
  assert.equal(clampZoom(1.5), 1.5);
  assert.equal(clampZoom(NaN), 1);
  assert.ok(wheelZoom(1, -100) > 1 && wheelZoom(1, 100) < 1);
  assert.equal(wheelZoom(5, -1), 5);
  assert.equal(zoomLabel(null), 'Fit');
  assert.equal(zoomLabel(1.5), '150%');
  for (const k of ['image', 'media', 'generic']) {
    assert.deepEqual(['ArrowLeft', 'ArrowUp', 'ArrowRight', 'ArrowDown'].map((key) => stepForKey(key, k)), [-1, -1, 1, 1], k);
  }
  for (const k of ['text', 'archive', 'folder']) {
    assert.deepEqual(['ArrowLeft', 'ArrowUp', 'ArrowRight', 'ArrowDown'].map((key) => stepForKey(key, k)), [-1, 0, 1, 0], k);
  }
  assert.equal(stepForKey('Enter', 'image'), 0);
  assert.deepEqual(quickLookActions({ kind: 'archive' }), ['extract', 'reveal', 'open']);
  assert.deepEqual(quickLookActions({ kind: 'media', canPlayInMiniPlayer: true }), ['playInMiniPlayer', 'reveal', 'open']);
  assert.deepEqual(quickLookActions({ kind: 'media', canPlayInMiniPlayer: false }), ['reveal', 'open']);
  assert.deepEqual(quickLookActions({ kind: 'text', text: 'x' }), ['copyText', 'reveal', 'open']);
});

test('ql.* / Step 2 strings: both languages, same placeholders; Left-Win strings gone', () => {
  const zh = DICTS['zh-CN'];
  const en = DICTS['en-US'];
  const keys = Object.keys(zh).filter((k) => k.startsWith('ql.') || ['set.doubleCtrl', 'set.doubleCtrlSub', 'set.quickLook', 'set.quickLookSub', 'set.legacyScancode', 'set.legacyScancodeBtn'].includes(k));
  assert.ok(keys.length >= 30, `${keys.length} keys`);
  const ph = (s) => (s.match(/\{\w+\}/g) ?? []).sort().join();
  for (const k of keys) {
    assert.equal(typeof en[k], 'string', k);
    assert.equal(ph(zh[k]), ph(en[k]), k);
  }
  for (const d of [zh, en]) for (const k of ['set.winKey', 'set.winKeySub']) assert.equal(d[k], undefined, k);
});
