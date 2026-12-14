/**
 * v4.2-Step 2: pure helpers for the QuickLook previewer (no DOM, no deps).
 *
 * `parseMarkdown` turns Markdown into a small structured AST that the view
 * renders as plain React elements — raw HTML in the source stays literal text
 * and links are inert labels, so nothing is ever injected or executed.
 */

// ── Markdown → safe AST ────────────────────────────────────────────────────

/** Inline AST: text / strong / em / code / link (children are inline nodes). */
export function parseInline(src) {
  const out = [];
  let buf = '';
  const flush = () => {
    if (buf) out.push({ type: 'text', text: buf });
    buf = '';
  };
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    if (c === '\\' && i + 1 < src.length && /[\\`*_[\]()#!>-]/.test(src[i + 1])) {
      buf += src[i + 1];
      i += 2;
      continue;
    }
    if (c === '`') {
      const end = src.indexOf('`', i + 1);
      if (end > i) {
        flush();
        out.push({ type: 'code', text: src.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }
    if ((c === '*' || c === '_') && src[i + 1] === c) {
      const end = src.indexOf(c + c, i + 2);
      if (end > i + 2) {
        flush();
        out.push({ type: 'strong', children: parseInline(src.slice(i + 2, end)) });
        i = end + 2;
        continue;
      }
    }
    if (c === '*' || (c === '_' && !/\w/.test(src[i - 1] ?? ''))) {
      const end = src.indexOf(c, i + 1);
      if (end > i + 1 && src[i + 1] !== ' ') {
        flush();
        out.push({ type: 'em', children: parseInline(src.slice(i + 1, end)) });
        i = end + 1;
        continue;
      }
    }
    if (c === '[') {
      const m = /^\[([^\]]*)\]\(([^)\s]*)(?:\s+"[^"]*")?\)/.exec(src.slice(i));
      if (m) {
        flush();
        out.push({ type: 'link', url: m[2], children: parseInline(m[1]) });
        i += m[0].length;
        continue;
      }
    }
    buf += c;
    i += 1;
  }
  flush();
  return out;
}

const FENCE = /^\s{0,3}(```+|~~~+)\s*([\w+#.-]*)/;
const HEADING = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const HR = /^\s{0,3}([-*_])(\s*\1){2,}\s*$/;
const BULLET = /^\s*[-*+]\s+(.*)$/;
const ORDERED = /^\s*(\d{1,9})[.)]\s+(.*)$/;
const QUOTE = /^\s{0,3}>\s?(.*)$/;

/**
 * Block AST: heading{level 1–3, children} · paragraph{children} ·
 * code{lang, text} · list{ordered, start, items: children[]} · quote{blocks} · hr.
 * Headings `####`+ render at level 3.
 */
export function parseMarkdown(text) {
  const lines = String(text ?? '').replace(/\r\n?/g, '\n').split('\n');
  const blocks = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i += 1;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      const body = [];
      i += 1;
      while (i < lines.length && !lines[i].trimStart().startsWith(fence[1])) body.push(lines[i++]);
      i += 1;
      blocks.push({ type: 'code', lang: fence[2].toLowerCase(), text: body.join('\n') });
      continue;
    }
    const h = HEADING.exec(line);
    if (h) {
      blocks.push({ type: 'heading', level: Math.min(h[1].length, 3), children: parseInline(h[2]) });
      i += 1;
      continue;
    }
    if (HR.test(line)) {
      blocks.push({ type: 'hr' });
      i += 1;
      continue;
    }
    if (QUOTE.test(line)) {
      const body = [];
      while (i < lines.length && QUOTE.test(lines[i])) body.push(QUOTE.exec(lines[i++])[1]);
      blocks.push({ type: 'quote', blocks: parseMarkdown(body.join('\n')) });
      continue;
    }
    const ordered = ORDERED.exec(line);
    if (BULLET.test(line) || ordered) {
      const isOrdered = !!ordered;
      const re = isOrdered ? ORDERED : BULLET;
      const items = [];
      while (i < lines.length && re.test(lines[i])) {
        const m = re.exec(lines[i++]);
        let item = isOrdered ? m[2] : m[1];
        // Lazy continuation lines (indented, not a new item).
        while (i < lines.length && /^\s{2,}\S/.test(lines[i]) && !BULLET.test(lines[i]) && !ORDERED.test(lines[i])) item += ` ${lines[i++].trim()}`;
        const task = /^\[([ xX])\]\s+(.*)$/.exec(item);
        items.push(task ? { checked: task[1] !== ' ', children: parseInline(task[2]) } : { checked: null, children: parseInline(item) });
      }
      blocks.push({ type: 'list', ordered: isOrdered, start: isOrdered ? Number(ordered[1]) : 1, items });
      continue;
    }
    const para = [];
    while (i < lines.length && lines[i].trim() && !FENCE.test(lines[i]) && !HEADING.test(lines[i]) && !HR.test(lines[i]) && !QUOTE.test(lines[i]) && !BULLET.test(lines[i]) && !ORDERED.test(lines[i])) {
      para.push(lines[i++].trim());
    }
    blocks.push({ type: 'paragraph', children: parseInline(para.join(' ')) });
  }
  return blocks;
}

/** Plain text of an inline AST (tests, aria labels). */
export const inlineText = (nodes) => nodes.map((n) => (n.text != null ? n.text : inlineText(n.children ?? []))).join('');

// ── code tokenizer ─────────────────────────────────────────────────────────

const KW = {
  js: 'const let var function return if else for while do switch case break continue new class extends import export from default async await try catch finally throw typeof instanceof in of this null undefined true false yield static get set',
  rust: 'fn let mut pub use mod struct enum impl trait for while loop if else match return self Self super crate const static unsafe async await move where as ref dyn true false type in break continue',
  python: 'def class return if elif else for while in not and or is import from as with try except finally raise lambda None True False pass break continue yield global nonlocal async await self',
  c: 'int char float double void long short unsigned signed struct union enum typedef static const return if else for while do switch case break continue sizeof include define class public private protected virtual new delete namespace using template typename true false null nullptr bool string var func package interface go defer import val fun',
  shell: 'if then else elif fi for in do done while case esac function return local export echo set unset param begin process end foreach',
  sql: 'select from where insert into values update set delete create table drop alter index join left right inner outer on group by order having limit as and or not null primary key distinct union',
  css: 'important media import from to',
  yaml: 'true false null yes no on off',
  toml: 'true false',
};
KW.ts = `${KW.js} interface type enum implements private public protected readonly declare namespace abstract as keyof never unknown any string number boolean void`;
KW.html = '';
KW.xml = '';
const KEYWORDS = Object.fromEntries(Object.entries(KW).map(([k, v]) => [k, new Set(v.split(' ').filter(Boolean))]));
const LINE_COMMENT = { js: '//', ts: '//', rust: '//', c: '//', css: null, python: '#', shell: '#', yaml: '#', toml: '#', sql: '--' };
const CASE_INSENSITIVE = new Set(['sql', 'shell']);

/** Tokens of one line: [{ t: comment | string | keyword | number | tag | plain, v }]. */
export function tokenizeLine(line, langHint = 'plain') {
  const lang = langHint in KEYWORDS || langHint === 'html' || langHint === 'xml' ? langHint : 'plain';
  if (lang === 'plain' || line.length > 2000) return [{ t: 'plain', v: line }];
  const out = [];
  const push = (t, v) => {
    if (!v) return;
    const last = out[out.length - 1];
    if (last && last.t === t) last.v += v;
    else out.push({ t, v });
  };
  if (lang === 'html' || lang === 'xml') {
    const re = /(<!--.*?(?:-->|$))|(<\/?[\w:.-]+)|("[^"]*"|'[^']*')|(\/?>)/g;
    let at = 0;
    for (const m of line.matchAll(re)) {
      push('plain', line.slice(at, m.index));
      push(m[1] ? 'comment' : m[2] || m[4] ? 'tag' : 'string', m[0]);
      at = m.index + m[0].length;
    }
    push('plain', line.slice(at));
    return out;
  }
  const lc = LINE_COMMENT[lang];
  const kw = KEYWORDS[lang];
  let i = 0;
  while (i < line.length) {
    const rest = line.slice(i);
    if ((lc && rest.startsWith(lc)) || ((lang === 'css' || lang === 'c' || lang === 'js' || lang === 'ts' || lang === 'rust') && rest.startsWith('/*'))) {
      const end = rest.startsWith('/*') ? rest.indexOf('*/', 2) : -1;
      const len = end >= 0 ? end + 2 : rest.length;
      push('comment', rest.slice(0, len));
      i += len;
      continue;
    }
    const q = line[i];
    if (q === '"' || q === "'" || (q === '`' && (lang === 'js' || lang === 'ts' || lang === 'shell'))) {
      let j = i + 1;
      while (j < line.length && line[j] !== q) j += line[j] === '\\' ? 2 : 1;
      push('string', line.slice(i, Math.min(j + 1, line.length)));
      i = j + 1;
      continue;
    }
    const num = /^(?:0x[\da-fA-F_]+|\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?)/.exec(rest);
    if (num && !/[\w$]/.test(line[i - 1] ?? '')) {
      push('number', num[0]);
      i += num[0].length;
      continue;
    }
    const word = /^[A-Za-z_$][\w$-]*/.exec(rest);
    if (word) {
      const w = word[0].replace(/-+$/, '');
      const key = CASE_INSENSITIVE.has(lang) ? w.toLowerCase() : w;
      push(kw.has(key) ? 'keyword' : 'plain', w);
      i += w.length;
      continue;
    }
    push('plain', q);
    i += 1;
  }
  return out;
}

// ── zoom / keys / labels ───────────────────────────────────────────────────

export const MIN_ZOOM = 0.25;
export const MAX_ZOOM = 5;
export const clampZoom = (z) => (Number.isFinite(z) ? Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, z)) : 1);
/** One wheel notch: ×1.15 in, ÷1.15 out. */
export const wheelZoom = (z, deltaY) => clampZoom(deltaY < 0 ? z * 1.15 : z / 1.15);
export const zoomLabel = (z) => (z == null ? 'Fit' : `${Math.round(z * 100)}%`);

/** Kinds whose content scrolls vertically: Up / Down scroll, Left / Right step. */
export const SCROLLING_KINDS = new Set(['text', 'archive', 'folder']);

/** Sibling step for a key (-1 / +1), or 0 when the key is not a step key here. */
export function stepForKey(key, kind) {
  if (key === 'ArrowLeft') return -1;
  if (key === 'ArrowRight') return 1;
  if (SCROLLING_KINDS.has(kind)) return 0;
  if (key === 'ArrowUp') return -1;
  if (key === 'ArrowDown') return 1;
  return 0;
}

/** Header actions for a payload, in display order. */
export function quickLookActions(p) {
  const a = [];
  if (p.kind === 'archive') a.push('extract');
  if (p.kind === 'media' && p.canPlayInMiniPlayer) a.push('playInMiniPlayer');
  if (p.kind === 'text' && p.text != null) a.push('copyText');
  a.push('reveal', 'open');
  return a;
}
