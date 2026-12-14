//! Job feedback without a third WebView: a native Windows toast (WinRT
//! `ToastNotificationManager`) when Smart Extract / Compress / image jobs
//! finish or fail. Clicking it (or its button) reveals the output. If toasts
//! are unavailable, a finished output is revealed in Explorer instead.
//!
//! Unpackaged apps need a registered AppUserModelID: `HKCU\Software\Classes\
//! AppUserModelId\FluentOS.v2` (`DisplayName = FluentOS`), written once.

use crate::win32::jobs::JobKind;
use crate::win32::{explorer_ctx, shell_ops};
use crate::win32::util::WideString;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::core::{IInspectable, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ};

pub const AUMID: &str = "FluentOS.v2";

/// XML-escapes toast text.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Toast XML: title, body and (when there is an output) a "show" button.
pub fn toast_xml(title: &str, body: &str, reveal_button: bool) -> String {
    let show = crate::i18n::pick("在资源管理器中显示", "Show in Explorer");
    let actions = if reveal_button { format!(r#"<actions><action content="{show}" arguments="reveal" activationType="foreground"/></actions>"#) } else { String::new() };
    format!(
        r#"<toast launch="reveal"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{actions}</toast>"#,
        xml_escape(title),
        xml_escape(body)
    )
}

/// Registers the AUMID's display name once per process (idempotent).
fn ensure_aumid() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        let sub = WideString::new(&format!(r"Software\Classes\AppUserModelId\{AUMID}"));
        let name = WideString::new("DisplayName");
        let data: Vec<u8> = "FluentOS".encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect();
        let mut key = HKEY::default();
        // SAFETY: creates/opens our own per-user key and writes one REG_SZ value.
        unsafe {
            if RegCreateKeyExW(HKEY_CURRENT_USER, sub.pcwstr(), None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None) != ERROR_SUCCESS {
                tracing::warn!("toast AUMID registration failed");
                return false;
            }
            let ok = RegSetValueExW(key, name.pcwstr(), None, REG_SZ, Some(&data)) == ERROR_SUCCESS;
            let _ = RegCloseKey(key);
            ok
        }
    })
}

fn show_toast(title: &str, body: &str, output: Option<PathBuf>) -> windows::core::Result<()> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(toast_xml(title, body, output.is_some())))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    if let Some(out) = output {
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
            let p = out.to_string_lossy().into_owned();
            explorer_ctx::post(move || {
                shell_ops::reveal_in_explorer(&p);
            });
            Ok(())
        }))?;
    }
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)
}

/// A background job ended. Runs the toast on the context STA (WinRT needs an
/// apartment); `auto_reveal` also selects the output in Explorer.
/// `toast = false` (v3.4: a job-progress card shows the result): no toast and
/// no fallback reveal — only an explicit `auto_reveal` opens Explorer.
pub fn job_finished(kind: JobKind, result: Result<PathBuf, String>, auto_reveal: bool, toast: bool) {
    explorer_ctx::post(move || {
        let (title, body, output) = match &result {
            Ok(out) => (
                kind.title(true).to_string(),
                out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| out.display().to_string()),
                Some(out.clone()),
            ),
            Err(e) => (kind.title(false).to_string(), e.clone(), None),
        };
        let shown = toast && ensure_aumid() && {
            match show_toast(&title, &body, output.clone()) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("job toast failed: {e}");
                    false
                }
            }
        };
        // No toast → reveal instead, so a finished job never goes unnoticed.
        let reveal = auto_reveal || (toast && !shown);
        if let Some(out) = output.filter(|_| reveal) {
            shell_ops::reveal_in_explorer(&out.to_string_lossy());
        }
        tracing::info!("job feedback: toast={shown}, card={}, revealed={}", !toast, result.is_ok() && reveal);
    });
}

/// A short informational toast (no button), e.g. "已固定到资源抽屉".
pub fn info(title: String, body: String) {
    explorer_ctx::post(move || {
        if ensure_aumid() {
            if let Err(e) = show_toast(&title, &body, None) {
                tracing::warn!("info toast failed: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_text_is_escaped() {
        assert_eq!(xml_escape(r#"a<b>&"c"'d"#), "a&lt;b&gt;&amp;&quot;c&quot;&apos;d");
        assert_eq!(xml_escape("x\u{7}y 解压"), "xy 解压");
        let xml = toast_xml(JobKind::Extract.title(true), "<a> & b.zip", true);
        assert!(xml.contains("<text>智能解压完成</text><text>&lt;a&gt; &amp; b.zip</text>"));
        assert_eq!(JobKind::Resize.title(false), "图片缩放失败");
        assert!(xml.contains(r#"arguments="reveal""#));
        assert!(!toast_xml("t", "b", false).contains("<actions>"));
    }

    /// Manual: shows a real toast (`cargo test toast_live -- --ignored`).
    #[test]
    #[ignore]
    fn toast_live() {
        let _com = crate::win32::raii::ComApartment::init(windows::Win32::System::Com::COINIT_APARTMENTTHREADED).unwrap();
        assert!(ensure_aumid());
        show_toast(JobKind::Compress.title(true), "demo.zip", Some(std::env::temp_dir())).unwrap();
    }
}
