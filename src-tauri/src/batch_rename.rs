//! v4.2-Step 1: collision-safe batch rename (Smart Capsule → `OverlayMode::BatchRename`).
//!
//! * [`apply_rules`] is the pure rule pipeline, mirrored 1:1 by
//!   `src/overlay/batchRenameLogic.js` (live preview): Find & Replace (plain
//!   or regex, case toggle) → Prefix + Suffix → Numbering → re-attach the
//!   extension (the stem only, unless `includeExt`).
//! * [`plan`] validates every target name (empty, trailing dot / space,
//!   illegal or control characters, reserved device names, > 255 chars,
//!   case-insensitive duplicates inside the batch, names already taken on
//!   disk by something outside the batch) — any issue refuses the whole batch.
//! * [`execute`] is two-phase: every source first moves to a unique staging
//!   name (`.fluentos-ren-{pid}-{seq}-{i}`), then each staging name moves to
//!   its target, so cycles (`a ↔ b`), shifted sequences (`1→2, 2→3`) and
//!   case-only renames can never overwrite anything. Moves use
//!   `MoveFileExW` **without** `MOVEFILE_REPLACE_EXISTING` (a target that
//!   appears meanwhile fails instead of being replaced) and any failure rolls
//!   every completed step back.
//! * The last applied batch is kept in memory for one-click [`undo`].

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// Batches larger than this are refused (the preview stays responsive).
pub const MAX_ITEMS: usize = 2000;
/// NTFS component limit (UTF-16 units).
pub const MAX_NAME_LEN: usize = 255;
pub const STAGING_PREFIX: &str = ".fluentos-ren-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NumberingMode {
    /// `{name}_{n}`: keep the (edited) name, add a number.
    #[default]
    Append,
    /// `File_{n}`: the template replaces the name.
    Replace,
}

impl NumberingMode {
    pub fn default_template(self) -> &'static str {
        match self {
            NumberingMode::Append => "{name}_{n}",
            NumberingMode::Replace => "File_{n}",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RenameRules {
    pub find: String,
    pub replace: String,
    pub use_regex: bool,
    pub case_sensitive: bool,
    pub prefix: String,
    pub suffix: String,
    pub numbering_enabled: bool,
    pub numbering_mode: NumberingMode,
    /// `{name}` = the name so far, `{n}` = the padded number. Blank = the mode's default.
    pub numbering_template: String,
    pub numbering_start: u32,
    /// Zero-padding digits, clamped to `1..=4`.
    pub numbering_pad: u8,
    /// Clamped to `1..=100`.
    pub numbering_step: u32,
    /// Apply every rule to the full name (extension included).
    pub include_ext: bool,
}

impl Default for RenameRules {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            use_regex: false,
            case_sensitive: false,
            prefix: String::new(),
            suffix: String::new(),
            numbering_enabled: false,
            numbering_mode: NumberingMode::Append,
            numbering_template: String::new(),
            numbering_start: 1,
            numbering_pad: 2,
            numbering_step: 1,
            include_ext: false,
        }
    }
}

/// One selected entry (from the capsule payload).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameItem {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub parent_dir: String,
}

