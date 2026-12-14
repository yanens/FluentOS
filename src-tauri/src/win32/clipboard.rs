//! Real Windows clipboard interop for the Smart Capsule menu.
//!
//! * `CF_HDROP` (+ `Preferred DropEffect`) — Copy / Cut / Paste files that
//!   interoperate both ways with File Explorer's `Ctrl+C` / `Ctrl+X` / `Ctrl+V`.
//! * `CF_DIB` (+ registered `PNG`) — "Copy Image": the decoded pixels, so
//!   `Ctrl+V` pastes the picture itself into chat apps, Office, Notion, …
//! * `CF_UNICODETEXT` — Copy Path / Copy Text Content.
//!
//! `OpenClipboard`/`CloseClipboard`, `GlobalAlloc`/`GlobalFree` and
//! `GlobalLock`/`GlobalUnlock` are wrapped in RAII guards; memory handed to
//! `SetClipboardData` is released from our ownership only on success.
//! Paste goes through `SHFileOperationW` with `FOF_ALLOWUNDO |
//! FOF_RENAMEONCOLLISION` — nothing is ever overwritten or deleted.

use crate::win32::util::{hwnd_from, WideString};
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

pub const CF_DIB: u32 = 8;
pub const CF_UNICODETEXT: u32 = 13;
pub const CF_HDROP: u32 = 15;
pub const DROPEFFECT_COPY: u32 = 1;
pub const DROPEFFECT_MOVE: u32 = 2;
/// `sizeof(DROPFILES)`: pFiles, POINT pt, BOOL fNC, BOOL fWide.
pub const DROPFILES_SIZE: usize = 20;
const BIH_SIZE: usize = 40;
/// Refuse to put absurdly large bitmaps on the clipboard (~256 MB of BGRA).
const MAX_PIXELS: u64 = 64_000_000;
/// "Copy Text Content" limit.
pub const MAX_TEXT_BYTES: u64 = 256 * 1024;

/// Hidden clipboard-owner window (created on the `fluent-ctx` STA).
static OWNER: AtomicIsize = AtomicIsize::new(0);

pub fn set_owner(hwnd: isize) {
    OWNER.store(hwnd, Ordering::Release);
}

// ───────────────────────────── pure buffers ─────────────────────────────

/// `DROPFILES` header + double-NUL-terminated UTF-16 path list (`fWide = TRUE`).
pub fn build_hdrop(paths: &[String]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DROPFILES_SIZE + paths.iter().map(|p| (p.len() + 1) * 2).sum::<usize>() + 2);
    out.extend_from_slice(&(DROPFILES_SIZE as u32).to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0i32.to_le_bytes()); // fNC
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide
    for p in paths {
        for u in p.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// Parses a `CF_HDROP` block (wide or ANSI) back into paths.
pub fn parse_hdrop(buf: &[u8]) -> Vec<String> {
    if buf.len() < DROPFILES_SIZE {
        return Vec::new();
    }
    let off = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let wide = i32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]) != 0;
    let Some(list) = buf.get(off..) else { return Vec::new() };
    let mut out = Vec::new();
    if wide {
        let units: Vec<u16> = list.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        for part in units.split(|&u| u == 0) {
            if part.is_empty() {
                break; // the terminating double NUL
            }
            out.push(String::from_utf16_lossy(part));
        }
    } else {
        for part in list.split(|&b| b == 0) {
            if part.is_empty() {
                break;
            }
            out.push(String::from_utf8_lossy(part).into_owned());
        }
    }
    out
}

/// 32-bit bottom-up `BITMAPINFOHEADER` + BGRA rows (the most widely accepted `CF_DIB`).
pub fn build_dib(img: &RgbaImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let stride = w as usize * 4;
    let mut out = Vec::with_capacity(BIH_SIZE + stride * h as usize);
    out.extend_from_slice(&(BIH_SIZE as u32).to_le_bytes()); // biSize
    out.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(h as i32).to_le_bytes()); // biHeight > 0 = bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&((stride * h as usize) as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&[0u8; 16]); // ppm x/y, clrUsed, clrImportant
    let raw = img.as_raw();
    for y in (0..h as usize).rev() {
        for px in raw[y * stride..(y + 1) * stride].chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    out
}

/// UTF-16 + NUL for `CF_UNICODETEXT`.
pub fn utf16z_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()
}

/// `true` when `bytes` is UTF-8 text worth copying (no NULs; BOM tolerated).
pub fn text_content(bytes: &[u8]) -> Option<&str> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let s = std::str::from_utf8(bytes).ok()?;
    (!s.contains('\0')).then_some(s)
}

// ───────────────────────────── RAII ─────────────────────────────

struct OpenGuard;

