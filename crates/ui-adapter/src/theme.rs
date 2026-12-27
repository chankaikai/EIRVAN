//! 语义 Token（手册 7.3）。颜色只在主题文件里定义，界面代码不写色值。

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        parse_hex(&s).ok_or_else(|| serde::de::Error::custom(format!("无效颜色：{s}")))
    }
}

fn parse_hex(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    if !h.is_ascii() || (h.len() != 6 && h.len() != 8) {
        return None;
    }
    let at = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some(Rgba {
        r: at(0)?,
        g: at(2)?,
        b: at(4)?,
        a: if h.len() == 8 { at(6)? } else { 255 },
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct Theme {
    pub id: String,
    pub version: String,
    pub color: Colors,
    pub radius: Radius,
    pub spacing: Spacing,
    pub motion: Motion,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Colors {
    pub surface: Surface,
    pub text: Text,
    pub border: Border,
    pub accent: Accent,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Surface {
    pub base: Rgba,
    pub primary: Rgba,
    pub elevated: Rgba,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Text {
    pub primary: Rgba,
    pub secondary: Rgba,
    pub disabled: Rgba,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Border {
    pub default: Rgba,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Accent {
    pub primary: Rgba,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Radius {
    pub control: f32,
    pub panel: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Spacing {
    pub s1: f32,
    pub s2: f32,
    pub s3: f32,
    pub s4: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Motion {
    pub normal_ms: u32,
}

impl Theme {
    pub fn dark() -> Self {
        Self::builtin(include_str!("../../../assets/themes/eirvan-dark.json"))
    }

    pub fn light() -> Self {
        Self::builtin(include_str!("../../../assets/themes/eirvan-light.json"))
    }

    fn builtin(src: &str) -> Self {
        Self::parse(src).expect("内置主题由测试保证可解析")
    }

    pub fn parse(src: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(src)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Rgba) -> f64 {
        let f = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }

    fn contrast(a: Rgba, b: Rgba) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn builtin_text_is_readable() {
        for t in [Theme::dark(), Theme::light()] {
            let s = &t.color.surface;
            for bg in [s.base, s.primary, s.elevated] {
                for fg in [t.color.text.primary, t.color.text.secondary] {
                    assert!(contrast(fg, bg) >= 4.5, "{} 对比度不足", t.id);
                }
            }
        }
    }

    #[test]
    fn bad_color_is_rejected() {
        assert_eq!(parse_hex("#zz0000"), None);
        assert_eq!(parse_hex("#中文"), None);
    }
}
