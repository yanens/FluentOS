//! v4.1 `%LOCALAPPDATA%\FluentOS\calendar_events.json` — the calendar flyout's
//! personal events (pure offline records: no reminders, no timers).
//!
//! Saves are atomic like `drawer_config.json`: write `.tmp`, copy the current
//! *valid* file to `.bak`, rename the temp file over it. A corrupt primary falls
//! back to the `.bak`, then to an empty store. An optional, user-written
//! `holidays.json` (`{"2028-01-01": {"kind": "off", "name": "元旦"}}`) overrides
//! the built-in China statutory schedule; a missing / invalid file is just empty.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub const STORE_VERSION: u32 = 1;
pub const MAX_TITLE: usize = 120;
pub const MAX_NOTE: usize = 300;
pub const COLORS: [&str; 5] = ["blue", "emerald", "amber", "coral", "purple"];

/// Serializes read-modify-write cycles of the store file (commands run on the pool).
static LOCK: Mutex<()> = Mutex::new(());
static COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    #[serde(default)]
    pub id: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    pub title: String,
    /// `HH:MM` (`None` for all-day events).
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub created_ms: u64,
}

fn default_color() -> String {
    COLORS[0].to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CalendarStore {
    pub version: u32,
    pub events: Vec<CalendarEvent>,
}

impl Default for CalendarStore {
    fn default() -> Self {
        Self { version: STORE_VERSION, events: Vec::new() }
    }
}

/// One `holidays.json` entry (`kind` — or `type`, as in the architecture note).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HolidayOverride {
    #[serde(alias = "type")]
    pub kind: String,
    #[serde(default)]
    pub name: String,
}

/// What the flyout opens with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarData {
    pub events: Vec<CalendarEvent>,
    pub holiday_overrides: BTreeMap<String, HolidayOverride>,
}

pub fn store_path() -> PathBuf {
    crate::drawer_config::data_dir().join("calendar_events.json")
}

pub fn holidays_path() -> PathBuf {
    crate::drawer_config::data_dir().join("holidays.json")
}

// ───────────────────────────── validation (pure) ─────────────────────────────

fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// Pure: a real calendar date `YYYY-MM-DD` (1900..=2100).
pub fn valid_date(s: &str) -> bool {
    let p: Vec<&str> = s.split('-').collect();
    if p.len() != 3 || p[0].len() != 4 || p[1].len() != 2 || p[2].len() != 2 {
        return false;
    }
    match (digits(p[0]), digits(p[1]), digits(p[2])) {
        (Some(y), Some(m), Some(d)) => (1900..=2100).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m),
        _ => false,
    }
}

/// Pure: a 24-hour `HH:MM`.
pub fn valid_time(s: &str) -> bool {
    let p: Vec<&str> = s.split(':').collect();
    p.len() == 2 && p[0].len() == 2 && p[1].len() == 2 && matches!((digits(p[0]), digits(p[1])), (Some(h), Some(m)) if h < 24 && m < 60)
}

/// Pure: a known preset colour, else `blue`.
pub fn normalize_color(c: &str) -> String {
    let c = c.trim().to_ascii_lowercase();
    if COLORS.contains(&c.as_str()) {
        c
    } else {
        default_color()
    }
}