impl OpenGuard {
    /// Another app may hold the clipboard briefly: retry for ~200 ms.
    fn open() -> Result<Self, String> {
        let owner = OWNER.load(Ordering::Acquire);
        let owner: Option<HWND> = (owner != 0).then(|| hwnd_from(owner));
        for _ in 0..14 {
            // SAFETY: paired with CloseClipboard in Drop.
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        Err("the clipboard is busy (another app has it open)".into())
    }
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        // SAFETY: we opened it.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Movable global memory; freed on drop unless handed to the clipboard.
struct OwnedGlobal(HGLOBAL);

impl OwnedGlobal {
    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        // SAFETY: allocation checked; filled through a lock guard.
        let h = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) }.map_err(|e| format!("GlobalAlloc: {e}"))?;
        let owned = Self(h);
        {
            let lock = LockGuard::new(h).ok_or("GlobalLock failed")?;
            // SAFETY: the block is at least `bytes.len()` bytes and locked.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), lock.ptr, bytes.len()) };
        }
        Ok(owned)
    }

    fn release(self) -> HGLOBAL {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

impl Drop for OwnedGlobal {
    fn drop(&mut self) {
        // SAFETY: still ours (not given to the clipboard).
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

struct LockGuard {
    h: HGLOBAL,
    ptr: *mut u8,
}

impl LockGuard {
    fn new(h: HGLOBAL) -> Option<Self> {
        // SAFETY: valid movable handle; unlocked in Drop.
        let ptr = unsafe { GlobalLock(h) } as *mut u8;
        (!ptr.is_null()).then_some(Self { h, ptr })
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        // SAFETY: balances GlobalLock (returns Err when the count reaches 0 — expected).
        let _ = unsafe { GlobalUnlock(self.h) };
    }
}

pub(crate) fn register(name: &str) -> u32 {
    // SAFETY: plain registration of a named format.
    unsafe { RegisterClipboardFormatW(WideString::new(name).pcwstr()) }
}

/// Clipboard must be open. Ownership moves to the system on success only.
fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
    let mem = OwnedGlobal::from_bytes(bytes)?;
    // SAFETY: open clipboard; the handle is movable global memory.
    unsafe { SetClipboardData(format, Some(HANDLE(mem.0 .0))) }.map_err(|e| format!("SetClipboardData({format}): {e}"))?;
    let _ = mem.release();
    Ok(())
}

/// Clipboard must be open.
fn get(format: u32) -> Option<Vec<u8>> {
    // SAFETY: open clipboard; the returned handle stays owned by the system.
    let h = unsafe { GetClipboardData(format) }.ok()?;
    let g = HGLOBAL(h.0);
    let lock = LockGuard::new(g)?;
    // SAFETY: locked block of GlobalSize bytes.
    let size = unsafe { GlobalSize(g) };
    // SAFETY: as above.
    Some(unsafe { std::slice::from_raw_parts(lock.ptr, size) }.to_vec())
}

fn replace_with(items: &[(u32, Vec<u8>)]) -> Result<(), String> {
    let _open = OpenGuard::open()?;
    // SAFETY: clipboard open by us.
    unsafe { EmptyClipboard() }.map_err(|e| format!("EmptyClipboard: {e}"))?;
    for (fmt, bytes) in items {
        put(*fmt, bytes)?;
    }
    Ok(())
}

// ───────────────────────────── public API ─────────────────────────────

/// Cheap (no open): drives the Paste button.
pub fn has_clipboard_files() -> bool {
    // SAFETY: plain format query.
    unsafe { IsClipboardFormatAvailable(CF_HDROP) }.is_ok()
}

pub fn copy_files_to_clipboard(paths: &[String], cut: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Err("nothing to copy".into());
    }
    let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
    replace_with(&[(CF_HDROP, build_hdrop(paths)), (register("Preferred DropEffect"), effect.to_le_bytes().to_vec())])?;
    tracing::info!("clipboard: {} file(s) {}", paths.len(), if cut { "cut" } else { "copied" });
    Ok(())
}

/// Files on the clipboard and whether they were *cut*.
pub fn read_clipboard_files() -> Result<(Vec<String>, bool), String> {
    let _open = OpenGuard::open()?;
    let files = get(CF_HDROP).map(|b| parse_hdrop(&b)).unwrap_or_default();
    let effect = get(register("Preferred DropEffect")).filter(|b| b.len() >= 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(DROPEFFECT_COPY);
    Ok((files, effect & DROPEFFECT_MOVE != 0 && effect & DROPEFFECT_COPY == 0))
}

pub fn clear() {
    if let Ok(_open) = OpenGuard::open() {
        // SAFETY: clipboard open by us.
        let _ = unsafe { EmptyClipboard() };
    }
}

/// Sources a paste into `dir` should actually process (cut into the same folder is a no-op).
pub fn paste_sources(files: &[String], dir: &Path, cut: bool) -> Vec<PathBuf> {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
    let target = norm(dir);
    files
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .filter(|p| !(cut && p.parent().is_some_and(|d| norm(d) == target)))
        .collect()
}

/// Pastes `files` (read with [`read_clipboard_files`] on the clipboard thread)
/// into `target_dir`: copy, or move for a cut. Never overwrites (rename on collision).
pub async fn paste_files(target_dir: &str, files: Vec<String>, cut: bool) -> Result<usize, String> {
    let dir = PathBuf::from(target_dir);
    if !dir.is_dir() {
        return Err(format!("{target_dir} is not a folder"));
    }
    let sources = paste_sources(&files, &dir, cut);
    if sources.is_empty() {
        return Ok(0);
    }
    use windows::Win32::UI::Shell::{FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION, FO_COPY, FO_MOVE};
    let func = if cut { FO_MOVE } else { FO_COPY };
    let flags = FOF_ALLOWUNDO.0 | FOF_RENAMEONCOLLISION.0 | FOF_NOCONFIRMMKDIR.0;
    let n = sources.len();
    crate::win32::shell_ops::shell_file_op(func, sources, Some(dir), flags).await?;
    tracing::info!("clipboard: pasted {n} item(s) into {target_dir} ({})", if cut { "move" } else { "copy" });
    Ok(n)
}

pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    replace_with(&[(CF_UNICODETEXT, utf16z_bytes(text))])
}

/// Decodes the image and places both `CF_DIB` and `PNG` on the clipboard.
pub fn copy_image_to_clipboard(path: &str) -> Result<(), String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("{path}: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("{path}: {e}"))?
        .decode()
        .map_err(|e| format!("cannot decode image: {e}"))?;
    if u64::from(img.width()) * u64::from(img.height()) > MAX_PIXELS {
        return Err("image is too large for the clipboard".into());
    }
    let rgba = img.to_rgba8();
    let png = crate::win32::icons::encode_png(&rgba).ok_or("PNG encode failed")?;
    replace_with(&[(CF_DIB, build_dib(&rgba)), (register("PNG"), png)])?;
    tracing::info!("clipboard: image {}x{} copied", rgba.width(), rgba.height());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdrop_roundtrip_is_double_nul_terminated() {
        let paths = vec![r"C:\Users\you\Desktop\a.png".to_string(), r"D:\照片\b c.jpg".to_string(), r"\\server\share\x".to_string()];
        let buf = build_hdrop(&paths);
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), DROPFILES_SIZE as u32, "pFiles");
        assert_eq!(i32::from_le_bytes(buf[16..20].try_into().unwrap()), 1, "fWide");
        assert_eq!(&buf[buf.len() - 4..], &[0, 0, 0, 0], "last path NUL + list NUL");
        let expected_len = DROPFILES_SIZE + paths.iter().map(|p| (p.encode_utf16().count() + 1) * 2).sum::<usize>() + 2;
        assert_eq!(buf.len(), expected_len);
        assert_eq!(parse_hdrop(&buf), paths);
        assert!(parse_hdrop(&build_hdrop(&[])).is_empty());
        assert!(parse_hdrop(&buf[..10]).is_empty(), "truncated header");
    }

    #[test]
    fn hdrop_parses_ansi_lists() {
        let mut buf = vec![0u8; DROPFILES_SIZE];
        buf[0] = DROPFILES_SIZE as u8; // fWide = 0
        buf.extend_from_slice(b"C:\\a.txt\0C:\\b.txt\0\0");
        assert_eq!(parse_hdrop(&buf), vec![r"C:\a.txt".to_string(), r"C:\b.txt".to_string()]);
    }

    #[test]
    fn dib_is_bottom_up_bgra() {
        let mut img = RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255])); // top-left red
        img.put_pixel(1, 1, image::Rgba([0, 0, 255, 128])); // bottom-right blue
        let dib = build_dib(&img);
        assert_eq!(dib.len(), BIH_SIZE + 16);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2, "positive height = bottom-up");
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
        // First stored row is the image's bottom row: (0,1) transparent, (1,1) blue → BGRA.
        assert_eq!(&dib[BIH_SIZE + 4..BIH_SIZE + 8], &[255, 0, 0, 128]);
        // Last stored row is the top row: (0,0) red → BGRA = 0,0,255,255.
        assert_eq!(&dib[BIH_SIZE + 8..BIH_SIZE + 12], &[0, 0, 255, 255]);
    }

    #[test]
    fn text_helpers() {
        assert_eq!(utf16z_bytes("A"), vec![0x41, 0, 0, 0]);
        assert_eq!(text_content(b"\xEF\xBB\xBFhello"), Some("hello"));
        assert_eq!(text_content(b"bin\0ary"), None);
        assert_eq!(text_content(&[0xff, 0xfe, 0x00]), None);
    }

    #[test]
    fn cut_into_the_same_folder_is_skipped() {
        let files = vec![r"C:\Desk\a.txt".to_string(), r"C:\Other\b.txt".to_string(), "relative.txt".to_string()];
        assert_eq!(paste_sources(&files, Path::new(r"C:\desk\"), true), vec![PathBuf::from(r"C:\Other\b.txt")]);
        assert_eq!(paste_sources(&files, Path::new(r"C:\Desk"), false).len(), 2, "copy duplicates (renamed on collision)");
    }
}
