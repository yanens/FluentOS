//! OLE drag-reveal for the `FluentOSDrawerEdge` strip (v2-Hotfix 1).
//!
//! During an Explorer / Desktop `DoDragDrop` the system sends *no*
//! `WM_MOUSEMOVE` / `WM_MOUSEHOVER` to other windows — only `IDropTarget`
//! callbacks on windows registered with `RegisterDragDrop`. So the strip gets
//! a native drop target (on `fluent-shell`, an OLE STA):
//!
//! * `DragEnter` — a `CF_HDROP` payload (and no fullscreen app) opens the
//!   drawer *without activating it* (`Trigger::Drag`); effect is always COPY.
//! * `DragLeave` — arms the 700 ms grace dismiss.
//! * `Drop` — the paths go straight to the drawer's smart routing.
//!
//! The effect is never `DROPEFFECT_MOVE`: the source files stay where they are.

use crate::win32::{app_drawer, clipboard, mini_player, shell_ops};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HWND, POINTL, S_OK};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows_core::{implement, Ref};

/// `OleInitialize` for the current thread (STA); `OleUninitialize` on drop.
#[derive(Debug)]
pub struct OwnedOleInit {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl OwnedOleInit {
    pub fn init() -> windows::core::Result<Self> {
        // SAFETY: paired with OleUninitialize in Drop on the same thread (type is !Send).
        unsafe { OleInitialize(None) }?;
        Ok(Self { _not_send: std::marker::PhantomData })
    }
}

impl Drop for OwnedOleInit {
    fn drop(&mut self) {
        // SAFETY: balances a successful OleInitialize on this thread.
        unsafe { OleUninitialize() };
    }
}

/// A `RegisterDragDrop` registration; `RevokeDragDrop` on drop — which must
/// happen *before* the window is destroyed.
#[derive(Debug)]
pub struct OwnedDropTarget {
    hwnd: HWND,
}

impl OwnedDropTarget {
    pub fn register(hwnd: HWND, target: &IDropTarget) -> windows::core::Result<Self> {
        // SAFETY: our own window, registered on its owning OLE-initialized thread.
        unsafe { RegisterDragDrop(hwnd, target) }?;
        Ok(Self { hwnd })
    }
}

impl Drop for OwnedDropTarget {
    fn drop(&mut self) {
        // SAFETY: revokes our own registration while the window still exists.
        if let Err(e) = unsafe { RevokeDragDrop(self.hwnd) } {
            tracing::debug!("RevokeDragDrop failed: {e}");
        }
    }
}

/// A `STGMEDIUM` returned by `IDataObject::GetData`; `ReleaseStgMedium` on drop.
pub struct OwnedStgMedium(STGMEDIUM);

impl OwnedStgMedium {
    pub fn new(m: STGMEDIUM) -> Self {
        Self(m)
    }