fn clip(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

/// Pure: a cleaned event, or the reason it is rejected (localized).
pub fn validate(mut e: CalendarEvent) -> Result<CalendarEvent, String> {
    e.title = clip(&e.title, MAX_TITLE);
    if e.title.is_empty() {
        return Err(crate::tr!("请输入日程标题", "Enter a title"));
    }
    if !valid_date(&e.date) {
        return Err(crate::tr!("日期无效", "Invalid date"));
    }
    e.time = e.time.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if e.all_day {
        e.time = None;
    } else {
        match e.time.as_deref() {
            Some(t) if valid_time(t) => {}
            Some(_) => return Err(crate::tr!("时间无效（应为 HH:MM）", "Invalid time (use HH:MM)")),
            None => e.all_day = true,
        }
    }
    e.color = normalize_color(&e.color);
    e.note = clip(&e.note, MAX_NOTE);
    Ok(e)
}

/// Pure: a stable unique id `ev-<ms>-<counter>`.
pub fn new_id(now_ms: u64) -> String {
    format!("ev-{now_ms}-{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl CalendarStore {
    /// Create (empty / unknown id → a new id + `created_ms`) or update in
    /// place (id and `created_ms` preserved). Returns the stored event.
    pub fn upsert(&mut self, e: CalendarEvent, now: u64) -> Result<CalendarEvent, String> {
        let mut e = validate(e)?;
        if let Some(cur) = self.events.iter_mut().find(|x| !e.id.is_empty() && x.id == e.id) {
            e.created_ms = cur.created_ms;
            *cur = e.clone();
            return Ok(e);
        }
        e.id = new_id(now);
        e.created_ms = now;
        self.events.push(e.clone());
        Ok(e)
    }

    pub fn toggle(&mut self, id: &str, done: bool) -> Result<(), String> {
        let e = self.events.iter_mut().find(|x| x.id == id).ok_or_else(|| crate::tr!("日程不存在", "Event not found"))?;
        e.done = done;
        Ok(())
    }

    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        let n = self.events.len();
        self.events.retain(|x| x.id != id);
        if self.events.len() == n {
            return Err(crate::tr!("日程不存在", "Event not found"));
        }
        Ok(())
    }

    /// Drops records that no longer validate (hand-edited file) and duplicate ids.
    fn sanitized(mut self) -> Self {
        let mut seen = std::collections::HashSet::new();
        self.events = self.events.into_iter().filter_map(|e| validate(e).ok()).filter(|e| !e.id.is_empty() && seen.insert(e.id.clone())).collect();
        self.version = STORE_VERSION;
        self
    }
}

// ───────────────────────────── persistence ─────────────────────────────

fn sibling(path: &Path, ext: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(ext);
    PathBuf::from(s)
}

fn parse(path: &Path) -> Result<CalendarStore, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str::<CalendarStore>(&text).map_err(|e| e.to_string())
}

/// Primary → `.bak` → empty. Never fails.
pub fn load(path: &Path) -> CalendarStore {
    match parse(path) {
        Ok(s) => return s.sanitized(),
        Err(e) if path.exists() => tracing::warn!("{} unreadable ({e}); trying the backup", path.display()),
        Err(_) => {}
    }
    match parse(&sibling(path, ".bak")) {
        Ok(s) => {
            tracing::warn!("calendar events recovered from {}", sibling(path, ".bak").display());
            s.sanitized()
        }
        Err(_) => CalendarStore::default(),
    }
}

/// Atomic save: temp file → back up the current valid file → rename over it.
pub fn save(store: &CalendarStore, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    let tmp = sibling(path, ".tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    if parse(path).is_ok() {
        std::fs::copy(path, sibling(path, ".bak")).map_err(|e| format!("backup: {e}"))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("replace {}: {e}", path.display()))
}

/// `holidays.json` → map; missing / invalid → empty (debug log, never an error).
pub fn load_holiday_overrides(path: &Path) -> BTreeMap<String, HolidayOverride> {
    let Ok(text) = std::fs::read_to_string(path) else { return BTreeMap::new() };
    match serde_json::from_str::<BTreeMap<String, HolidayOverride>>(&text) {
        Ok(map) => map
            .into_iter()
            .filter(|(d, h)| valid_date(d) && (h.kind == "off" || h.kind == "work"))
            .map(|(d, h)| (d, HolidayOverride { kind: h.kind, name: clip(&h.name, 24) }))
            .collect(),
        Err(e) => {
            tracing::debug!("{} ignored ({e})", path.display());
            BTreeMap::new()
        }
    }
}

