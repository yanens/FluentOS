import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import './overlay.css';
import SmartCapsuleMenu from './SmartCapsuleMenu.jsx';
import CalendarFlyout from './CalendarFlyout.jsx';
import BatchRename from './BatchRename.jsx';
import QuickLook from './QuickLook.jsx';
import { plan as renamePlan } from './batchRenameLogic.js';
import { todayStr } from '../calendar/holidays.js';
import { createTranslator } from '../i18n/index.js';

const IS_TAURI = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
const EVT = { open: 'context-overlay-open', closed: 'context-overlay-closed', thumb: 'context-overlay-thumb', calendar: 'calendar-flyout-open', regions: 'calendar-regions', rename: 'batch-rename-open', qlOpen: 'quicklook-open', qlUpdate: 'quicklook-update' };
const PARAMS = new URLSearchParams(typeof window !== 'undefined' ? window.location.search : '');

// ── browser preview: sample payloads for every context kind ────────────────
const NOW = Date.now();
const SAMPLE_ARCHIVER = { compressBy: '7-Zip', compressExt: '7z', extractBy: '7-Zip', extractExts: ['zip', '7z', 'rar', 'tar', 'tar.gz', 'tgz', 'tar.xz', 'txz', 'xz'] };
const SAMPLE_BASE = { lang: 'zh-CN', pinned: false, hasClipboardFiles: true, textCopyable: false, imageCopyable: false, editors: [], vscode: true, nativeMenu: true, acrylic: false, thumb: null, archiver: SAMPLE_ARCHIVER };
const sampleFile = (name, kind, extra = {}) => ({
  ...SAMPLE_BASE,
  count: 1,
  kind,
  target: { type: 'files', paths: [`C:\\Users\\you\\Pictures\\${name}`], parentDir: 'C:\\Users\\you\\Pictures', source: { type: 'explorer' } },
  primary: { name, path: `C:\\Users\\you\\Pictures\\${name}`, isDir: kind === 'folder', ext: name.split('.').pop(), size: 1_840_000, modifiedMs: NOW - 12 * 60_000 },
  ...extra,
});
const SAMPLES = {
  image: sampleFile('Brand-Portrait.png', 'image', {
    imageCopyable: true,
    editors: ['Adobe Photoshop 2025', 'GIMP 2.10', 'Paint', 'Photos', 'Snipping Tool'].map((name, i) => ({ id: `e${i}`, name, icon: null })),
  }),
  archive: sampleFile('design-system.zip', 'archive', {
    archive: { format: 'zip', layout: { type: 'looseRoot', count: 18, filesOnly: true }, entries: 18, unsafeEntry: null, subtitle: '18 个文件 · 解压到 design-system/' },
  }),
  archive7z: sampleFile('Release-Assets.7z', 'archive', {
    archive: { format: 'sevenZ', layout: { type: 'singleRootFolder', name: 'Release-Assets' }, entries: 42, unsafeEntry: null, subtitle: '1 个文件夹 · 直接解压' },
  }),
  folder: sampleFile('Projects', 'folder', { pinned: true }),
  text: sampleFile('Roadmap-Q1.md', 'text', { textCopyable: true, customActions: [{ id: 'ca-1', label: '用 Cursor 打开', icon: null }, { id: 'ca-2', label: '用 Typora 打开', icon: null }] }),
  exe: sampleFile('Setup-2.4.1.exe', 'other', { elevatable: true }),
  media: sampleFile('Lecture 03.mp4', 'other', { canPlayInMiniPlayer: true }),
  multi: { ...sampleFile('a.png', 'multi'), count: 4, primary: null },
  desktop: { ...SAMPLE_BASE, count: 0, kind: 'empty', primary: null, target: { type: 'desktopEmpty', dir: 'C:\\Users\\you\\Desktop' } },
  desktopHidden: { ...SAMPLE_BASE, count: 0, kind: 'empty', primary: null, desktopIconsVisible: false, target: { type: 'desktopEmpty', dir: 'C:\\Users\\you\\Desktop' } },
};

