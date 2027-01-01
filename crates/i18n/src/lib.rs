//! System language (国际化): one of the seven product categories.
//!
//! UI copy is keyed by its Simplified Chinese source string (gettext
//! style): call sites write `t("新建")` and the active locale's table
//! supplies the translation, falling back to the source string itself
//! when a key is missing, so a missing translation can never crash or
//! blank the UI. Guide-manual body text and announcement content are
//! content data, not UI copy: they stay in their authored language
//! (Simplified Chinese) for now, while the surrounding frame (menus,
//! bookmarks chrome, page hints) is translated.
//!
//! Product terms are fixed per language: 时光机 = Time Machine /
//! タイムマシン / 타임머신 / Machine à remonter le temps /
//! Zeitmaschine / Máquina del tiempo / Máquina do tempo /
//! Машина времени; 仓库 = vault / 保管庫 / 보관함 / coffre / Tresor /
//! bóveda / cofre / хранилище; 标签页 = tab; 功能区 = ribbon;
//! 工作区 = workspace; 指南 = Guide; 批注 = annotations.

use std::sync::atomic::{AtomicU8, Ordering};

#[rustfmt::skip]
mod tables;

/// The ten supported UI languages, in settings order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    ZhCn,
    ZhTw,
    En,
    Ja,
    Ko,
    Fr,
    De,
    Es,
    Pt,
    Ru,
}

impl Locale {
    pub const ALL: [Locale; 10] = [
        Locale::ZhCn,
        Locale::ZhTw,
        Locale::En,
        Locale::Ja,
        Locale::Ko,
        Locale::Fr,
        Locale::De,
        Locale::Es,
        Locale::Pt,
        Locale::Ru,
    ];

    /// Stable id stored in settings.
    pub fn id(self) -> &'static str {
        match self {
            Locale::ZhCn => "zh-CN",
            Locale::ZhTw => "zh-TW",
            Locale::En => "en",
            Locale::Ja => "ja",
            Locale::Ko => "ko",
            Locale::Fr => "fr",
            Locale::De => "de",
            Locale::Es => "es",
            Locale::Pt => "pt",
            Locale::Ru => "ru",
        }
    }

    /// The language's own name, shown untranslated in the picker.
    pub fn native_name(self) -> &'static str {
        match self {
            Locale::ZhCn => "简体中文",
            Locale::ZhTw => "繁體中文",
            Locale::En => "English",
            Locale::Ja => "日本語",
            Locale::Ko => "한국어",
            Locale::Fr => "Français",
            Locale::De => "Deutsch",
            Locale::Es => "Español",
            Locale::Pt => "Português",
            Locale::Ru => "Русский",
        }
    }

    pub fn from_id(id: &str) -> Option<Locale> {
        Locale::ALL.into_iter().find(|locale| locale.id() == id)
    }

    /// Nearest supported locale for a BCP-47-ish system tag such as
    /// `zh-Hant-TW`, `en-US` or `pt-BR`; `None` when nothing matches.
    pub fn from_system_tag(tag: &str) -> Option<Locale> {
        let lower = tag.to_ascii_lowercase().replace('_', "-");
        let mut parts = lower.split('-');
        let lang = parts.next()?;
        match lang {
            "zh" => {
                if lower.contains("hant")
                    || lower.ends_with("-tw")
                    || lower.ends_with("-hk")
                    || lower.ends_with("-mo")
                {
                    Some(Locale::ZhTw)
                } else {
                    Some(Locale::ZhCn)
                }
            }
            "en" => Some(Locale::En),
            "ja" => Some(Locale::Ja),
            "ko" => Some(Locale::Ko),
            "fr" => Some(Locale::Fr),
            "de" => Some(Locale::De),
            "es" => Some(Locale::Es),
            "pt" => Some(Locale::Pt),
            "ru" => Some(Locale::Ru),
            _ => None,
        }
    }

    fn index(self) -> u8 {
        self as u8
    }

    fn from_index(index: u8) -> Locale {
        Locale::ALL.get(index as usize).copied().unwrap_or_default()
    }

    fn table(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Locale::ZhCn => &[],
            Locale::ZhTw => tables::ZH_TW,
            Locale::En => tables::EN,
            Locale::Ja => tables::JA,
            Locale::Ko => tables::KO,
            Locale::Fr => tables::FR,
            Locale::De => tables::DE,
            Locale::Es => tables::ES,
            Locale::Pt => tables::PT,
            Locale::Ru => tables::RU,
        }
    }
}

