//! Themes: pure data, never code.
//!
//! One of the seven product categories (framework, theme, language,
//! update, settings, plugins, UI). A theme package is a versioned JSON
//! document of colour tokens plus corner radii and font sizes; it is
//! validated on import (schema version, required tokens, colour
//! format, size cap) and a bad package is rejected without touching
//! the active theme. No GPUI dependency: the app maps tokens onto the
//! component library's theme, so this crate tests headlessly and a
//! theme file can travel with a future user-data export. Downloaded
//! themes from the store (`store` module) verify a hash and/or
//! signature first; local import/export is plain files.

pub mod store;

use eirvan_i18n::t;
use serde::{Deserialize, Serialize};

/// Current theme-package schema version.
pub const SCHEMA: u32 = 1;
/// Import size cap: a theme is a few dozen tokens, never megabytes.
pub const MAX_PACKAGE_BYTES: usize = 256 * 1024;
/// Settings value meaning "follow the system light/dark appearance"
/// (liquid-glass light/dark pair).
pub const FOLLOW_SYSTEM_ID: &str = "follow-system";
/// Default theme id (liquid-glass light).
pub const DEFAULT_ID: &str = "liquid-light";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Light,
    Dark,
}

impl Mode {
    pub fn is_dark(self) -> bool {
        matches!(self, Mode::Dark)
    }
}

/// Colour tokens every theme must provide. Values are `#RRGGBB` or
/// `#RRGGBBAA`. Glass tokens carry alpha: the liquid-glass look is
/// translucent layering + highlight edge + soft shadow (GPUI has no
/// backdrop blur, so this is an approximation, not real refraction).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub background: String,
    pub surface: String,
    /// Translucent glass layer for popovers, panels, the guide book.
    pub glass: String,
    /// Translucent glass layer for the side workspaces.
    pub glass_sidebar: String,
    pub foreground: String,
    pub muted: String,
    pub muted_foreground: String,
    pub primary: String,
    pub primary_foreground: String,
    pub accent: String,
    pub accent_foreground: String,
    pub secondary: String,
    pub secondary_foreground: String,
    pub border: String,
    /// Hairline highlight edge on glass surfaces.
    pub highlight: String,
    pub shadow: String,
    pub input: String,
    pub ring: String,
    pub danger: String,
    pub danger_foreground: String,
    pub success: String,
    pub success_foreground: String,
    pub warning: String,
    pub warning_foreground: String,
    pub info: String,
    pub info_foreground: String,
    pub link: String,
    pub selection: String,
    pub caret: String,
    pub chart_1: String,
    pub chart_2: String,
    pub chart_3: String,
    pub chart_4: String,
    pub chart_5: String,
}

impl Tokens {
    /// (name, value) for every token, for validation and export.
    pub fn entries(&self) -> [(&'static str, &str); 34] {
        [
            ("background", &self.background),
            ("surface", &self.surface),
            ("glass", &self.glass),
            ("glass_sidebar", &self.glass_sidebar),
            ("foreground", &self.foreground),
            ("muted", &self.muted),
            ("muted_foreground", &self.muted_foreground),
            ("primary", &self.primary),
            ("primary_foreground", &self.primary_foreground),
            ("accent", &self.accent),
            ("accent_foreground", &self.accent_foreground),
            ("secondary", &self.secondary),
            ("secondary_foreground", &self.secondary_foreground),
            ("border", &self.border),
            ("highlight", &self.highlight),
            ("shadow", &self.shadow),
            ("input", &self.input),
            ("ring", &self.ring),
            ("danger", &self.danger),
            ("danger_foreground", &self.danger_foreground),
            ("success", &self.success),
            ("success_foreground", &self.success_foreground),
            ("warning", &self.warning),
            ("warning_foreground", &self.warning_foreground),
            ("info", &self.info),
            ("info_foreground", &self.info_foreground),
            ("link", &self.link),
            ("selection", &self.selection),
            ("caret", &self.caret),
            ("chart_1", &self.chart_1),
            ("chart_2", &self.chart_2),
            ("chart_3", &self.chart_3),
            ("chart_4", &self.chart_4),
            ("chart_5", &self.chart_5),
        ]
    }
}

/// One theme package: pure data, versioned, exportable as one JSON
/// file. Unknown extra fields are ignored so newer packages degrade
/// gracefully on older builds (within the same schema version).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemePackage {
    pub version: u32,
    /// Stable id stored in settings, e.g. `liquid-light`.
    pub id: String,
    pub name: String,
    pub mode: Mode,
    pub colors: Tokens,
    /// Corner radius for general elements (px).
    pub radius: f32,
    /// Corner radius for large elements: dialogs, panels, book (px).
    pub radius_lg: f32,
    /// Base UI font size (px).
    pub font_size: f32,
    /// Monospace font size (px).
    pub mono_font_size: f32,
}