/** Rust localizes archive subtitles; the preview mimics it per language. */
const SUBTITLES_EN = { '18 个文件 · 解压到 design-system/': '18 files · extract to design-system/', '1 个文件夹 · 直接解压': '1 folder · extract as is' };
const ZH_OF = Object.fromEntries(Object.entries(SUBTITLES_EN).map(([zh, en]) => [en, zh]));
const localizeSample = (p, lang) =>
  p.archive ? { ...p, lang, archive: { ...p.archive, subtitle: (lang === 'en-US' ? SUBTITLES_EN[p.archive.subtitle] : ZH_OF[p.archive.subtitle]) ?? p.archive.subtitle } } : { ...p, lang };

// ── browser preview: the calendar flyout with in-memory CRUD ───────────────
const shiftDay = (n) => {
  const d = new Date();
  d.setDate(d.getDate() + n);
  return todayStr(d);
};
// ── browser preview: v4.2-Step 2 QuickLook (7 kinds, mocked step / actions) ──
const QL_SVG = `data:image/svg+xml;utf8,${encodeURIComponent(
  '<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1000" viewBox="0 0 1600 1000"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#1e3a8a"/><stop offset="0.55" stop-color="#7c3aed"/><stop offset="1" stop-color="#f472b6"/></linearGradient></defs><rect width="1600" height="1000" fill="url(#g)"/><circle cx="1180" cy="330" r="190" fill="#fde68a" opacity="0.9"/><path d="M0 760 L380 470 L640 690 L960 420 L1600 820 L1600 1000 L0 1000 Z" fill="#0f172a" opacity="0.85"/></svg>',
)}`;
const QL_MD = '# FluentOS Roadmap\n\nShip **Spacebar QuickLook** with *zero* extra WebViews. Press `Space` again to close.\n\n## v4.2 milestones\n- [x] Explorer hygiene & batch rename\n- [x] Double-tap Left Ctrl drawer\n- [ ] Polish\n\n1. Preview images, text, archives\n2. Step with arrow keys\n\n> Links like [the spec](https://example.com/spec) are inert labels; <b>raw HTML</b> stays text.\n\n```rust\nfn main() {\n    let n = 42; // answer\n    println!("hi {n}");\n}\n```\n\n---\nDone.';
const QL_CODE = `// v4.2-Step 2: QuickLook payload builder (excerpt)
use std::path::Path;

/// Pure: the code highlighter's language.
pub fn lang_hint(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("md") => "markdown",
        Some("rs") => "rust",
        _ => "plain", // fallback
    }
}

const TEXT_MAX_BYTES: usize = 262_144;
let ratio = 0.62 * 1.5e2;
let label = "Spacebar QuickLook";`;
const QL_BASE = { lang: 'zh-CN', acrylic: false, parentDir: 'C:\\Users\\you\\Documents\\FluentOS', modifiedMs: NOW - 3 * 3600_000, canPlayInMiniPlayer: false, icon: null, mediaUrl: null, width: null, height: null, isVideo: false, text: null, truncated: false, langHint: null, lineCount: null, entries: [], totalEntries: 0, totalUncompressed: null, subtitle: null, children: [], totalChildren: 0 };
const qlFile = (name, kind, extra = {}) => ({ ...QL_BASE, name, kind, path: `${QL_BASE.parentDir}\\${name}`, ext: name.includes('.') ? name.split('.').pop().toLowerCase() : '', size: 0, ...extra });
const QL_SAMPLES = [
  qlFile('Aurora-Wallpaper.svg', 'image', { mediaUrl: QL_SVG, width: 1600, height: 1000, size: 2_480_000 }),
  qlFile('Roadmap-Q1.md', 'text', { text: QL_MD, langHint: 'markdown', lineCount: QL_MD.split('\n').length, size: QL_MD.length }),
  qlFile('quicklook.rs', 'text', { text: QL_CODE, langHint: 'rust', lineCount: QL_CODE.split('\n').length, size: QL_CODE.length, truncated: true }),
  qlFile('design-system.zip', 'archive', {
    size: 18_400_000,
    totalEntries: 214,
    totalUncompressed: 52_300_000,
    subtitle: '1 个文件夹 · 直接解压',
    entries: [
      { name: 'design-system', isDir: true, size: null },
      { name: 'design-system/tokens', isDir: true, size: null },
      { name: 'design-system/README.md', isDir: false, size: 4_210 },
      { name: 'design-system/tokens/colors.json', isDir: false, size: 18_944 },
      { name: 'design-system/icons/sprite.svg', isDir: false, size: 812_000 },
      { name: 'design-system/fonts/Inter-Variable.woff2', isDir: false, size: 344_000 },
    ],
  }),
  qlFile('Lecture 03.mp3', 'media', { size: 48_200_000, canPlayInMiniPlayer: true }),
  qlFile('Projects', 'folder', {
    ext: '',
    totalChildren: 42,
    children: [
      { name: 'FluentOS', isDir: true, size: null },
      { name: 'MiniDesk', isDir: true, size: null },
      { name: 'notes', isDir: true, size: null },
      { name: 'budget 2026.xlsx', isDir: false, size: 84_200 },
      { name: 'cover-letter.docx', isDir: false, size: 31_744 },
      { name: 'screenshot 2.png', isDir: false, size: 1_204_000 },
      { name: 'screenshot 10.png', isDir: false, size: 998_000 },
    ],
  }),
  qlFile('Setup-2.4.1.exe', 'generic', { size: 96_400_000 }),
];
const qlSample = (i, lang) => ({
  ...QL_SAMPLES[(i + QL_SAMPLES.length) % QL_SAMPLES.length],
  ...(QL_SAMPLES[(i + QL_SAMPLES.length) % QL_SAMPLES.length].kind === 'archive' && { subtitle: lang === 'en-US' ? '1 folder · extracts directly' : '1 个文件夹 · 直接解压' }),
  lang, token: Date.now(), index: (i + QL_SAMPLES.length) % QL_SAMPLES.length, totalSiblings: QL_SAMPLES.length });