impl RenameItem {
    pub fn from_path(path: &str) -> Option<Self> {
        let p = Path::new(path);
        let name = p.file_name()?.to_string_lossy().into_owned();
        let parent_dir = p.parent()?.to_string_lossy().into_owned();
        Some(Self { path: path.to_string(), name, is_dir: p.is_dir(), parent_dir })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Issue {
    Empty,
    TrailingDotOrSpace,
    IllegalChars,
    Reserved,
    TooLong,
    Duplicate,
    ExistsOnDisk,
}

impl Issue {
    pub fn label(self) -> String {
        match self {
            Issue::Empty => crate::tr!("名称为空", "empty name"),
            Issue::TrailingDotOrSpace => crate::tr!("不能以点或空格结尾", "ends with a dot or space"),
            Issue::IllegalChars => crate::tr!("包含非法字符", "contains illegal characters"),
            Issue::Reserved => crate::tr!("Windows 保留名称", "reserved Windows name"),
            Issue::TooLong => crate::tr!("名称过长", "name too long"),
            Issue::Duplicate => crate::tr!("与本批次中的其他名称重复", "duplicates another new name"),
            Issue::ExistsOnDisk => crate::tr!("文件夹中已存在同名项目", "already exists in the folder"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRow {
    pub from: String,
    pub to: String,
    pub changed: bool,
    pub issue: Option<Issue>,
}

/// `name` → (stem, ext with its dot). Folders, dot-files and `include_ext` keep the whole name.
pub fn split_name(name: &str, is_dir: bool, include_ext: bool) -> (&str, &str) {
    if is_dir || include_ext {
        return (name, "");
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// The compiled Find pattern (`None` = no Find step).
pub fn compile_find(rules: &RenameRules) -> Result<Option<Regex>, String> {
    if rules.find.is_empty() {
        return Ok(None);
    }
    let src = if rules.use_regex { rules.find.clone() } else { regex::escape(&rules.find) };
    RegexBuilder::new(&src)
        .case_insensitive(!rules.case_sensitive)
        .size_limit(1 << 20)
        .build()
        .map(Some)
        .map_err(|e| crate::tr!("正则表达式无效：{e}", "Invalid regular expression: {e}"))
}

pub fn pad_number(n: u64, pad: u8) -> String {
    format!("{n:0width$}", width = usize::from(pad.clamp(1, 4)))
}

/// Pure: the new name of item `index` (0-based, selection order).
pub fn apply_rules(name: &str, is_dir: bool, index: usize, rules: &RenameRules, find: Option<&Regex>) -> String {
    let (stem, ext) = split_name(name, is_dir, rules.include_ext);
    let mut s = match find {
        Some(re) if rules.use_regex => re.replace_all(stem, rules.replace.as_str()).into_owned(),
        // Plain text: the replacement is literal (`$1` stays `$1`).
        Some(re) => re.replace_all(stem, regex::NoExpand(&rules.replace)).into_owned(),
        None => stem.to_string(),
    };
    s = format!("{}{s}{}", rules.prefix, rules.suffix);
    if rules.numbering_enabled {
        let step = u64::from(rules.numbering_step.clamp(1, 100));
        let n = u64::from(rules.numbering_start).saturating_add(step.saturating_mul(index as u64));
        let num = pad_number(n, rules.numbering_pad);
        let tpl = if rules.numbering_template.trim().is_empty() { rules.numbering_mode.default_template() } else { rules.numbering_template.as_str() };
        let with_name = tpl.replace("{name}", &s);
        s = if with_name.contains("{n}") { with_name.replace("{n}", &num) } else { format!("{with_name}{num}") };
    }
    format!("{s}{ext}")
}

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// Windows device names (`CON`, `COM1`, `lpt9.txt` …) — the part before the first dot.
pub fn is_reserved_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    if RESERVED.contains(&base.as_str()) {
        return true;
    }
    let b = base.as_bytes();
    b.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && (b'1'..=b'9').contains(&b[3])
}

/// Pure: the per-name problems that do not depend on other names.
pub fn name_issue(name: &str) -> Option<Issue> {
    if name.trim().is_empty() || name == "." || name == ".." {
        return Some(Issue::Empty);
    }
    if name.chars().any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 32) {
        return Some(Issue::IllegalChars);
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some(Issue::TrailingDotOrSpace);
    }
    if is_reserved_name(name) {
        return Some(Issue::Reserved);
    }
    if name.encode_utf16().count() > MAX_NAME_LEN {
        return Some(Issue::TooLong);
    }
    None
}

fn fold(s: &str) -> String {
    s.to_lowercase()
}

/// Pure: preview + validation. `taken(dir, name)` = an entry named `name`
/// (any case) exists in `dir`; entries of the batch itself never count.
pub fn plan(items: &[RenameItem], rules: &RenameRules, taken: impl Fn(&str, &str) -> bool) -> Result<Vec<PlanRow>, String> {
    let find = compile_find(rules)?;
    let mut rows: Vec<PlanRow> = items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            let to = apply_rules(&it.name, it.is_dir, i, rules, find.as_ref());
            PlanRow { from: it.name.clone(), changed: to != it.name, issue: None, to }
        })
        .collect();
    // Names the batch frees up or keeps, per folder (case-insensitive).
    let mut sources: HashMap<String, HashSet<String>> = HashMap::new();
    for it in items {
        sources.entry(fold(&it.parent_dir)).or_default().insert(fold(&it.name));
    }
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        *seen.entry((fold(&it.parent_dir), fold(&rows[i].to))).or_default() += 1;
    }
    for (i, it) in items.iter().enumerate() {
        let row = &mut rows[i];
        let dir = fold(&it.parent_dir);
        let to = fold(&row.to);
        row.issue = if !row.changed {
            None
        } else if let Some(issue) = name_issue(&row.to) {
            Some(issue)
        } else if seen.get(&(dir.clone(), to.clone())).copied().unwrap_or(0) > 1 {
            Some(Issue::Duplicate)
        } else if !sources.get(&dir).is_some_and(|s| s.contains(&to)) && taken(&it.parent_dir, &row.to) {
            Some(Issue::ExistsOnDisk)
        } else {
            None
        };
    }
    Ok(rows)
}

/// Lower-cased names in `dir` (the preview's on-disk collision check), capped.
pub fn sibling_names(dir: &str, cap: usize) -> Vec<String> {
    std::fs::read_dir(dir).map(|rd| rd.filter_map(Result::ok).take(cap).map(|e| fold(&e.file_name().to_string_lossy())).collect()).unwrap_or_default()
}

/// Siblings of every folder in the batch (`parentDir` → lower-cased names).
pub fn siblings_of(items: &[RenameItem]) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for it in items {
        if !out.contains_key(&it.parent_dir) {
            out.insert(it.parent_dir.clone(), sibling_names(&it.parent_dir, 50_000));
        }
    }
    out
}

// ───────────────────────────── execution ─────────────────────────────

/// One move of an applied batch (absolute paths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchOutcome {
    pub renamed: usize,
    pub unchanged: usize,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// `MoveFileExW(from, to, 0)`: never replaces an existing target.
pub fn move_no_replace(from: &Path, to: &Path) -> Result<(), String> {
    use crate::win32::util::WideString;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    let (f, t) = (WideString::new(&from.to_string_lossy()), WideString::new(&to.to_string_lossy()));
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { MoveFileExW(f.pcwstr(), t.pcwstr(), MOVE_FILE_FLAGS(0)) }.map_err(|e| format!("{} → {}: {}", from.display(), to.display(), e.message()))
}

fn staging_path(dir: &Path, seq: u64, i: usize) -> PathBuf {
    dir.join(format!("{STAGING_PREFIX}{}-{seq}-{i}", std::process::id()))
}

/// Two-phase, rollback-on-error execution of `moves` (sources must exist;
/// targets must be free or freed by the batch itself).
pub fn run_moves(moves: &[Move]) -> Result<(), String> {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let staged: Vec<PathBuf> = moves.iter().enumerate().map(|(i, m)| staging_path(m.from.parent().unwrap_or(Path::new("")), seq, i)).collect();
    // Phase 1: sources → staging.
    for (i, m) in moves.iter().enumerate() {
        if let Err(e) = move_no_replace(&m.from, &staged[i]) {
            for j in (0..i).rev() {
                let _ = move_no_replace(&staged[j], &moves[j].from);
            }
            return Err(e);
        }
    }
    // Phase 2: staging → targets.
    for (i, m) in moves.iter().enumerate() {
        if let Err(e) = move_no_replace(&staged[i], &m.to) {
            let mut lost = Vec::new();
            for j in (0..i).rev() {
                if move_no_replace(&moves[j].to, &staged[j]).is_err() {
                    lost.push(j);
                }
            }
            for (j, s) in staged.iter().enumerate() {
                if !lost.contains(&j) && move_no_replace(s, &moves[j].from).is_err() {
                    lost.push(j);
                }
            }
            if !lost.is_empty() {
                tracing::warn!("batch rename rollback incomplete: {} item(s) could not be restored", lost.len());
            }
            return Err(e);
        }
    }
    Ok(())
}

/// Validates against the live file system, then renames. Returns the applied moves.
pub fn execute_items(items: &[RenameItem], rules: &RenameRules) -> Result<(Vec<Move>, BatchOutcome), String> {
    if items.len() > MAX_ITEMS {
        return Err(crate::tr!("一次最多重命名 {MAX_ITEMS} 项", "Rename at most {MAX_ITEMS} items at a time"));
    }
    let rows = plan(items, rules, |dir, name| Path::new(dir).join(name).symlink_metadata().is_ok())?;
    if let Some(r) = rows.iter().find(|r| r.issue.is_some()) {
        return Err(crate::tr!("“{}” 无法重命名为 “{}”：{}", "“{}” cannot become “{}”: {}", r.from, r.to, r.issue.unwrap_or(Issue::Empty).label()));
    }
    let moves: Vec<Move> = items
        .iter()
        .zip(&rows)
        .filter(|(_, r)| r.changed)
        .map(|(it, r)| Move { from: PathBuf::from(&it.path), to: Path::new(&it.parent_dir).join(&r.to) })
        .collect();
    if let Some(m) = moves.iter().find(|m| m.from.symlink_metadata().is_err()) {
        return Err(crate::tr!("“{}” 已不存在", "“{}” no longer exists", m.from.display()));
    }
    run_moves(&moves)?;
    let outcome = BatchOutcome { renamed: moves.len(), unchanged: items.len() - moves.len() };
    Ok((moves, outcome))
}

/// The inverse of an applied batch (targets → original names).
pub fn inverse(moves: &[Move]) -> Vec<Move> {
    moves.iter().map(|m| Move { from: m.to.clone(), to: m.from.clone() }).collect()
}

struct LastBatch {
    token: u64,
    moves: Vec<Move>,
}

static LAST_BATCH: Mutex<Option<LastBatch>> = Mutex::new(None);

fn notify_dirs(moves: &[Move]) {
    use crate::win32::util::WideString;
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_UPDATEDIR, SHCNF_FLUSHNOWAIT, SHCNF_PATHW};
    let dirs: HashSet<PathBuf> = moves.iter().filter_map(|m| m.to.parent().map(Path::to_path_buf)).collect();
    for d in dirs {
        let w = WideString::new(&d.to_string_lossy());
        // SAFETY: the path string outlives the call (copied by the shell).
        unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, Some(w.pcwstr().0 as *const _), None) };
    }
}