    /// The `HGLOBAL` contents parsed as a `CF_HDROP` list (empty for other media).
    pub fn hdrop_paths(&self) -> Vec<String> {
        if self.0.tymed != TYMED_HGLOBAL.0 as u32 {
            return Vec::new();
        }
        // SAFETY: tymed says the union holds an HGLOBAL; it is locked only for the copy.
        unsafe {
            let h = self.0.u.hGlobal;
            let p = GlobalLock(h) as *const u8;
            if p.is_null() {
                return Vec::new();
            }
            let bytes = std::slice::from_raw_parts(p, GlobalSize(h)).to_vec();
            let _ = GlobalUnlock(h);
            clipboard::parse_hdrop(&bytes)
        }
    }
}

impl Drop for OwnedStgMedium {
    fn drop(&mut self) {
        // SAFETY: releases the medium (and pUnkForRelease) exactly once.
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

fn hdrop_format() -> FORMATETC {
    FORMATETC { cfFormat: clipboard::CF_HDROP as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

fn has_hdrop(data: &IDataObject) -> bool {
    // SAFETY: plain query on the source's data object.
    unsafe { data.QueryGetData(&hdrop_format()) == S_OK }
}

/// `CF_HDROP` paths of a data object (GetData → OwnedStgMedium → parse_hdrop).
fn hdrop_paths(data: &IDataObject) -> Vec<String> {
    // SAFETY: GetData hands us a medium we own; OwnedStgMedium releases it.
    match unsafe { data.GetData(&hdrop_format()) } {
        Ok(m) => OwnedStgMedium::new(m).hdrop_paths(),
        Err(e) => {
            tracing::debug!("edge drop: GetData(CF_HDROP) failed: {e}");
            Vec::new()
        }
    }
}

/// COPY when the payload is acceptable, else NONE — never MOVE.
pub fn drop_effect(valid: bool) -> DROPEFFECT {
    if valid {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

fn set_effect(out: *mut DROPEFFECT, valid: bool) {
    if !out.is_null() {
        // SAFETY: OLE passes a valid in/out pointer.
        unsafe { *out = drop_effect(valid) };
    }
}

#[implement(IDropTarget)]
pub struct DrawerEdgeDropTarget {
    valid: AtomicBool,
}

impl DrawerEdgeDropTarget {
    pub fn new_target() -> IDropTarget {
        Self { valid: AtomicBool::new(false) }.into()
    }
}

impl IDropTarget_Impl for DrawerEdgeDropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let valid = data.as_ref().is_some_and(has_hdrop) && !shell_ops::is_fullscreen_active();
        self.valid.store(valid, Ordering::Relaxed);
        set_effect(effect, valid);
        if valid {
            app_drawer::on_edge_drag_enter();
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        set_effect(effect, self.valid.load(Ordering::Relaxed));
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if self.valid.swap(false, Ordering::Relaxed) {
            app_drawer::on_edge_drag_leave();
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let valid = self.valid.swap(false, Ordering::Relaxed);
        let paths = if valid { data.as_ref().map(hdrop_paths).unwrap_or_default() } else { Vec::new() };
        set_effect(effect, valid && !paths.is_empty());
        app_drawer::on_edge_drop(paths.into_iter().map(std::path::PathBuf::from).collect());
        Ok(())
    }
}

/// The `mini-player` edge pill's drop target: a media file (or a folder that
/// may contain media) reveals the player without activation; the drop enqueues
/// the files (playing them when nothing plays yet). COPY only, never MOVE.
#[implement(IDropTarget)]
pub struct PlayerPillDropTarget {
    valid: AtomicBool,
}

/// Pure: does a dragged path list contain something the player can take?
pub fn player_accepts(paths: &[String], is_dir: impl Fn(&str) -> bool) -> bool {
    paths.iter().any(|p| crate::media_registry::is_media_path(p) || is_dir(p))
}

impl IDropTarget_Impl for PlayerPillDropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let valid = !shell_ops::is_fullscreen_active()
            && data.as_ref().is_some_and(|d| has_hdrop(d) && player_accepts(&hdrop_paths(d), |p| std::path::Path::new(p).is_dir()));
        self.valid.store(valid, Ordering::Relaxed);
        set_effect(effect, valid);
        if valid {
            mini_player::on_pill_drag_enter();
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        set_effect(effect, self.valid.load(Ordering::Relaxed));
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if self.valid.swap(false, Ordering::Relaxed) {
            mini_player::on_pill_drag_leave();
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let valid = self.valid.swap(false, Ordering::Relaxed);
        let paths = if valid { data.as_ref().map(hdrop_paths).unwrap_or_default() } else { Vec::new() };
        set_effect(effect, valid && !paths.is_empty());
        if !paths.is_empty() {
            tracing::info!("player pill: drop of {} item(s)", paths.len());
            // Off the OLE callback: expansion walks folders.
            std::thread::spawn(move || crate::player_commands::add_paths_and_notify(paths.into_iter().map(std::path::PathBuf::from).collect(), None));
        }
        Ok(())
    }
}

/// Shell thread: registers the player pill's drop target.
pub fn register_player_pill(hwnd: HWND) -> Option<OwnedDropTarget> {
    let target: IDropTarget = PlayerPillDropTarget { valid: AtomicBool::new(false) }.into();
    match OwnedDropTarget::register(hwnd, &target) {
        Ok(t) => {
            tracing::info!("player edge pill: RegisterDragDrop = S_OK");
            Some(t)
        }
        Err(e) => {
            tracing::warn!("player edge pill: RegisterDragDrop failed: {e}; drop media on the player card instead");
            None
        }
    }
}

/// Shell thread: registers the strip's drop target (logs the HRESULT).
pub fn register_strip(hwnd: HWND) -> Option<OwnedDropTarget> {
    let target = DrawerEdgeDropTarget::new_target();
    match OwnedDropTarget::register(hwnd, &target) {
        Ok(t) => {
            tracing::info!("drawer edge strip: RegisterDragDrop = S_OK");
            Some(t)
        }
        Err(e) => {
            tracing::error!("drawer edge strip: RegisterDragDrop failed: {e}; drag-reveal unavailable");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::STGMEDIUM_0;
    use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};

    fn hglobal_medium(bytes: &[u8]) -> STGMEDIUM {
        // SAFETY: a fresh movable block, filled while locked; ReleaseStgMedium frees it.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
            let p = GlobalLock(h) as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: std::mem::ManuallyDrop::new(None) }
        }
    }

    #[test]
    fn stg_medium_hdrop_extraction_roundtrip() {
        let paths = vec![r"C:\Users\you\Desktop\报告.docx".to_string(), r"D:\Work\Projects".to_string()];
        let m = OwnedStgMedium::new(hglobal_medium(&clipboard::build_hdrop(&paths)));
        assert_eq!(m.hdrop_paths(), paths);
        drop(m); // ReleaseStgMedium → GlobalFree, exactly once.
        let empty = OwnedStgMedium::new(hglobal_medium(&clipboard::build_hdrop(&[])));
        assert!(empty.hdrop_paths().is_empty());
        // A non-HGLOBAL medium yields nothing (and releases as TYMED_NULL).
        let null = OwnedStgMedium::new(STGMEDIUM { tymed: 0, u: STGMEDIUM_0 { hGlobal: Default::default() }, pUnkForRelease: std::mem::ManuallyDrop::new(None) });
        assert!(null.hdrop_paths().is_empty());
    }

    #[test]
    fn player_pill_accepts_media_or_folders_only() {
        let no_dirs = |_: &str| false;
        assert!(player_accepts(&[r"C:\a.txt".into(), r"C:\m\Song.FLAC".into()], no_dirs));
        assert!(player_accepts(&[r"C:\v\clip.mov".into()], no_dirs));
        assert!(!player_accepts(&[r"C:\a.txt".into(), r"C:\b.png".into()], no_dirs));
        assert!(!player_accepts(&[], no_dirs));
        assert!(player_accepts(&[r"D:\Music".into()], |p| p == r"D:\Music"));
    }

    #[test]
    fn drop_effect_is_copy_or_none_never_move() {
        assert_eq!(drop_effect(true), DROPEFFECT_COPY);
        assert_eq!(drop_effect(false), DROPEFFECT_NONE);
        assert_eq!(hdrop_format().cfFormat, 15);
        assert_eq!(hdrop_format().tymed, TYMED_HGLOBAL.0 as u32);
    }
}