const QL_SAMPLE_KEYS = ['image', 'markdown', 'code', 'archive', 'media', 'folder', 'generic'];
const qlPreview = { index: 0, set: null };
function mockQuickLook(cmd, args) {
  if (cmd === 'quicklook_step') {
    const next = Math.min(QL_SAMPLES.length - 1, Math.max(0, qlPreview.index + (args?.delta ?? 0)));
    qlPreview.set?.((cur) => (cur ? qlSample(next, cur.lang) : cur));
    qlPreview.index = next;
    return null;
  }
  if (cmd === 'quicklook_action') return args?.action === 'copyText' ? '已复制文本' : null;
  return undefined;
}

// ── browser preview: v4.2 batch rename (6 samples, mocked execute / undo) ──
const REN_DIR = 'C:\\Users\\you\\Pictures';
const renItem = (name, isDir = false) => ({ path: `${REN_DIR}\\${name}`, name, isDir, parentDir: REN_DIR });
const RENAME_ITEMS = [renItem('photo.jpg'), renItem('notes.md'), renItem('README.md'), renItem('Folder A', true), renItem('IMG_0042.png'), renItem('report-final.docx')];
const renameSample = (lang) => ({
  token: Date.now(),
  lang,
  acrylic: false,
  items: RENAME_ITEMS,
  // Already on disk: the batch itself plus two others (`file_01.jpg` collides in "Replace name" mode).
  siblings: { [REN_DIR]: [...RENAME_ITEMS.map((i) => i.name.toLowerCase()), 'file_01.jpg', 'archive.zip'] },
});
const mockRename = { applied: 0 };
function mockBatchRename(cmd, args) {
  if (cmd === 'batch_rename_execute') {
    if (mockRename.applied) throw new Error('已应用，请先撤销');
    const p = renamePlan(RENAME_ITEMS, args.rules, renameSample('zh-CN').siblings);
    if (p.error || p.conflicts) throw new Error(p.error || 'conflict');
    mockRename.applied = p.changed;
    return { renamed: p.changed, unchanged: RENAME_ITEMS.length - p.changed };
  }
  if (cmd === 'overlay_drag') return { ok: true }; // the preview has no window to move
  if (cmd === 'batch_rename_undo') {
    const n = mockRename.applied;
    if (!n) throw new Error('没有可撤销的重命名');
    mockRename.applied = 0;
    return n;
  }
  return undefined;
}