/// Renames the batch of overlay session `token` (once; Undo re-arms it).
pub fn execute(token: u64, items: &[RenameItem], rules: &RenameRules) -> Result<BatchOutcome, String> {
    if crate::state::lock(&LAST_BATCH).as_ref().is_some_and(|b| b.token == token) {
        return Err(crate::tr!("已应用，请先撤销", "Already applied — undo it first"));
    }
    let (moves, outcome) = execute_items(items, rules)?;
    notify_dirs(&moves);
    tracing::info!("batch rename: {} renamed, {} unchanged (two-phase staging)", outcome.renamed, outcome.unchanged);
    *crate::state::lock(&LAST_BATCH) = Some(LastBatch { token, moves });
    Ok(outcome)
}

/// Restores the original names of the batch applied in session `token`.
pub fn undo(token: u64) -> Result<usize, String> {
    let mut g = crate::state::lock(&LAST_BATCH);
    let Some(b) = g.as_ref().filter(|b| b.token == token) else {
        return Err(crate::tr!("没有可撤销的重命名", "Nothing to undo"));
    };
    let back = inverse(&b.moves);
    if let Some(m) = back.iter().find(|m| m.from.symlink_metadata().is_err()) {
        return Err(crate::tr!("“{}” 已被移动或删除，无法撤销", "“{}” was moved or deleted; cannot undo", m.from.display()));
    }
    let originals: HashSet<String> = back.iter().map(|m| fold(&m.from.to_string_lossy())).collect();
    if let Some(m) = back.iter().find(|m| !originals.contains(&fold(&m.to.to_string_lossy())) && m.to.symlink_metadata().is_ok()) {
        return Err(crate::tr!("“{}” 已被占用，无法撤销", "“{}” is taken now; cannot undo", m.to.display()));
    }
    run_moves(&back)?;
    notify_dirs(&back);
    let n = back.len();
    *g = None;
    tracing::info!("batch rename: undo restored {n} name(s)");
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> RenameRules {
        RenameRules::default()
    }

    fn item(dir: &str, name: &str) -> RenameItem {
        RenameItem { path: format!("{dir}\\{name}"), name: name.into(), is_dir: false, parent_dir: dir.into() }
    }

    fn names(items: &[RenameItem], r: &RenameRules) -> Vec<String> {
        plan(items, r, |_, _| false).unwrap().into_iter().map(|r| r.to).collect()
    }

    #[test]
    fn rules_deserialize_from_camel_case_with_defaults() {
        let r: RenameRules = serde_json::from_str(r#"{"find":"a","useRegex":true,"numberingEnabled":true,"numberingMode":"replace"}"#).unwrap();
        assert!(r.use_regex && r.numbering_enabled && !r.case_sensitive && !r.include_ext);
        assert_eq!((r.numbering_mode, r.numbering_start, r.numbering_pad, r.numbering_step), (NumberingMode::Replace, 1, 2, 1));
        assert_eq!(serde_json::from_str::<RenameRules>("{}").unwrap(), RenameRules::default());
    }

    #[test]
    fn split_keeps_extensions_dotfiles_and_folders() {
        assert_eq!(split_name("photo.jpg", false, false), ("photo", ".jpg"));
        assert_eq!(split_name("a.tar.gz", false, false), ("a.tar", ".gz"));
        assert_eq!(split_name(".gitignore", false, false), (".gitignore", ""));
        assert_eq!(split_name("Folder.v2", true, false), ("Folder.v2", ""));
        assert_eq!(split_name("photo.jpg", false, true), ("photo.jpg", ""));
        assert_eq!(split_name("README", false, false), ("README", ""));
    }

    #[test]
    fn pipeline_find_replace_prefix_suffix_numbering() {
        let items = [item("C:\\x", "photo.jpg"), item("C:\\x", "Photo-2.JPG"), item("C:\\x", "notes.md")];
        let mut r = rules();
        r.find = "photo".into();
        r.replace = "img".into();
        assert_eq!(names(&items, &r), ["img.jpg", "img-2.JPG", "notes.md"], "case-insensitive by default");
        r.case_sensitive = true;
        assert_eq!(names(&items, &r), ["img.jpg", "Photo-2.JPG", "notes.md"]);
        r.prefix = "2026_".into();
        r.suffix = "_v".into();
        assert_eq!(names(&items, &r)[0], "2026_img_v.jpg");
        r.numbering_enabled = true;
        r.numbering_start = 9;
        r.numbering_step = 2;
        assert_eq!(names(&items, &r), ["2026_img_v_09.jpg", "2026_Photo-2_v_11.JPG", "2026_notes_v_13.md"]);
        r.numbering_mode = NumberingMode::Replace;
        r.numbering_pad = 3;
        assert_eq!(names(&items, &r), ["File_009.jpg", "File_011.JPG", "File_013.md"]);
        r.numbering_template = "Trip-".into();
        assert_eq!(names(&items, &r)[0], "Trip-009.jpg", "a template without {{n}} gets the number appended");
        r.numbering_pad = 9;
        assert_eq!(names(&items, &r)[0], "Trip-0009.jpg", "pad clamps to 4");
    }

    #[test]
    fn regex_and_literal_replacements() {
        let items = [item("C:\\x", "IMG_1234.jpg"), item("C:\\x", "IMG_0042.jpg")];
        let mut r = rules();
        r.find = r"IMG_(\d+)".into();
        r.replace = "Shot $1".into();
        r.use_regex = true;
        assert_eq!(names(&items, &r), ["Shot 1234.jpg", "Shot 0042.jpg"]);
        r.use_regex = false;
        r.find = "IMG_".into();
        r.replace = "$1-".into();
        assert_eq!(names(&items, &r)[0], "$1-1234.jpg", "plain mode never expands $1");
        r.use_regex = true;
        r.find = "(".into();
        assert!(plan(&items, &r, |_, _| false).is_err(), "invalid regex refuses the plan");
        r.find = "jpg".into();
        r.replace = "png".into();
        r.include_ext = true;
        assert_eq!(names(&items, &r)[0], "IMG_1234.png", "includeExt edits the extension too");
    }

    #[test]
    fn validation_flags_every_bad_name() {
        for (name, issue) in [
            ("", Issue::Empty),
            ("   ", Issue::Empty),
            ("a.", Issue::TrailingDotOrSpace),
            ("a ", Issue::TrailingDotOrSpace),
            ("a:b", Issue::IllegalChars),
            ("a|b", Issue::IllegalChars),
            ("a\u{1}b", Issue::IllegalChars),
            ("con", Issue::Reserved),
            ("NUL.txt", Issue::Reserved),
            ("com1.tar.gz", Issue::Reserved),
            ("LPT9", Issue::Reserved),
        ] {
            assert_eq!(name_issue(name), Some(issue), "{name:?}");
        }
        assert_eq!(name_issue(&"a".repeat(256)), Some(Issue::TooLong));
        for ok in ["COM0", "COM10", "console.txt", "AUXILIARY", "LPT", ".env", "a b.txt"] {
            assert_eq!(name_issue(ok), None, "{ok}");
        }
    }

    #[test]
    fn duplicates_and_disk_collisions() {
        let items = [item("C:\\x", "a.txt"), item("C:\\x", "b.txt"), item("C:\\x", "c.txt")];
        let mut r = rules();
        r.find = "[ab]".into();
        r.use_regex = true;
        r.replace = "Z".into();
        let rows = plan(&items, &r, |_, _| false).unwrap();
        assert_eq!(rows[0].issue, Some(Issue::Duplicate));
        assert_eq!(rows[1].issue, Some(Issue::Duplicate), "case-insensitive: z.txt vs Z.txt");
        assert_eq!(rows[2].issue, None);
        assert!(!rows[2].changed);
        // c.txt → taken.txt where taken.txt exists outside the batch.
        let mut r = rules();
        r.find = "c".into();
        r.replace = "taken".into();
        let rows = plan(&items, &r, |dir, name| dir == "C:\\x" && name.eq_ignore_ascii_case("TAKEN.txt")).unwrap();
        assert_eq!(rows[2].issue, Some(Issue::ExistsOnDisk));
        // a.txt → b.txt is fine: b.txt is part of the batch and is renamed too.
        let mut r = rules();
        r.numbering_enabled = true;
        r.numbering_mode = NumberingMode::Replace;
        r.numbering_template = "{n}".into();
        r.numbering_pad = 1;
        let shifted = [item("C:\\x", "1.txt"), item("C:\\x", "2.txt"), item("C:\\x", "3.txt")];
        r.numbering_start = 2;
        let rows = plan(&shifted, &r, |_, n| ["1.txt", "2.txt", "3.txt"].contains(&n)).unwrap();
        assert!(rows.iter().all(|r| r.issue.is_none()), "{rows:?}");
        assert_eq!(rows.iter().map(|r| r.to.as_str()).collect::<Vec<_>>(), ["2.txt", "3.txt", "4.txt"]);
    }

    /// RAII temp dir under %TEMP% (removed on drop).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("fluentos-ren-test-{tag}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn touch(&self, name: &str, body: &str) -> RenameItem {
            let p = self.0.join(name);
            std::fs::write(&p, body).unwrap();
            RenameItem::from_path(&p.to_string_lossy()).unwrap()
        }
        fn listing(&self) -> Vec<(String, String)> {
            let mut v: Vec<_> = std::fs::read_dir(&self.0)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).unwrap_or_default())
                })
                .collect();
            v.sort();
            v
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn regex_rules(find: &str, replace: &str) -> RenameRules {
        RenameRules { find: find.into(), replace: replace.into(), use_regex: true, case_sensitive: true, ..rules() }
    }

    #[test]
    fn real_cycle_swap_shift_and_case_only_renames() {
        // a ↔ b cycle (no rule expresses a swap; drive the two-phase engine directly).
        let t = TempDir::new("cycle");
        t.touch("a.txt", "A");
        t.touch("b.txt", "B");
        let cross = vec![Move { from: t.0.join("a.txt"), to: t.0.join("b.txt") }, Move { from: t.0.join("b.txt"), to: t.0.join("a.txt") }];
        run_moves(&cross).unwrap();
        assert_eq!(t.listing(), [("a.txt".into(), "B".into()), ("b.txt".into(), "A".into())], "swapped without overwriting");
        run_moves(&inverse(&cross)).unwrap();
        assert_eq!(t.listing(), [("a.txt".into(), "A".into()), ("b.txt".into(), "B".into())]);

        // Shifted sequence 1→2, 2→3, 3→4.
        let s = TempDir::new("shift");
        let items = vec![s.touch("1.txt", "one"), s.touch("2.txt", "two"), s.touch("3.txt", "three")];
        let r = RenameRules { numbering_enabled: true, numbering_mode: NumberingMode::Replace, numbering_template: "{n}".into(), numbering_pad: 1, numbering_start: 2, ..rules() };
        let (moves, out) = execute_items(&items, &r).unwrap();
        assert_eq!(out.renamed, 3);
        assert_eq!(s.listing(), [("2.txt".into(), "one".into()), ("3.txt".into(), "two".into()), ("4.txt".into(), "three".into())]);
        run_moves(&inverse(&moves)).unwrap();
        assert_eq!(s.listing(), [("1.txt".into(), "one".into()), ("2.txt".into(), "two".into()), ("3.txt".into(), "three".into())], "undo restores");

        // Case-only rename (NTFS is case-insensitive).
        let c = TempDir::new("case");
        let items = vec![c.touch("readme.md", "r"), c.touch("notes.md", "n")];
        let (_, out) = execute_items(&items, &regex_rules("^(.)", "X$1")).unwrap();
        assert_eq!(out.renamed, 2);
        let items: Vec<RenameItem> = ["Xreadme.md", "Xnotes.md"].iter().map(|n| RenameItem::from_path(&c.0.join(n).to_string_lossy()).unwrap()).collect();
        let (_, out) = execute_items(&items, &regex_rules("^Xr", "XR")).unwrap();
        assert_eq!(out, BatchOutcome { renamed: 1, unchanged: 1 });
        assert_eq!(c.listing().iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["XReadme.md", "Xnotes.md"]);
        assert!(c.listing().iter().all(|(n, _)| !n.starts_with(STAGING_PREFIX)), "no staging files left");
    }

    #[test]
    fn real_external_collision_refuses_the_whole_batch() {
        let t = TempDir::new("collide");
        t.touch("keep.txt", "outside");
        let items = vec![t.touch("a.txt", "A"), t.touch("b.txt", "B")];
        let err = execute_items(&items, &regex_rules("^a$", "keep")).unwrap_err();
        assert!(err.contains("keep.txt"), "{err}");
        assert_eq!(t.listing().len(), 3);
        assert_eq!(t.listing()[2], ("keep.txt".into(), "outside".into()), "never overwritten");
        // A target that appears after validation fails in phase 2 and rolls back.
        let moves = vec![Move { from: t.0.join("a.txt"), to: t.0.join("x.txt") }, Move { from: t.0.join("b.txt"), to: t.0.join("keep.txt") }];
        assert!(run_moves(&moves).is_err());
        assert_eq!(t.listing(), [("a.txt".into(), "A".into()), ("b.txt".into(), "B".into()), ("keep.txt".into(), "outside".into())], "rolled back");
    }

    #[test]
    fn real_execute_and_undo_through_the_session_api() {
        let t = TempDir::new("undo");
        let items = vec![t.touch("photo.jpg", "p"), t.touch("notes.md", "n")];
        let token = u64::MAX - 7;
        let r = RenameRules { prefix: "2026-".into(), ..rules() };
        assert_eq!(execute(token, &items, &r).unwrap(), BatchOutcome { renamed: 2, unchanged: 0 });
        assert!(execute(token, &items, &r).is_err(), "applied once per session");
        assert_eq!(t.listing().iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["2026-notes.md", "2026-photo.jpg"]);
        assert!(undo(token + 1).is_err(), "another session cannot undo it");
        assert_eq!(undo(token).unwrap(), 2);
        assert_eq!(t.listing().iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["notes.md", "photo.jpg"]);
        assert!(undo(token).is_err(), "undo once");
    }
}