/// Settings value meaning "follow the operating system language".
pub const FOLLOW_SYSTEM_ID: &str = "follow-system";

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Locale {
    Locale::from_index(CURRENT.load(Ordering::Relaxed))
}

pub fn set_current(locale: Locale) {
    CURRENT.store(locale.index(), Ordering::Relaxed);
}

/// Detects the OS language and maps it to the nearest supported
/// locale, falling back to Simplified Chinese.
pub fn system_locale() -> Locale {
    sys_locale::get_locale()
        .and_then(|tag| Locale::from_system_tag(&tag))
        .unwrap_or_default()
}

/// Resolves a settings language id (`follow-system` or a locale id)
/// to the locale to apply; unknown ids fall back to the system.
pub fn resolve(settings_id: &str) -> Locale {
    if settings_id == FOLLOW_SYSTEM_ID {
        system_locale()
    } else {
        Locale::from_id(settings_id).unwrap_or_else(system_locale)
    }
}

/// Translates a Simplified Chinese source string into the active
/// locale. Missing keys return the source unchanged.
pub fn t(source: &'static str) -> &'static str {
    translate(current(), source)
}

pub fn translate(locale: Locale, source: &'static str) -> &'static str {
    let table = locale.table();
    match table.binary_search_by(|(key, _)| (*key).cmp(source)) {
        Ok(index) => table[index].1,
        Err(_) => source,
    }
}

/// Formats a translated template: `{}` placeholders consume the
/// `("", value)` entries in order, `{name}` placeholders look up the
/// matching named entry. Unknown placeholders are left as-is.
pub fn tf(source: &'static str, args: &[(&str, String)]) -> String {
    let template = t(source);
    let mut out = String::with_capacity(template.len());
    let mut positional = args.iter().filter(|(name, _)| name.is_empty());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let name = &rest[open + 1..open + close];
        if name.is_empty() {
            match positional.next() {
                Some((_, value)) => out.push_str(value),
                None => out.push_str("{}"),
            }
        } else if let Some((_, value)) = args.iter().find(|(key, _)| *key == name) {
            out.push_str(value);
        } else {
            out.push_str(&rest[open..=open + close]);
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// Every translated key for a locale (tests / completeness checks).
pub fn keys(locale: Locale) -> impl Iterator<Item = &'static str> {
    locale.table().iter().map(|(key, _)| *key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn system_tags_map_to_nearest_locale() {
        assert_eq!(Locale::from_system_tag("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_system_tag("zh-Hant-TW"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_system_tag("zh-HK"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_system_tag("en-US"), Some(Locale::En));
        assert_eq!(Locale::from_system_tag("pt-BR"), Some(Locale::Pt));
        assert_eq!(Locale::from_system_tag("it-IT"), None);
    }

    #[test]
    fn missing_keys_fall_back_to_source() {
        assert_eq!(translate(Locale::En, "不存在的文案"), "不存在的文案");
        assert_eq!(translate(Locale::ZhCn, "新建"), "新建");
    }

    #[test]
    fn all_locales_cover_the_same_keys() {
        let reference: BTreeSet<_> = keys(Locale::En).collect();
        assert!(!reference.is_empty());
        for locale in Locale::ALL {
            if locale == Locale::ZhCn {
                continue;
            }
            let mine: BTreeSet<_> = keys(locale).collect();
            assert_eq!(mine, reference, "key set differs for {}", locale.id());
        }
    }

    #[test]
    fn tables_stay_sorted_for_binary_search() {
        for locale in Locale::ALL {
            let keys: Vec<_> = keys(locale).collect();
            assert!(
                keys.windows(2).all(|w| w[0] < w[1]),
                "table not strictly sorted for {}",
                locale.id()
            );
        }
        // Keys added with the polish pass resolve in every locale.
        for locale in Locale::ALL {
            if locale == Locale::ZhCn {
                continue;
            }
            assert_ne!(
                translate(locale, "拼音首字母搜索"),
                "拼音首字母搜索",
                "{}",
                locale.id()
            );
        }
    }

    #[test]
    fn placeholders_survive_translation() {
        for locale in Locale::ALL {
            for (source, translated) in locale.table() {
                let mut want: Vec<&str> = source
                    .match_indices('{')
                    .filter_map(|(i, _)| source[i..].find('}').map(|j| &source[i..=i + j]))
                    .collect();
                let mut got: Vec<&str> = translated
                    .match_indices('{')
                    .filter_map(|(i, _)| translated[i..].find('}').map(|j| &translated[i..=i + j]))
                    .collect();
                want.sort_unstable();
                got.sort_unstable();
                assert_eq!(want, got, "{}: {source}", locale.id());
            }
        }
    }
}
