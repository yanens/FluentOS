//! RAII owners for every raw Win32 handle FluentOS creates. Each wrapper frees
//! its handle exactly once in `Drop`; none of them are `Clone`.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, ReleaseDC, HDC, HGDIOBJ};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

/// `SetWindowsHookExW` hook removed with `UnhookWindowsHookEx`.
#[derive(Debug)]
pub struct OwnedWindowsHook(windows::Win32::UI::WindowsAndMessaging::HHOOK);

impl OwnedWindowsHook {
    pub fn new(h: windows::Win32::UI::WindowsAndMessaging::HHOOK) -> Option<Self> {
        (!h.is_invalid()).then_some(Self(h))
    }
}

impl Drop for OwnedWindowsHook {
    fn drop(&mut self) {
        // SAFETY: hook installed by this thread and unhooked once.
        if let Err(e) = unsafe { windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(self.0) } {
            tracing::warn!("UnhookWindowsHookEx failed: {e}");
        }
    }
}

/// Kernel object handle closed with `CloseHandle`.
#[derive(Debug)]
pub struct OwnedHandle(HANDLE);

impl OwnedHandle {
    /// Takes ownership. Returns `None` for null / `INVALID_HANDLE_VALUE`.
    pub fn new(h: HANDLE) -> Option<Self> {
        (!h.is_invalid() && !h.0.is_null()).then_some(Self(h))
    }
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: we own a valid handle and close it exactly once.
        if let Err(e) = unsafe { CloseHandle(self.0) } {
            tracing::warn!("CloseHandle failed: {e}");
        }
    }
}

/// Icon handle destroyed with `DestroyIcon`.
#[derive(Debug)]
pub struct OwnedIcon(HICON);

impl OwnedIcon {
    pub fn new(h: HICON) -> Option<Self> {
        (!h.is_invalid()).then_some(Self(h))
    }
    pub fn raw(&self) -> HICON {
        self.0
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // SAFETY: owned icon, destroyed once.
        if let Err(e) = unsafe { DestroyIcon(self.0) } {
            tracing::warn!("DestroyIcon failed: {e}");
        }
    }
}

/// Device context: either obtained with `GetDC` (released) or created (deleted).
#[derive(Debug)]
pub enum OwnedHdc {
    Window { hwnd: Option<HWND>, hdc: HDC },
    Created(HDC),
}

impl OwnedHdc {
    pub fn raw(&self) -> HDC {
        match self {
            OwnedHdc::Window { hdc, .. } | OwnedHdc::Created(hdc) => *hdc,
        }
    }
}

impl Drop for OwnedHdc {
    fn drop(&mut self) {
        // SAFETY: each variant is released with its matching API exactly once.
        unsafe {
            match self {
                OwnedHdc::Window { hwnd, hdc } => {
                    ReleaseDC(*hwnd, *hdc);
                }
                OwnedHdc::Created(hdc) => {
                    let _ = DeleteDC(*hdc);
                }
            }
        }
    }
}

/// GDI object (bitmap, region, brush…) deleted with `DeleteObject`.
#[derive(Debug)]
pub struct OwnedGdiObject(HGDIOBJ);

impl OwnedGdiObject {
    pub fn new(h: impl Into<HGDIOBJ>) -> Option<Self> {
        let h = h.into();
        (!h.is_invalid()).then_some(Self(h))
    }
    pub fn raw(&self) -> HGDIOBJ {
        self.0
    }
    /// Gives up ownership (e.g. after `SetWindowRgn` takes the region).
    pub fn into_raw(self) -> HGDIOBJ {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

impl Drop for OwnedGdiObject {
    fn drop(&mut self) {
        // SAFETY: owned GDI object, deleted once.
        if !unsafe { DeleteObject(self.0) }.as_bool() {
            tracing::warn!("DeleteObject failed");
        }
    }
}

/// COM apartment membership for the current thread (`CoUninitialize` on drop).
#[derive(Debug)]
pub struct ComApartment {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl ComApartment {
    pub fn init(model: COINIT) -> windows::core::Result<Self> {
        // SAFETY: paired with CoUninitialize in Drop on the same thread (type is !Send).
        unsafe { CoInitializeEx(None, model) }.ok()?;
        Ok(Self { _not_send: std::marker::PhantomData })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: balances a successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() };
    }
}

/// Module loaded with `LoadLibraryExW` (e.g. as a resource-only datafile), released with `FreeLibrary`.
#[derive(Debug)]
pub struct OwnedModule(windows::Win32::Foundation::HMODULE);

impl OwnedModule {
    pub fn new(h: windows::Win32::Foundation::HMODULE) -> Option<Self> {
        (!h.is_invalid()).then_some(Self(h))
    }
    pub fn raw(&self) -> windows::Win32::Foundation::HMODULE {
        self.0
    }
}

impl Drop for OwnedModule {
    fn drop(&mut self) {
        // SAFETY: owned module handle from LoadLibraryExW, freed once.
        if let Err(e) = unsafe { windows::Win32::Foundation::FreeLibrary(self.0) } {
            tracing::debug!("FreeLibrary failed: {e}");
        }
    }
}
