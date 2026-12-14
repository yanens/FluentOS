//! Dedicated single-threaded-apartment worker with a real message pump.
//!
//! Shell COM (`IApplicationActivationManager`, `ShellExecuteW`, audio/network
//! event sinks) must never run on Tokio's MTA threads; callers post closures here.

use crate::win32::raii::ComApartment;
use std::any::Any;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG, PM_NOREMOVE, WM_APP, WM_QUIT,
};

pub type Job = Box<dyn FnOnce() + Send + 'static>;
const WM_APP_JOB: u32 = WM_APP + 1;

pub struct StaWorker {
    tx: Mutex<Sender<Job>>,
    thread_id: u32,
}

impl StaWorker {
    /// Spawns the thread. `init` runs inside the apartment before the pump starts;
    /// whatever it returns (COM sinks, etc.) stays alive until the thread exits.
    pub fn spawn<F>(name: &str, init: F) -> std::io::Result<Self>
    where
        F: FnOnce() -> Box<dyn Any> + Send + 'static,
    {
        let (tx, rx) = channel::<Job>();
        let (ready_tx, ready_rx) = channel::<u32>();
        std::thread::Builder::new().name(name.to_string()).spawn(move || run(rx, ready_tx, init))?;
        let thread_id = ready_rx.recv().map_err(|_| std::io::Error::other("STA worker failed to start"))?;
        Ok(Self { tx: Mutex::new(tx), thread_id })
    }

    pub fn post(&self, job: Job) {
        let sent = self.tx.lock().map(|tx| tx.send(job).is_ok()).unwrap_or(false);
        if !sent {
            tracing::warn!("STA worker is gone; job dropped");
            return;
        }
        // SAFETY: wakes the worker's GetMessageW loop.
        if let Err(e) = unsafe { PostThreadMessageW(self.thread_id, WM_APP_JOB, WPARAM(0), LPARAM(0)) } {
            tracing::warn!("PostThreadMessageW(STA) failed: {e}");
        }
    }

    pub fn quit(&self) {
        // SAFETY: posts WM_QUIT to our own worker thread.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

fn run<F>(rx: Receiver<Job>, ready: Sender<u32>, init: F)
where
    F: FnOnce() -> Box<dyn Any>,
{
    let _apartment = match ComApartment::init(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) {
        Ok(a) => Some(a),
        Err(e) => {
            tracing::error!("STA CoInitializeEx failed: {e}");
            None
        }
    };
    let mut msg = MSG::default();
    // SAFETY: forces creation of this thread's message queue before publishing its id.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
    // SAFETY: trivial query.
    let _ = ready.send(unsafe { GetCurrentThreadId() });
    let keepalive = init();

    loop {
        // SAFETY: standard message pump; GetMessageW returns 0 on WM_QUIT and -1 on error.
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            break;
        }
        if msg.hwnd.0.is_null() && msg.message == WM_APP_JOB {
            while let Ok(job) = rx.try_recv() {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                    tracing::error!("STA job panicked");
                }
            }
            continue;
        }
        // SAFETY: dispatching a message retrieved by GetMessageW.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(keepalive); // release COM sinks inside the apartment
}
