//! Interface language. Every user-facing string is written in Chinese and English side by side.

use serde::{Serialize, Serializer};
use std::borrow::Cow;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// Code of the language in use, as sent to the web UI.
pub fn code() -> &'static str {
    if is_english() { "en" } else { "zh" }
}

/// Applies the language setting: "zh", "en", or anything else to follow the system.
pub fn apply(preference: &str) {
    let english = match preference {
        "zh" => false,
        "en" => true,
        _ => !system_is_chinese(),
    };
    ENGLISH.store(english, Ordering::Relaxed);
}

/// Tests share one process and check the Chinese texts, whatever the machine's language.
#[cfg(test)]
fn system_is_chinese() -> bool {
    true
}

#[cfg(all(windows, not(test)))]
fn system_is_chinese() -> bool {
    const LANG_CHINESE: u16 = 0x04;
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    id & 0x3ff == LANG_CHINESE
}

#[cfg(all(target_os = "macos", not(test)))]
fn system_is_chinese() -> bool {
    let languages = objc2_foundation::NSLocale::preferredLanguages();
    languages.firstObject().is_some_and(|l| l.to_string().starts_with("zh"))
}

#[cfg(all(not(any(windows, target_os = "macos")), not(test)))]
fn system_is_chinese() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.starts_with("zh"))
}

/// Formats a message in the current language: `tr!("端口 {p}", "Port {p}")`.
macro_rules! tr {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_english() { format!($en $(, $arg)*) } else { format!($zh $(, $arg)*) }
    };
}

/// Like `tr!`, but keeps both languages for messages that outlive a language change.
macro_rules! text {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        $crate::i18n::Text::new(format!($zh $(, $arg)*), format!($en $(, $arg)*))
    };
}

/// A message in both languages; it is displayed and serialized in the current one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Text {
    zh: Cow<'static, str>,
    en: Cow<'static, str>,
}

impl Text {
    pub fn new(zh: impl Into<Cow<'static, str>>, en: impl Into<Cow<'static, str>>) -> Text {
        Text { zh: zh.into(), en: en.into() }
    }

    pub fn as_str(&self) -> &str {
        if is_english() { &self.en } else { &self.zh }
    }

    pub fn is_empty(&self) -> bool {
        self.zh.is_empty() && self.en.is_empty()
    }

    /// Appends `other` in each language.
    pub fn then(self, other: Text) -> Text {
        Text::new(self.zh.into_owned() + &other.zh, self.en.into_owned() + &other.en)
    }
}

/// Text that is the same in every language, such as output from ssh.
impl From<String> for Text {
    fn from(s: String) -> Text {
        Text::new(s.clone(), s)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Text {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_keeps_both_languages() {
        let code = 255;
        let text = text!("退出码 {code}", "exit code {code}").then(text!(" · 重试中", " · retrying"));
        assert_eq!((&*text.zh, &*text.en), ("退出码 255 · 重试中", "exit code 255 · retrying"));
        assert_eq!(text.as_str(), "退出码 255 · 重试中");
        assert!(Text::default().is_empty());
        assert_eq!(Text::from("boom".to_string()).en, "boom");
    }
}