fn mutate<R>(path: &Path, f: impl FnOnce(&mut CalendarStore) -> Result<R, String>) -> Result<(R, Vec<CalendarEvent>), String> {
    let _g = crate::state::lock(&LOCK);
    let mut s = load(path);
    let r = f(&mut s)?;
    save(&s, path)?;
    Ok((r, s.events))
}

// ───────────────────────────── API (any thread, blocking IO) ─────────────────────────────

pub fn get_data() -> CalendarData {
    let events = {
        let _g = crate::state::lock(&LOCK);
        load(&store_path()).events
    };
    CalendarData { events, holiday_overrides: load_holiday_overrides(&holidays_path()) }
}

/// Returns the full event list after the change.
pub fn upsert_event(e: CalendarEvent) -> Result<Vec<CalendarEvent>, String> {
    let (saved, events) = mutate(&store_path(), |s| s.upsert(e, now_ms()))?;
    tracing::info!("calendar event saved ({} on {}, {} total)", saved.id, saved.date, events.len());
    Ok(events)
}

pub fn toggle_event(id: &str, done: bool) -> Result<Vec<CalendarEvent>, String> {
    Ok(mutate(&store_path(), |s| s.toggle(id, done))?.1)
}

pub fn delete_event(id: &str) -> Result<Vec<CalendarEvent>, String> {
    let (_, events) = mutate(&store_path(), |s| s.delete(id))?;
    tracing::info!("calendar event deleted ({id}, {} left)", events.len());
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(date: &str, title: &str, time: Option<&str>) -> CalendarEvent {
        CalendarEvent { id: String::new(), date: date.into(), title: title.into(), time: time.map(Into::into), all_day: time.is_none(), color: "blue".into(), note: String::new(), done: false, created_ms: 0 }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fluentos-cal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn date_time_and_colour_validation() {
        assert!(valid_date("2026-12-12") && valid_date("2028-02-29") && valid_date("2100-12-31"));
        for bad in ["2026-02-29", "2026-13-01", "2026-1-01", "26-01-01", "2026/01/01", "2026-00-10", "2101-01-01", "abcd-ef-gh", ""] {
            assert!(!valid_date(bad), "{bad}");
        }
        assert!(valid_time("00:00") && valid_time("23:59") && valid_time("14:30"));
        for bad in ["24:00", "9:30", "12:60", "12-30", "", "ab:cd"] {
            assert!(!valid_time(bad), "{bad}");
        }
        assert_eq!(normalize_color("Coral"), "coral");
        assert_eq!(normalize_color("pink"), "blue");
        assert_eq!(normalize_color(""), "blue");
    }

    #[test]
    fn validate_trims_clips_and_rejects() {
        let long = "长".repeat(200);
        let e = validate(CalendarEvent { title: format!("  {long}  "), note: "n".repeat(400), color: "nope".into(), ..ev("2026-12-12", "x", Some("09:05")) }).unwrap();
        assert_eq!((e.title.chars().count(), e.note.chars().count(), e.color.as_str()), (MAX_TITLE, MAX_NOTE, "blue"));
        assert!(validate(ev("2026-12-12", "   ", None)).is_err());
        assert!(validate(ev("2026-02-30", "x", None)).is_err());
        assert!(validate(ev("2026-12-12", "x", Some("25:00"))).is_err());
        // All-day drops the time; a timed event without a time becomes all-day.
        let e = validate(CalendarEvent { all_day: true, ..ev("2026-12-12", "x", Some("10:00")) }).unwrap();
        assert_eq!(e.time, None);
        let e = validate(CalendarEvent { all_day: false, time: None, ..ev("2026-12-12", "x", None) }).unwrap();
        assert!(e.all_day);
    }

    #[test]
    fn crud_keeps_ids_and_created_ms() {
        let mut s = CalendarStore::default();
        let a = s.upsert(ev("2026-12-12", "评审", Some("14:30")), 1000).unwrap();
        let b = s.upsert(ev("2026-12-12", "健身", None), 2000).unwrap();
        assert!(a.id.starts_with("ev-1000-") && b.id.starts_with("ev-2000-") && a.id != b.id);
        assert_eq!((a.created_ms, b.created_ms), (1000, 2000));
        // Update in place: id + created_ms preserved.
        let u = s.upsert(CalendarEvent { title: "项目评审".into(), color: "purple".into(), created_ms: 9, ..a.clone() }, 5000).unwrap();
        assert_eq!((u.id.as_str(), u.created_ms, u.title.as_str(), u.color.as_str()), (a.id.as_str(), 1000, "项目评审", "purple"));
        assert_eq!(s.events.len(), 2);
        // An unknown id creates a new event.
        let c = s.upsert(CalendarEvent { id: "ev-gone".into(), ..ev("2026-12-13", "x", None) }, 6000).unwrap();
        assert_ne!(c.id, "ev-gone");
        s.toggle(&b.id, true).unwrap();
        assert!(s.events.iter().find(|e| e.id == b.id).unwrap().done);
        assert!(s.toggle("nope", true).is_err());
        s.delete(&a.id).unwrap();
        assert!(s.delete(&a.id).is_err());
        assert_eq!(s.events.len(), 2);
    }

    #[test]
    fn atomic_save_load_and_backup_recovery() {
        let d = tmp("atomic");
        let p = d.join("calendar_events.json");
        assert_eq!(load(&p), CalendarStore::default(), "missing → empty");
        let mut s = CalendarStore::default();
        s.upsert(ev("2026-12-12", "one", None), 1).unwrap();
        save(&s, &p).unwrap();
        assert!(!sibling(&p, ".bak").exists(), "no backup of a missing file");
        s.upsert(ev("2026-12-13", "two", Some("08:00")), 2).unwrap();
        save(&s, &p).unwrap();
        assert_eq!(load(&p).events.len(), 2);
        assert_eq!(parse(&sibling(&p, ".bak")).unwrap().events.len(), 1, "previous good file kept as .bak");
        assert!(!sibling(&p, ".tmp").exists());
        // Corrupt primary → the backup.
        std::fs::write(&p, "{ not json").unwrap();
        assert_eq!(load(&p).events.len(), 1);
        // A corrupt file is never backed up.
        save(&s, &p).unwrap();
        assert_eq!(parse(&sibling(&p, ".bak")).unwrap().events.len(), 1);
        // Hand-edited invalid records are dropped on load.
        std::fs::write(&p, r#"{"version":1,"events":[{"id":"a","date":"2026-02-30","title":"x"},{"id":"b","date":"2026-12-01","title":"ok","color":"teal"}]}"#).unwrap();
        let l = load(&p);
        assert_eq!((l.events.len(), l.events[0].color.as_str(), l.events[0].all_day), (1, "blue", true));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn holiday_overrides_missing_valid_and_invalid() {
        let d = tmp("hol");
        let p = d.join("holidays.json");
        assert!(load_holiday_overrides(&p).is_empty(), "missing → empty");
        std::fs::write(&p, "[1,2").unwrap();
        assert!(load_holiday_overrides(&p).is_empty(), "invalid → empty");
        std::fs::write(&p, r#"{"2028-01-01":{"kind":"off","name":"元旦"},"2028-01-29":{"type":"work","name":"春节"},"2028-13-01":{"kind":"off"},"2028-02-02":{"kind":"maybe"}}"#).unwrap();
        let m = load_holiday_overrides(&p);
        assert_eq!(m.len(), 2);
        assert_eq!(m["2028-01-01"], HolidayOverride { kind: "off".into(), name: "元旦".into() });
        assert_eq!(m["2028-01-29"].kind, "work", "`type` alias accepted");
        let _ = std::fs::remove_dir_all(&d);
    }
}