#[derive(Debug)]
pub enum ThemeError {
    TooLarge,
    Json(serde_json::Error),
    BadVersion(u32),
    BadName,
    BadColor(&'static str, String),
    BadMetrics,
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(
                f,
                "{}",
                t("主题文件太大（上限 {MAX_PACKAGE_BYTES} 字节）")
                    .to_owned()
                    .replace("{MAX_PACKAGE_BYTES}", &MAX_PACKAGE_BYTES.to_string())
            ),
            Self::Json(v0) => write!(
                f,
                "{}",
                t("主题文件不是有效的 JSON：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::BadVersion(v0) => write!(
                f,
                "{}",
                t("主题版本 {0} 不受支持（当前支持 {SCHEMA}）")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
                    .replace("{SCHEMA}", &SCHEMA.to_string())
            ),
            Self::BadName => write!(f, "{}", t("主题 id 或名称为空或太长").to_owned()),
            Self::BadColor(v0, v1) => write!(
                f,
                "{}",
                t("颜色 token {0} 格式不对（要 #RRGGBB 或 #RRGGBBAA）：{1}")
                    .to_owned()
                    .replace("{0}", v0)
                    .replace("{1}", v1)
            ),
            Self::BadMetrics => write!(f, "{}", t("圆角或字号超出范围").to_owned()),
        }
    }
}

impl std::error::Error for ThemeError {}

impl From<serde_json::Error> for ThemeError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Parses `#RRGGBB` / `#RRGGBBAA` into (r, g, b, a) in 0..=1.
pub fn parse_color(value: &str) -> Option<(f32, f32, f32, f32)> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let byte = |index: usize| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok();
    let (r, g, b) = (byte(0)?, byte(2)?, byte(4)?);
    let a = if hex.len() == 8 { byte(6)? } else { 255 };
    Some((
        r as f32 / 255.,
        g as f32 / 255.,
        b as f32 / 255.,
        a as f32 / 255.,
    ))
}