let mockSeq = 0;
const mockEvent = (date, title, extra = {}) => ({ id: `ev-mock-${++mockSeq}`, date, title, time: null, allDay: true, color: 'blue', note: '', done: false, createdMs: mockSeq, ...extra });
const MOCK_EVENTS = [
  mockEvent(shiftDay(0), '项目评审', { time: '14:30', allDay: false, color: 'purple', note: '会议室 B · 带上 Q4 数据' }),
  mockEvent(shiftDay(0), '健身', { color: 'emerald', done: true }),
  mockEvent(shiftDay(0), '给妈妈打电话', { time: '20:00', allDay: false, color: 'coral' }),
  mockEvent(shiftDay(0), '提交周报', { time: '09:30', allDay: false, color: 'amber' }),
  mockEvent(shiftDay(3), '牙医复诊', { time: '10:00', allDay: false, color: 'amber' }),
  mockEvent(shiftDay(10), '冬至聚餐', { color: 'coral' }),
];
const mockStore = { events: MOCK_EVENTS, regions: ['CN'] };
const calendarSample = (lang) => ({ token: Date.now(), lang, acrylic: false, enterFrom: 'right', events: mockStore.events, holidayOverrides: {}, holidayRegions: mockStore.regions });

function mockCalendar(cmd, args) {
  const s = mockStore;
  if (cmd === 'calendar_upsert_event') {
    const e = { ...args.event, title: String(args.event.title).trim().slice(0, 120), color: args.event.color || 'blue' };
    if (!e.title) throw new Error('请输入日程标题');
    const i = s.events.findIndex((x) => x.id && x.id === e.id);
    if (i >= 0) s.events = s.events.map((x, j) => (j === i ? { ...e, createdMs: x.createdMs } : x));
    else s.events = [...s.events, { ...e, id: `ev-${Date.now()}-${++mockSeq}`, createdMs: Date.now() }];
    return s.events;
  }
  if (cmd === 'calendar_toggle_event') {
    s.events = s.events.map((x) => (x.id === args.id ? { ...x, done: args.done } : x));
    return s.events;
  }
  if (cmd === 'calendar_delete_event') {
    s.events = s.events.filter((x) => x.id !== args.id);
    return s.events;
  }
  if (cmd === 'set_calendar_holiday_regions') {
    mockStore.regions = [...(args?.regions ?? [])];
    return { calendarHolidayRegions: mockStore.regions };
  }
  if (cmd === 'calendar_get_data') return { events: s.events, holidayOverrides: {} };
  return undefined;
}

let bridge = null;
function backend() {
  if (!bridge) {
    bridge = IS_TAURI
      ? Promise.all([import('@tauri-apps/api/core'), import('@tauri-apps/api/event')]).then(([core, event]) => ({ invoke: core.invoke, listen: event.listen }))
      : Promise.resolve({
          invoke: async (cmd, args) => {
            console.info('[overlay mock]', cmd, args);
            return mockCalendar(cmd, args) ?? mockBatchRename(cmd, args) ?? mockQuickLook(cmd, args) ?? null;
          },
          listen: async () => () => {},
        });
  }
  return bridge;
}

async function call(cmd, args) {
  try {
    return { ok: true, value: await (await backend()).invoke(cmd, args) };
  } catch (e) {
    console.warn(`[overlay] ${cmd} failed:`, e);
    return { ok: false, error: String(e?.message || e) };
  }
}

/**
 * `context-overlay` root. Hidden until Rust receives our measured height
 * (`context_overlay_ready`) — the window is then clamped to the monitor and
 * shown, so the capsule never flickers or clips.
 */
