// v4.2-Step 1: pure batch-rename model — a 1:1 mirror of Rust
// `batch_rename::{apply_rules, name_issue, plan}` for the live preview. Rust
// re-validates against the real file system before renaming, so the preview
// can never authorise anything on its own.

export const DEFAULT_RULES = Object.freeze({
  find: '',
  replace: '',
  useRegex: false,
  caseSensitive: false,
  prefix: '',
  suffix: '',
  numberingEnabled: false,
  numberingMode: 'append',
  numberingTemplate: '',
  numberingStart: 1,
  numberingPad: 2,
  numberingStep: 1,
  includeExt: false,
});

export const MAX_NAME_LEN = 255;
export const ISSUES = ['empty', 'trailingDotOrSpace', 'illegalChars', 'reserved', 'tooLong', 'duplicate', 'existsOnDisk'];

export const defaultTemplate = (mode) => (mode === 'replace' ? 'File_{n}' : '{name}_{n}');

const clamp = (v, lo, hi, dflt) => {
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) ? Math.min(hi, Math.max(lo, n)) : dflt;
};

/** Rules as Rust will deserialize them (numbers clamped like the Rust side). */
export function normalizeRules(r = {}) {
  const x = { ...DEFAULT_RULES, ...r };
  return {
    ...x,
    numberingMode: x.numberingMode === 'replace' ? 'replace' : 'append',
    numberingStart: clamp(x.numberingStart, 0, 4_294_967_295, 1),
    numberingPad: clamp(x.numberingPad, 1, 4, 2),
    numberingStep: clamp(x.numberingStep, 1, 100, 1),
  };
}

/** `name` → [stem, ext-with-dot]. Folders, dot-files and includeExt keep the whole name. */
export function splitName(name, isDir, includeExt) {
  if (isDir || includeExt) return [name, ''];
  const i = name.lastIndexOf('.');
  return i > 0 ? [name.slice(0, i), name.slice(i)] : [name, ''];
}

const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** `{ re }` (null = no Find step) or `{ error }` for an invalid pattern. */
export function compileFind(rules) {
  if (!rules.find) return { re: null };
  try {
    return { re: new RegExp(rules.useRegex ? rules.find : escapeRe(rules.find), rules.caseSensitive ? 'gu' : 'giu') };
  } catch (e) {
    return { error: String(e?.message || e) };
  }
}

export const padNumber = (n, pad) => String(n).padStart(clamp(pad, 1, 4, 2), '0');

/** The new name of item `index` (0-based, selection order). */
export function applyRules(name, isDir, index, rules, re) {
  const [stem, ext] = splitName(name, isDir, rules.includeExt);
  let s = stem;
  if (re) {
    re.lastIndex = 0;
    // Plain text: the replacement is literal (`$1` stays `$1`).
    s = rules.useRegex ? stem.replace(re, rules.replace) : stem.replace(re, () => rules.replace);
  }
  s = `${rules.prefix}${s}${rules.suffix}`;
  if (rules.numberingEnabled) {
    const step = clamp(rules.numberingStep, 1, 100, 1);
    const num = padNumber(clamp(rules.numberingStart, 0, 4_294_967_295, 1) + step * index, rules.numberingPad);
    const tpl = rules.numberingTemplate.trim() ? rules.numberingTemplate : defaultTemplate(rules.numberingMode);
    const withName = tpl.split('{name}').join(s);
    s = withName.includes('{n}') ? withName.split('{n}').join(num) : `${withName}${num}`;
  }
  return `${s}${ext}`;
}

const RESERVED = new Set(['CON', 'PRN', 'AUX', 'NUL']);

/** Windows device names (`CON`, `COM1`, `lpt9.txt` …) — the part before the first dot. */
export function isReservedName(name) {
  const base = name.split('.')[0].trimEnd().toUpperCase();
  return RESERVED.has(base) || /^(COM|LPT)[1-9]$/.test(base);
}

/** Per-name problems that do not depend on other names (Rust `name_issue`). */
export function nameIssue(name) {
  if (!name.trim() || name === '.' || name === '..') return 'empty';
  if (/[\\/:*?"<>|\u0000-\u001f]/.test(name)) return 'illegalChars';
  if (name.endsWith('.') || name.endsWith(' ')) return 'trailingDotOrSpace';
  if (isReservedName(name)) return 'reserved';
  if (name.length > MAX_NAME_LEN) return 'tooLong';
  return null;
}

const fold = (s) => s.toLowerCase();

/**
 * Preview + validation. `siblings` = `{ [parentDir]: lower-cased names on disk }`.
 * → `{ rows: [{ from, to, changed, issue }], error, changed, conflicts }`.
 */
export function plan(items, rawRules, siblings = {}) {
  const rules = normalizeRules(rawRules);
  const { re, error } = compileFind(rules);
  if (error) return { rows: items.map((it) => ({ from: it.name, to: it.name, changed: false, issue: null })), error, changed: 0, conflicts: 0 };
  const rows = items.map((it, i) => {
    const to = applyRules(it.name, it.isDir, i, rules, re);
    return { from: it.name, to, changed: to !== it.name, issue: null };
  });
  const sources = new Map();
  for (const it of items) {
    const d = fold(it.parentDir);
    if (!sources.has(d)) sources.set(d, new Set());
    sources.get(d).add(fold(it.name));
  }
  const seen = new Map();
  items.forEach((it, i) => {
    const k = `${fold(it.parentDir)}\u0000${fold(rows[i].to)}`;
    seen.set(k, (seen.get(k) ?? 0) + 1);
  });
  const onDisk = new Map(Object.entries(siblings).map(([d, names]) => [fold(d), new Set(names.map(fold))]));
  items.forEach((it, i) => {
    const row = rows[i];
    if (!row.changed) return;
    const d = fold(it.parentDir);
    const to = fold(row.to);
    row.issue =
      nameIssue(row.to) ??
      ((seen.get(`${d}\u0000${to}`) ?? 0) > 1 ? 'duplicate' : null) ??
      (!sources.get(d)?.has(to) && onDisk.get(d)?.has(to) ? 'existsOnDisk' : null);
  });
  return { rows, error: null, changed: rows.filter((r) => r.changed).length, conflicts: rows.filter((r) => r.issue).length };
}

/** Apply is possible: something changes, no conflicts, a valid pattern. */
export const canApply = (p) => !p.error && p.changed > 0 && p.conflicts === 0;

/** The common folder name for the header (`Pictures`, or `3 folders`). */
export function batchFolder(items) {
  const dirs = [...new Set(items.map((i) => i.parentDir))];
  if (dirs.length !== 1) return { many: dirs.length };
  return { name: dirs[0].replace(/[\\/]+$/, '').split(/[\\/]/).pop() || dirs[0] };
}
