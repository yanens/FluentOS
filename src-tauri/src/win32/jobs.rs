//! Background file jobs (Smart Extract, Compress, image convert / resize).
//!
//! Every job runs on Tauri's blocking pool — never on the UI, shell or
//! `fluent-ctx` STA threads — and reports `overlay-job-event` to all windows
//! (an open `app-drawer` shows it as a toast): `Running` with a throttled
//! `progressPct`, then `Done { outputPath }` or `Error`. v3.4: every event also
//! drives the native `FluentOSJobProgress` cards (`job_progress`); a Windows
//! toast (`notify`) is raised for failures, and for successes only when the
//! cards window is unavailable — feedback never needs a WebView.
//!
//! v3.4-Polish 1: every job owns a [`CancelState`]. [`cancel`] sets its flag
//! and terminates a running external archiver at once (its blocked stdout read
//! returns immediately); built-in engines poll the flag per entry / chunk.
//! A cancelled job ends as `Cancelled` — no error toast — and its partial
//! archive or staging folder is removed by the engines' cleanup guards.

use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

pub const EVT_JOB: &str = "overlay-job-event";
/// v3.4: 60 ms (was 120) — 7-Zip `-bsp1` and the built-in ZIP / TAR.GZ read as fluid progress.
const MIN_EMIT_GAP: Duration = Duration::from_millis(60);

static APP: OnceLock<AppHandle> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Recent finished outputs (`reveal_job_output` takes an id, never a path from the WebView).
static OUTPUTS: Mutex<Vec<(u64, PathBuf)>> = Mutex::new(Vec::new());
const KEEP_OUTPUTS: usize = 16;
/// Cancel handles of the running jobs (removed when a job ends).
static CANCELS: Mutex<Option<HashMap<u64, Arc<CancelState>>>> = Mutex::new(None);

/// Cooperative cancellation of one job (+ its external archiver process).
#[derive(Debug, Default)]
pub struct CancelState {
    cancelled: AtomicBool,
    /// PID of the running external archiver (`0` = none).
    child_pid: AtomicU32,
}

/// Clears [`CancelState::child_pid`] when the child has been waited for.
pub struct ChildGuard<'a>(&'a CancelState);
impl Drop for ChildGuard<'_> {
    fn drop(&mut self) {
        self.0.child_pid.store(0, Ordering::Release);
    }
}

impl CancelState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// `Err(已取消)` once cancelled — for `?` in entry / chunk loops.
    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err(cancelled_message())
        } else {
            Ok(())
        }
    }

    /// Requests cancellation; terminates the registered child process at once.
    /// `true` the first time.
    pub fn cancel(&self) -> bool {
        let first = !self.cancelled.swap(true, Ordering::AcqRel);
        let pid = self.child_pid.load(Ordering::Acquire);
        if pid != 0 {
            terminate(pid);
        }
        first
    }

    /// Registers a spawned child (call right after `spawn`, before reading its
    /// output). If cancellation raced ahead, the child is terminated now.
    pub fn track_child(&self, pid: u32) -> ChildGuard<'_> {
        self.child_pid.store(pid, Ordering::Release);
        if self.is_cancelled() {
            terminate(pid);
        }
        ChildGuard(self)
    }
}

pub fn cancelled_message() -> String {
    crate::tr!("已取消", "Cancelled")
}

/// `TerminateProcess` by PID. The PID can't be reused meanwhile: its `Child`
/// handle stays open until `wait()`, after which the guard clears it.
fn terminate(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: handle opened, used and closed right here.
    unsafe {
        match OpenProcess(PROCESS_TERMINATE, false, pid) {
            Ok(h) => {
                let r = TerminateProcess(h, 1);
                let _ = CloseHandle(h);
                tracing::info!("job cancel: archiver process {pid} terminated ({})", if r.is_ok() { "ok" } else { "already gone" });
            }
            Err(e) => tracing::debug!("job cancel: cannot open process {pid}: {e}"),
        }
    }
}