export default function ContextOverlay() {
  const previewCal = !IS_TAURI && PARAMS.get('mode') === 'calendar';
  const previewRen = !IS_TAURI && PARAMS.get('mode') === 'rename';
  const previewQl = !IS_TAURI && PARAMS.get('mode') === 'quicklook';
  const previewLang = PARAMS.get('lang') === 'en-US' ? 'en-US' : 'zh-CN';
  const [payload, setPayload] = useState(() => (IS_TAURI || previewCal || previewRen || previewQl ? null : localizeSample(SAMPLES.image, previewLang)));
  // v4.1: the calendar flyout (mutually exclusive with the capsule).
  const [cal, setCal] = useState(() => (previewCal ? calendarSample(previewLang) : null));
  // v4.2: the batch-rename dialog (mutually exclusive with both).
  const [ren, setRen] = useState(() => (previewRen ? renameSample(previewLang) : null));
  // v4.2-Step 2: QuickLook (mutually exclusive with all three).
  const [ql, setQl] = useState(() => (previewQl ? qlSample(Math.max(0, QL_SAMPLE_KEYS.indexOf(PARAMS.get('sample'))), previewLang) : null));
  qlPreview.set = setQl;
  if (ql && !IS_TAURI) qlPreview.index = ql.index;
  const qlRef = useRef(false);
  qlRef.current = ql != null;
  const [thumb, setThumb] = useState(null);
  const [opening, setOpening] = useState(0);
  const ref = useRef(null);
  const lastHeight = useRef(0);
  const tokenRef = useRef(null);
  const active = ql ?? ren ?? cal ?? payload;
  tokenRef.current = active?.token ?? null;

  const report = useCallback(() => {
    const el = ref.current;
    const token = tokenRef.current;
    if (!el || token == null) return;
    const h = Math.ceil(el.getBoundingClientRect().height);
    if (h === lastHeight.current) return;
    lastHeight.current = h;
    call('context_overlay_ready', { token, height: h });
  }, []);

  const openWith = useCallback((p) => {
    lastHeight.current = 0;
    // Synchronous render + layout even while the WebView is hidden.
    flushSync(() => {
      setCal(null);
      setRen(null);
      setQl(null);
      setPayload(p);
      setThumb(null);
      setOpening((n) => n + 1);
    });
  }, []);

  const openCalendar = useCallback((p) => {
    lastHeight.current = 0;
    flushSync(() => {
      setPayload(null);
      setRen(null);
      setQl(null);
      setCal(p);
      setOpening((n) => n + 1);
    });
  }, []);

  const openRename = useCallback((p) => {
    lastHeight.current = 0;
    mockRename.applied = 0;
    flushSync(() => {
      setPayload(null);
      setCal(null);
      setQl(null);
      setRen(p);
      setOpening((n) => n + 1);
    });
  }, []);

  const openQuickLook = useCallback((p) => {
    lastHeight.current = 0;
    flushSync(() => {
      setPayload(null);
      setCal(null);
      setRen(null);
      setQl(p);
      setOpening((n) => n + 1);
    });
  }, []);

  useEffect(() => {
    if (!IS_TAURI) return undefined;
    let alive = true;
    const offs = [];
    backend().then(async (b) => {
      offs.push(await b.listen(EVT.open, (e) => openWith(e.payload)));
      offs.push(await b.listen(EVT.calendar, (e) => openCalendar(e.payload)));
      offs.push(await b.listen(EVT.rename, (e) => openRename(e.payload)));
      offs.push(await b.listen(EVT.qlOpen, (e) => openQuickLook(e.payload)));
      // Stepping / icon updates swap the content in place (same window, no re-open).
      offs.push(await b.listen(EVT.qlUpdate, (e) => setQl((cur) => (cur && e.payload?.token === cur.token ? e.payload : cur))));
      offs.push(
        await b.listen(EVT.closed, () => {
          setPayload(null);
          setCal(null);
          setRen(null);
          setQl(null);
        }),
      );
      offs.push(await b.listen(EVT.regions, (e) => setCal((c) => (c ? { ...c, holidayRegions: Array.isArray(e.payload) ? e.payload : [] } : c))));
      offs.push(await b.listen(EVT.thumb, (e) => e.payload?.token === tokenRef.current && setThumb(e.payload.thumb)));
      if (!alive) offs.forEach((u) => u());
      const r = await call('get_context_payload');
      if (alive && r.ok && r.value) openWith(r.value);
    });
    return () => {
      alive = false;
      offs.forEach((u) => u());
    };
  }, [openWith, openCalendar, openRename, openQuickLook]);

  // Measure after every open, and whenever the content resizes.
  useLayoutEffect(() => {
    if (active) report();
  }, [active, opening, report]);
  useEffect(() => {
    const el = ref.current;
    if (!el) return undefined;
    const ro = new ResizeObserver(() => report());
    ro.observe(el);
    return () => ro.disconnect();
  }, [active != null, cal != null, ren != null, ql != null, report]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const key = (e) => {
      // QuickLook handles its own Esc (and hands focus back to Explorer).
      if (e.key === 'Escape' && !e.isComposing && !qlRef.current) {
        e.preventDefault();
        call('dismiss_context_overlay');
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, []);

  useEffect(() => {
    document.documentElement.classList.toggle('acrylic', !!active?.acrylic);
  }, [active?.acrylic]);

  const run = useCallback((action, arg) => {
    const token = tokenRef.current;
    if (token == null && IS_TAURI) return;
    call('execute_context_action', { token, action, arg: arg ?? null });
  }, []);


  return (
    <div className="overlay-root" onContextMenu={(e) => e.preventDefault()}>
      {!IS_TAURI && (
        <div className="overlay-mock-bar">
          {Object.keys(SAMPLES).map((k) => (
            <button key={k} onClick={() => openWith({ ...localizeSample(SAMPLES[k], active?.lang ?? previewLang), token: Date.now() })}>
              {k}
            </button>
          ))}
          <button data-cal onClick={() => openCalendar(calendarSample(active?.lang ?? previewLang))}>
            calendar
          </button>
          <button data-ren onClick={() => openRename(renameSample(active?.lang ?? previewLang))}>
            rename
          </button>
          {QL_SAMPLE_KEYS.map((k, i) => (
            <button key={k} data-ql={k} onClick={() => openQuickLook(qlSample(i, active?.lang ?? previewLang))}>
              ql:{k}
            </button>
          ))}
          <button
            data-lang
            onClick={() => {
              const next = active?.lang === 'en-US' ? 'zh-CN' : 'en-US';
              if (ql) openQuickLook(qlSample(ql.index, next));
              else if (ren) openRename(renameSample(next));
              else if (cal) openCalendar({ ...calendarSample(next), events: mockStore.events });
              else if (payload) openWith({ ...localizeSample(payload, next), token: Date.now() });
            }}
          >
            {active?.lang === 'en-US' ? '中文' : 'EN'}
          </button>
        </div>
      )}
      {payload && (
        <div ref={ref} key={opening} className="capsule" role="menu" aria-label={createTranslator(payload.lang)('cap.aria')}>
          <SmartCapsuleMenu payload={payload} thumb={thumb} onRun={run} />
        </div>
      )}
      {cal && (
        <div ref={ref} key={opening} className="cal-shell" role="dialog" aria-label={createTranslator(cal.lang)('cal.aria')}>
          <CalendarFlyout payload={cal} call={call} />
        </div>
      )}
      {ren && (
        <div ref={ref} key={opening} className="ren-shell" role="dialog" aria-label={createTranslator(ren.lang)('ren.title')}>
          <BatchRename payload={ren} call={call} />
        </div>
      )}
      {ql && (
        <div ref={ref} key={opening} className="ql-shell" data-preview={!IS_TAURI || undefined} role="dialog" aria-label={createTranslator(ql.lang)('ql.aria')}>
          <QuickLook payload={ql} call={call} />
        </div>
      )}
    </div>
  );
}