impl ThemePackage {
    /// Parses and validates a theme package from JSON text. Any
    /// problem rejects the whole package; the caller keeps the
    /// current theme.
    pub fn from_json(text: &str) -> Result<Self, ThemeError> {
        if text.len() > MAX_PACKAGE_BYTES {
            return Err(ThemeError::TooLarge);
        }
        let package: Self = serde_json::from_str(text)?;
        package.validate()?;
        Ok(package)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn validate(&self) -> Result<(), ThemeError> {
        if self.version != SCHEMA {
            return Err(ThemeError::BadVersion(self.version));
        }
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 64
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !id_ok || self.name.trim().is_empty() || self.name.len() > 64 {
            return Err(ThemeError::BadName);
        }
        for (name, value) in self.colors.entries() {
            if parse_color(value).is_none() {
                return Err(ThemeError::BadColor(name, value.to_owned()));
            }
        }
        let metrics_ok = (0. ..=32.).contains(&self.radius)
            && (0. ..=48.).contains(&self.radius_lg)
            && (10. ..=24.).contains(&self.font_size)
            && (9. ..=24.).contains(&self.mono_font_size);
        if !metrics_ok {
            return Err(ThemeError::BadMetrics);
        }
        Ok(())
    }
}

fn tokens(values: [&str; 34]) -> Tokens {
    let v = |index: usize| values[index].to_owned();
    Tokens {
        background: v(0),
        surface: v(1),
        glass: v(2),
        glass_sidebar: v(3),
        foreground: v(4),
        muted: v(5),
        muted_foreground: v(6),
        primary: v(7),
        primary_foreground: v(8),
        accent: v(9),
        accent_foreground: v(10),
        secondary: v(11),
        secondary_foreground: v(12),
        border: v(13),
        highlight: v(14),
        shadow: v(15),
        input: v(16),
        ring: v(17),
        danger: v(18),
        danger_foreground: v(19),
        success: v(20),
        success_foreground: v(21),
        warning: v(22),
        warning_foreground: v(23),
        info: v(24),
        info_foreground: v(25),
        link: v(26),
        selection: v(27),
        caret: v(28),
        chart_1: v(29),
        chart_2: v(30),
        chart_3: v(31),
        chart_4: v(32),
        chart_5: v(33),
    }
}

fn builtin(
    id: &str,
    name: &str,
    mode: Mode,
    radius: f32,
    radius_lg: f32,
    colors: [&str; 34],
) -> ThemePackage {
    ThemePackage {
        version: SCHEMA,
        id: id.to_owned(),
        name: name.to_owned(),
        mode,
        colors: tokens(colors),
        radius,
        radius_lg,
        font_size: 16.,
        mono_font_size: 13.,
    }
}

/// Built-in themes, default first. All modern liquid-glass family:
/// translucent layers, highlight edges, large radii — never retro.
pub fn builtins() -> Vec<ThemePackage> {
    vec![
        builtin(
            "liquid-light",
            t("液态玻璃 · 浅色"),
            Mode::Light,
            10.,
            16.,
            [
                "#f4f6fa",
                "#ffffff",
                "#ffffffb8",
                "#eef2f8b3",
                "#1b2430",
                "#e8edf4",
                "#5b6b80",
                "#0870d9",
                "#ffffff",
                "#e3efff",
                "#0a5fc0",
                "#eef2f7",
                "#334155",
                "#d7dee8",
                "#ffffffcc",
                "#1b243033",
                "#cbd5e1",
                "#0a5fc0d9",
                "#d04246",
                "#ffffff",
                "#278557",
                "#ffffff",
                "#f5a524",
                "#3a2a00",
                "#317ab8",
                "#ffffff",
                "#0a66cc",
                "#0a84ff40",
                "#0a84ff",
                "#2f9e6e",
                "#3b82c4",
                "#7c5cd6",
                "#d97706",
                "#c24b7a",
            ],
        ),
        builtin(
            "liquid-dark",
            t("液态玻璃 · 深色"),
            Mode::Dark,
            10.,
            16.,
            [
                "#0e1219",
                "#171d28",
                "#1c2432cc",
                "#141a24b8",
                "#e8edf5",
                "#232c3b",
                "#93a3b8",
                "#409cff",
                "#04121f",
                "#1d3550",
                "#9ecbff",
                "#202938",
                "#c3cede",
                "#2b3648",
                "#ffffff2e",
                "#00000066",
                "#35425a",
                "#409cffd9",
                "#ff6369",
                "#1a0505",
                "#3dd68c",
                "#06281a",
                "#ffb224",
                "#3a2a00",
                "#52a8ff",
                "#04121f",
                "#6cb2ff",
                "#409cff4d",
                "#409cff",
                "#3dd68c",
                "#52a8ff",
                "#a78bfa",
                "#f5a524",
                "#f472b6",
            ],
        ),
        builtin(
            "warm-paper",
            t("暖纸"),
            Mode::Light,
            12.,
            18.,
            [
                "#faf6ef",
                "#fffdf8",
                "#fffdf8c2",
                "#f3ead9b8",
                "#3d3428",
                "#efe6d4",
                "#75644c",
                "#a35a24",
                "#fff8f0",
                "#f6e3cd",
                "#9a5218",
                "#f1e8d8",
                "#5c4f3d",
                "#e2d5bd",
                "#ffffffd9",
                "#5c4a2a2e",
                "#d8c8a8",
                "#9a5218d9",
                "#d04343",
                "#ffffff",
                "#537f52",
                "#ffffff",
                "#e0a32e",
                "#3a2a00",
                "#4d7a9d",
                "#ffffff",
                "#a34e16",
                "#c96f2e38",
                "#c96f2e",
                "#5b8c5a",
                "#c96f2e",
                "#a34e16",
                "#77664e",
                "#d64545",
            ],
        ),
        builtin(
            "deep-sea",
            t("深海"),
            Mode::Dark,
            10.,
            16.,
            [
                "#06181f",
                "#0a2530",
                "#0d2f3bcc",
                "#08202ab8",
                "#dff3f5",
                "#123845",
                "#7fa8b3",
                "#19c2c2",
                "#04262b",
                "#0e3d4a",
                "#8fe3e3",
                "#0e303d",
                "#bfe6ea",
                "#17414f",
                "#bffcff2e",
                "#00000070",
                "#1d4b5c",
                "#19c2c2d9",
                "#ff6b6b",
                "#2b0606",
                "#2fd48c",
                "#04281a",
                "#ffc24b",
                "#3a2a00",
                "#3ec6e0",
                "#04262b",
                "#4dd8e6",
                "#19c2c24d",
                "#19c2c2",
                "#2fd48c",
                "#3ec6e0",
                "#19c2c2",
                "#ffc24b",
                "#ff8fab",
            ],
        ),
        builtin(
            "sakura",
            t("樱粉"),
            Mode::Light,
            12.,
            18.,
            [
                "#fdf4f6",
                "#ffffff",
                "#ffffffc2",
                "#fbe9eeb8",
                "#402631",
                "#f9e2e9",
                "#8a5468",
                "#c4476d",
                "#ffffff",
                "#fbdce6",
                "#b03060",
                "#fbeef2",
                "#6b4252",
                "#f2ccd8",
                "#ffffffd9",
                "#7a2e4a2e",
                "#eab4c6",
                "#b03060d9",
                "#d04246",
                "#ffffff",
                "#308461",
                "#ffffff",
                "#f0a13c",
                "#3a2a00",
                "#4b78a5",
                "#ffffff",
                "#bf2f63",
                "#e7548038",
                "#e75480",
                "#e75480",
                "#e87a9c",
                "#9b7ede",
                "#3da97c",
                "#f0a13c",
            ],
        ),
        builtin(
            "mint-green",
            t("薄荷绿"),
            Mode::Light,
            12.,
            18.,
            [
                "#eef7f1",
                "#fbfffc",
                "#f7fdf9c2",
                "#e2f2e8b3",
                "#17352a",
                "#dcefe3",
                "#4d7061",
                "#0a8359",
                "#ffffff",
                "#d3f0e0",
                "#066e4a",
                "#e6f4ec",
                "#2c4a3c",
                "#c4e2d2",
                "#ffffffd9",
                "#14402e33",
                "#a9d4be",
                "#0b8a5ed9",
                "#d04246",
                "#ffffff",
                "#188652",
                "#ffffff",
                "#f0a13c",
                "#3a2a00",
                "#1c7f9b",
                "#ffffff",
                "#067a52",
                "#0b8a5e38",
                "#0b8a5e",
                "#0ea271",
                "#38b2a8",
                "#5b8def",
                "#e8a13c",
                "#e56b9a",
            ],
        ),
        builtin(
            "mint-blue",
            t("薄荷蓝"),
            Mode::Light,
            12.,
            18.,
            [
                "#eaf6f7",
                "#fbfeff",
                "#f7fcfdc2",
                "#dff1f3b3",
                "#14333d",
                "#d9edf1",
                "#476e7b",
                "#077ca0",
                "#ffffff",
                "#cdeef5",
                "#065f7d",
                "#e2f2f5",
                "#284a56",
                "#bcdde6",
                "#ffffffd9",
                "#103a4a33",
                "#9fc9d6",
                "#0782a8d9",
                "#d04246",
                "#ffffff",
                "#11855f",
                "#ffffff",
                "#f0a13c",
                "#3a2a00",
                "#077fa5",
                "#ffffff",
                "#06708f",
                "#0782a838",
                "#0782a8",
                "#0a9ec4",
                "#17b39a",
                "#5b8def",
                "#e8a13c",
                "#e56b9a",
            ],
        ),
    ]
}

pub fn builtin_by_id(id: &str) -> Option<ThemePackage> {
    builtins().into_iter().find(|theme| theme.id == id)
}

/// The liquid-glass pair used by "follow system".
pub fn follow_system(dark: bool) -> ThemePackage {
    builtin_by_id(if dark { "liquid-dark" } else { DEFAULT_ID })
        .expect("built-in liquid themes exist")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_valid_and_default_first() {
        let themes = builtins();
        assert_eq!(themes.len(), 7);
        assert_eq!(themes[0].id, DEFAULT_ID);
        assert_eq!(themes[0].mode, Mode::Light);
        assert_eq!(themes[1].mode, Mode::Dark);
        assert_eq!(builtin_by_id("mint-green").unwrap().mode, Mode::Light);
        assert_eq!(builtin_by_id("mint-blue").unwrap().mode, Mode::Light);
        for theme in &themes {
            theme.validate().unwrap();
            assert_eq!(ThemePackage::from_json(&theme.to_json()).unwrap(), *theme);
        }
        assert_eq!(follow_system(true).id, "liquid-dark");
        assert_eq!(follow_system(false).id, DEFAULT_ID);
    }

    #[test]
    fn bad_packages_are_rejected() {
        let good = builtins().remove(0);
        // Wrong schema version.
        let mut bad = good.clone();
        bad.version = 99;
        assert!(matches!(bad.validate(), Err(ThemeError::BadVersion(99))));
        // Bad colour format.
        let mut bad = good.clone();
        bad.colors.primary = "blue".to_owned();
        assert!(matches!(
            bad.validate(),
            Err(ThemeError::BadColor("primary", _))
        ));
        // Missing required token fails to parse at all.
        let mut value: serde_json::Value = serde_json::from_str(&good.to_json()).unwrap();
        value["colors"].as_object_mut().unwrap().remove("glass");
        assert!(ThemePackage::from_json(&value.to_string()).is_err());
        // Oversized file.
        assert!(matches!(
            ThemePackage::from_json(&" ".repeat(MAX_PACKAGE_BYTES + 1)),
            Err(ThemeError::TooLarge)
        ));
        // Metrics out of range.
        let mut bad = good;
        bad.radius = 500.;
        assert!(matches!(bad.validate(), Err(ThemeError::BadMetrics)));
    }

    #[test]
    fn builtin_text_pairs_meet_wcag_aa() {
        // Design audit (ui-ux-pro-max / gpui design guides):
        // body, muted, status and primary-button text >= 4.5:1
        // on their surfaces; the focus ring (non-text) >= 3:1.
        // Light themes darken primary to keep white button text;
        // dark themes keep the bright primary with dark text.
        fn lum(c: (f32, f32, f32, f32)) -> f32 {
            let f = |x: f32| {
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c.0) + 0.7152 * f(c.1) + 0.0722 * f(c.2)
        }
        fn over(fg: (f32, f32, f32, f32), bg: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
            (
                fg.0 * fg.3 + bg.0 * (1. - fg.3),
                fg.1 * fg.3 + bg.1 * (1. - fg.3),
                fg.2 * fg.3 + bg.2 * (1. - fg.3),
                1.,
            )
        }
        fn ratio(a: &str, b: &str, bg: &str) -> f32 {
            let base = parse_color(bg).unwrap();
            let a = over(parse_color(a).unwrap(), base);
            let b = over(parse_color(b).unwrap(), base);
            let (la, lb) = (lum(a), lum(b));
            (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
        }
        for theme in builtins() {
            let c = &theme.colors;
            let bg = c.background.as_str();
            for (fg, surface) in [
                (&c.foreground, &c.background),
                (&c.foreground, &c.surface),
                (&c.muted_foreground, &c.background),
                (&c.muted_foreground, &c.surface),
                (&c.muted_foreground, &c.muted),
                (&c.danger_foreground, &c.danger),
                (&c.success_foreground, &c.success),
                (&c.warning_foreground, &c.warning),
                (&c.info_foreground, &c.info),
                (&c.primary_foreground, &c.primary),
                (&c.link, &c.background),
            ] {
                assert!(
                    ratio(fg, surface, bg) >= 4.5,
                    "{}: {fg} on {surface} = {:.2}",
                    theme.id,
                    ratio(fg, surface, bg)
                );
            }
            assert!(ratio(&c.ring, &c.background, bg) >= 3.0, "{}", theme.id);
        }
    }

    #[test]
    fn parse_color_accepts_rgb_and_rgba() {
        assert_eq!(parse_color("#ff8000"), Some((1., 128. / 255., 0., 1.)));
        let (_, _, _, alpha) = parse_color("#ff800080").unwrap();
        assert!((alpha - 128. / 255.).abs() < f32::EPSILON);
        assert_eq!(parse_color("ff8000"), None);
        assert_eq!(parse_color("#fff"), None);
        assert_eq!(parse_color("#gggggg"), None);
    }
}