/// Cancels running job `id` (the progress dialog's 取消 / ×). `false` if it
/// already ended.
pub fn cancel(id: u64) -> bool {
    let state = crate::state::lock(&CANCELS).as_ref().and_then(|m| m.get(&id).cloned());
    match state {
        Some(s) => {
            if s.cancel() {
                tracing::info!("job #{id} cancel requested");
            }
            true
        }
        None => false,
    }
}

/// What a job does (its toast title: `智能解压完成` / `压缩失败` …).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Extract,
    Compress,
    Convert,
    Resize,
}

impl JobKind {
    pub fn title(self, ok: bool) -> &'static str {
        match (self, ok) {
            (Self::Extract, true) => crate::i18n::pick("智能解压完成", "Smart extract finished"),
            (Self::Extract, false) => crate::i18n::pick("智能解压失败", "Smart extract failed"),
            (Self::Compress, true) => crate::i18n::pick("压缩完成", "Compression finished"),
            (Self::Compress, false) => crate::i18n::pick("压缩失败", "Compression failed"),
            (Self::Convert, true) => crate::i18n::pick("图片转换完成", "Image converted"),
            (Self::Convert, false) => crate::i18n::pick("图片转换失败", "Image conversion failed"),
            (Self::Resize, true) => crate::i18n::pick("图片缩放完成", "Image resized"),
            (Self::Resize, false) => crate::i18n::pick("图片缩放失败", "Image resize failed"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum JobStatus {
    Running,
    Done,
    Error,
    /// v3.4-Polish 1: stopped by the user (no error toast).
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobEvent {
    pub id: u64,
    pub label: String,
    pub status: JobStatus,
    pub progress_pct: u8,
    pub output_path: Option<String>,
    pub error: Option<String>,
}

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

fn emit(ev: &JobEvent) {
    if let Some(app) = APP.get() {
        if let Err(e) = app.emit(EVT_JOB, ev) {
            tracing::debug!("emit {EVT_JOB} failed: {e}");
        }
    }
}

/// Progress sink handed to job bodies: `report(pct)` (0–100), throttled.
pub type Progress<'a> = &'a mut dyn FnMut(u8);

/// Runs `work` on the blocking pool and reports it. Returns the job id.
pub fn spawn<F>(kind: JobKind, label: String, work: F) -> u64
where
    F: FnOnce(Progress, &CancelState) -> Result<PathBuf, String> + Send + 'static,
{
    spawn_anchored(kind, label, None, work)
}

/// [`spawn`] whose progress dialog opens under `anchor` (physical screen
/// point of the clicked item) instead of the work area's corner.
pub fn spawn_anchored<F>(kind: JobKind, label: String, anchor: Option<(i32, i32)>, work: F) -> u64
where
    F: FnOnce(Progress, &CancelState) -> Result<PathBuf, String> + Send + 'static,
{
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(CancelState::new());
    crate::state::lock(&CANCELS).get_or_insert_with(HashMap::new).insert(id, cancel.clone());
    let base = JobEvent { id, label, status: JobStatus::Running, progress_pct: 0, output_path: None, error: None };
    let send = move |ev: &JobEvent| {
        emit(ev);
        crate::win32::job_progress::on_job_event(kind, anchor, ev);
    };
    send(&base);
    tauri::async_runtime::spawn_blocking(move || {
        let started = Instant::now();
        let mut last = (0u8, Instant::now());
        let mut report = |pct: u8| {
            let pct = pct.min(99);
            if pct > last.0 && last.1.elapsed() >= MIN_EMIT_GAP {
                last = (pct, Instant::now());
                send(&JobEvent { progress_pct: pct, ..base.clone() });
            }
        };
        let result = work(&mut report, &cancel);
        if let Some(m) = crate::state::lock(&CANCELS).as_mut() {
            m.remove(&id);
        }
        if result.is_err() && cancel.is_cancelled() {
            tracing::info!("job #{id} cancelled ('{}', after {:?})", base.label, started.elapsed());
            send(&JobEvent { status: JobStatus::Cancelled, error: None, ..base });
            return;
        }
        let auto_reveal = crate::state::get().is_some_and(|s| s.config().context_menu.reveal_job_output);
        // The Done card already says "click to reveal": no duplicate success toast.
        let toast = result.is_err() || !crate::win32::job_progress::is_active();
        crate::win32::notify::job_finished(kind, result.clone(), auto_reveal, toast);
        let done = match result {
            Ok(out) => {
                tracing::info!("job #{id} '{}' done in {:?}: {}", base.label, started.elapsed(), out.display());
                refresh_parent(&out);
                {
                    let mut o = crate::state::lock(&OUTPUTS);
                    o.push((id, out.clone()));
                    let n = o.len().saturating_sub(KEEP_OUTPUTS);
                    o.drain(..n);
                }
                JobEvent { status: JobStatus::Done, progress_pct: 100, output_path: Some(out.to_string_lossy().into_owned()), ..base }
            }
            Err(e) => {
                tracing::warn!("job #{id} '{}' failed: {e}", base.label);
                JobEvent { status: JobStatus::Error, error: Some(e), ..base }
            }
        };
        send(&done);
    });
    id
}

/// Output of a finished job (for "Show in Explorer").
pub fn output_of(id: u64) -> Option<PathBuf> {
    crate::state::lock(&OUTPUTS).iter().find(|(i, _)| *i == id).map(|(_, p)| p.clone())
}

/// Explorer picks the new item up immediately.
fn refresh_parent(out: &Path) {
    use crate::win32::util::WideString;
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_UPDATEDIR, SHCNF_PATHW};
    if let Some(dir) = out.parent() {
        let w = WideString::new(&dir.to_string_lossy());
        // SAFETY: the path string outlives the synchronous notification.
        unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, Some(w.pcwstr().0 as *const _), None) };
    }
}

/// First free `stem.ext`, `stem_1.ext`, `stem_2.ext`, … in `dir` (pure; `exists` injected).
pub fn unique_path(dir: &Path, stem: &str, ext: Option<&str>, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let name = |n: u32| {
        let s = if n == 0 { stem.to_string() } else { format!("{stem}_{n}") };
        match ext {
            Some(e) if !e.is_empty() => format!("{s}.{e}"),
            _ => s,
        }
    };
    (0..100_000).map(|n| dir.join(name(n))).find(|p| !exists(p)).unwrap_or_else(|| dir.join(name(100_000)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_state_flags_and_child_guard() {
        let c = CancelState::new();
        assert!(c.check().is_ok());
        {
            // PID 0 is never opened; the guard clears it on drop.
            let _g = c.track_child(0);
        }
        assert_eq!(c.child_pid.load(Ordering::Acquire), 0);
        assert!(c.cancel(), "first cancel");
        assert!(!c.cancel(), "second cancel is a no-op");
        assert!(c.is_cancelled());
        assert_eq!(c.check(), Err(cancelled_message()));
        assert!(!cancel(u64::MAX), "unknown job");
    }

    #[test]
    fn collision_suffix() {
        let dir = Path::new(r"C:\D");
        assert_eq!(unique_path(dir, "file", Some("webp"), |_| false), PathBuf::from(r"C:\D\file.webp"));
        let taken = [PathBuf::from(r"C:\D\file.webp")];
        assert_eq!(unique_path(dir, "file", Some("webp"), |p| taken.contains(&p.to_path_buf())), PathBuf::from(r"C:\D\file_1.webp"));
        let taken = [PathBuf::from(r"C:\D\pack"), PathBuf::from(r"C:\D\pack_1")];
        assert_eq!(unique_path(dir, "pack", None, |p| taken.contains(&p.to_path_buf())), PathBuf::from(r"C:\D\pack_2"));
    }
}
