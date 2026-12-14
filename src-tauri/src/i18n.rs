//! Bilingual UI (`zh-CN` ↔ `en-US`). The language setting lives in
//! `drawer_config.json` (`auto` by default: the Windows display language
//! decides). The resolved [`Lang`] is process-wide, so every Rust-owned string
//! (tray, toasts, archive subtitles, errors, system tool names) and both
//! WebViews (via `DrawerState.lang` / `ContextPayload.lang`) agree.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

/// Persisted choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageSetting {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

/// Resolved UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

/// `LANGID` → UI language: every Chinese variant (primary id `0x04`:
/// zh-CN, zh-TW, zh-HK, zh-SG, zh-MO) is Chinese; everything else is English.
pub fn lang_from_langid(langid: u16) -> Lang {
    if langid & 0x3FF == 0x04 {
        Lang::ZhCn
    } else {
        Lang::EnUs
    }
}

pub fn system_lang() -> Lang {
    // SAFETY: plain query of the user's UI language.
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    lang_from_langid(id)
}

pub fn resolve_language(setting: LanguageSetting) -> Lang {
    match setting {
        LanguageSetting::Auto => system_lang(),
        LanguageSetting::ZhCn => Lang::ZhCn,
        LanguageSetting::EnUs => Lang::EnUs,
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_current(lang: Lang) {
    CURRENT.store(matches!(lang, Lang::EnUs) as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    #[cfg(test)]
    if let Some(l) = TEST_LANG.with(|c| c.get()) {
        return l;
    }
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::EnUs
    } else {
        Lang::ZhCn
    }
}

pub fn is_zh() -> bool {
    current() == Lang::ZhCn
}

/// The `zh` or `en` text for the current language.
pub fn pick(zh: &'static str, en: &'static str) -> &'static str {
    if is_zh() {
        zh
    } else {
        en
    }
}

/// `tr!("中文 {x}", "English {x}")` → `String` in the current language
/// (inline format captures work in both literals).
#[macro_export]
macro_rules! tr {
    ($zh:literal, $en:literal) => {
        if $crate::i18n::is_zh() { format!($zh) } else { format!($en) }
    };
    ($zh:literal, $en:literal, $($arg:tt)+) => {
        if $crate::i18n::is_zh() { format!($zh, $($arg)+) } else { format!($en, $($arg)+) }
    };
}

// ───────────────────────────── shared texts ─────────────────────────────

pub struct TrayTexts {
    pub open: &'static str,
    pub settings: &'static str,
    pub pause: &'static str,
    /// v4-Step 1 check item.
    pub desktop_icons: &'static str,
    pub player: &'static str,
    pub quit: &'static str,
    pub tooltip: &'static str,
}

pub fn tray_texts(lang: Lang) -> TrayTexts {
    match lang {
        Lang::ZhCn => TrayTexts {
            open: "打开资源抽屉 (Alt+Space)",
            settings: "设置",
            pause: "暂停右键菜单",
            desktop_icons: "隐藏桌面图标",
            player: "迷你播放器",
            quit: "退出 FluentOS",
            tooltip: "FluentOS · 资源抽屉 (Alt+Space)",
        },
        Lang::EnUs => TrayTexts {
            open: "Open Resource Drawer (Alt+Space)",
            settings: "Settings",
            pause: "Pause Right-Click Menu",
            desktop_icons: "Hide Desktop Icons",
            player: "Mini Player",
            quit: "Quit FluentOS",
            tooltip: "FluentOS · Resource Drawer (Alt+Space)",
        },
    }
}

/// Tray "Mini Player" item with the show / tuck hotkey actually registered.
pub fn tray_player_text(lang: Lang, hotkey: Option<&str>) -> String {
    let name = tray_texts(lang).player;
    match hotkey {
        Some(k) => format!("{name} ({k})"),
        None => name.to_string(),
    }
}

/// Default names for created items.
pub fn new_folder_name() -> &'static str {
    pick("新建文件夹", "New folder")
}

pub fn new_text_name() -> &'static str {
    pick("新建文本文档", "New Text Document")
}

#[cfg(test)]
thread_local! {
    /// Per-thread override so parallel tests never see each other's language.
    static TEST_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with `lang` active on this thread (tests only).
#[cfg(test)]
pub fn with_lang<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    let prev = TEST_LANG.with(|c| c.replace(Some(lang)));
    let r = f();
    TEST_LANG.with(|c| c.set(prev));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn langid_mapping() {
        assert_eq!(lang_from_langid(0x0804), Lang::ZhCn, "zh-CN");
        assert_eq!(lang_from_langid(0x0404), Lang::ZhCn, "zh-TW");
        assert_eq!(lang_from_langid(0x0C04), Lang::ZhCn, "zh-HK");
        assert_eq!(lang_from_langid(0x1004), Lang::ZhCn, "zh-SG");
        assert_eq!(lang_from_langid(0x0409), Lang::EnUs, "en-US");
        assert_eq!(lang_from_langid(0x0411), Lang::EnUs, "ja-JP");
        assert_eq!(lang_from_langid(0x0407), Lang::EnUs, "de-DE");
        assert_eq!(lang_from_langid(0x0412), Lang::EnUs, "ko-KR");
        assert_eq!(resolve_language(LanguageSetting::ZhCn), Lang::ZhCn);
        assert_eq!(resolve_language(LanguageSetting::EnUs), Lang::EnUs);
    }

    #[test]
    fn serde_names_and_macro() {
        assert_eq!(serde_json::to_string(&LanguageSetting::Auto).unwrap(), r#""auto""#);
        assert_eq!(serde_json::from_str::<LanguageSetting>(r#""zh-CN""#).unwrap(), LanguageSetting::ZhCn);
        assert_eq!(serde_json::to_string(&Lang::EnUs).unwrap(), r#""en-US""#);
        let n = 3;
        assert_eq!(with_lang(Lang::EnUs, || tr!("{n} 个文件", "{n} files")), "3 files");
        assert_eq!(with_lang(Lang::ZhCn, || tr!("{n} 个文件", "{n} files")), "3 个文件");
        assert_eq!(with_lang(Lang::EnUs, || tr!("{} 项", "{} items", n + 1)), "4 items");
        assert_eq!(tray_texts(Lang::EnUs).pause, "Pause Right-Click Menu");
        assert_eq!(tray_player_text(Lang::EnUs, Some("Ctrl+Alt+M")), "Mini Player (Ctrl+Alt+M)");
        assert_eq!(tray_player_text(Lang::ZhCn, Some("Ctrl+Alt+K")), "迷你播放器 (Ctrl+Alt+K)");
        assert_eq!(tray_player_text(Lang::ZhCn, None), "迷你播放器", "no hotkey → name only");
        assert_eq!(with_lang(Lang::EnUs, new_folder_name), "New folder");
    }
}
