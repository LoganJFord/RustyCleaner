//! rustyfiles' look, from the `look.json` it writes for add-ons: the theme,
//! its colours, the accent, the font and text size, and the window material.
//! Without a file (started on its own), a plain light or dark look.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
    }
    pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { a: a as f32 / 255.0, ..Color::rgb(r, g, b) }
    }
    /// "#RRGGBB" or "#RRGGBBAA".
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.trim().strip_prefix('#')?;
        if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let v = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(Color::rgba(v(0)?, v(2)?, v(4)?, if h.len() == 8 { v(6)? } else { 255 }))
    }
    /// This colour laid over `base`, as rustyfiles lays its translucent
    /// colours over the window material.
    pub fn over(self, base: Color) -> Color {
        let a = self.a;
        Color { r: self.r * a + base.r * (1.0 - a), g: self.g * a + base.g * (1.0 - a), b: self.b * a + base.b * (1.0 - a), a: 1.0 }
    }
    pub fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
    /// For the title bar: Windows wants 0x00BBGGRR.
    pub fn colorref(self) -> u32 {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        c(self.r) | (c(self.g) << 8) | (c(self.b) << 16)
    }
    pub fn is_light(self) -> bool {
        0.299 * self.r + 0.587 * self.g + 0.114 * self.b > 0.5
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    Light,
    #[default]
    Dark,
    Black,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Material {
    Mica,
    MicaAlt,
    Acrylic,
    #[default]
    Solid,
    Glass,
}

/// The palette the window draws with. Every colour is opaque: translucent
/// ones from the file are laid over the theme's base first.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub window: Color,
    pub sidebar: Color,
    pub content: Color,
    pub card: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub border: Color,
    pub divider: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub hover: Color,
    pub pressed: Color,
    pub selection: Color,
    pub danger: Color,
}

impl Palette {
    pub fn dark() -> Palette {
        Palette {
            window: Color::rgb(0x20, 0x20, 0x20),
            sidebar: Color::rgb(0x20, 0x20, 0x20),
            content: Color::rgb(0x1C, 0x1C, 0x1C),
            card: Color::rgb(0x2C, 0x2C, 0x2C),
            text: Color::rgb(0xF0, 0xF0, 0xF0),
            text_secondary: Color::rgb(0xB3, 0xB3, 0xB3),
            text_tertiary: Color::rgb(0x80, 0x80, 0x80),
            border: Color::rgb(0x34, 0x34, 0x34),
            divider: Color::rgb(0x32, 0x32, 0x32),
            accent: Color::rgb(0x4C, 0xC2, 0xFF),
            accent_text: Color::rgb(0x00, 0x00, 0x00),
            hover: Color::rgb(0x2F, 0x2F, 0x2F),
            pressed: Color::rgb(0x3A, 0x3A, 0x3A),
            selection: Color::rgb(0x36, 0x36, 0x36),
            danger: Color::rgb(0xFF, 0x99, 0xA4),
        }
    }
    pub fn light() -> Palette {
        Palette {
            window: Color::rgb(0xF3, 0xF3, 0xF3),
            sidebar: Color::rgb(0xF3, 0xF3, 0xF3),
            content: Color::rgb(0xFB, 0xFB, 0xFB),
            card: Color::rgb(0xFF, 0xFF, 0xFF),
            text: Color::rgb(0x1B, 0x1B, 0x1B),
            text_secondary: Color::rgb(0x5D, 0x5D, 0x5D),
            text_tertiary: Color::rgb(0x8A, 0x8A, 0x8A),
            border: Color::rgb(0xE0, 0xE0, 0xE0),
            divider: Color::rgb(0xE5, 0xE5, 0xE5),
            accent: Color::rgb(0x00, 0x5F, 0xB8),
            accent_text: Color::rgb(0xFF, 0xFF, 0xFF),
            hover: Color::rgb(0xEA, 0xEA, 0xEA),
            pressed: Color::rgb(0xE0, 0xE0, 0xE0),
            selection: Color::rgb(0xE6, 0xE6, 0xE6),
            danger: Color::rgb(0xC4, 0x2B, 0x1C),
        }
    }
    pub fn black() -> Palette {
        let d = Palette::dark();
        Palette {
            window: Color::rgb(0, 0, 0),
            sidebar: Color::rgb(0, 0, 0),
            content: Color::rgb(0, 0, 0),
            card: Color::rgb(0x18, 0x18, 0x18),
            border: Color::rgb(0x2A, 0x2A, 0x2A),
            divider: Color::rgb(0x24, 0x24, 0x24),
            hover: Color::rgb(0x1A, 0x1A, 0x1A),
            pressed: Color::rgb(0x26, 0x26, 0x26),
            selection: Color::rgb(0x22, 0x22, 0x22),
            ..d
        }
    }
}

/// The big surfaces as the file gives them, alpha included: over a
/// see-through material these are laid over what is behind the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wash {
    pub window: Color,
    pub sidebar: Color,
    pub content: Color,
    pub card: Color,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub theme: Theme,
    pub palette: Palette,
    pub wash: Wash,
    pub font: String,
    pub text_percent: u32,
    pub material: Material,
    pub glass: Option<[u8; 5]>,
    pub language: String,
}

impl Look {
    pub fn plain(theme: Theme) -> Look {
        let palette = match theme {
            Theme::Light => Palette::light(),
            Theme::Dark => Palette::dark(),
            Theme::Black => Palette::black(),
        };
        Look {
            theme,
            wash: Wash { window: palette.window, sidebar: palette.sidebar, content: palette.content, card: palette.card },
            palette,
            font: "Segoe UI Variable Text".into(),
            text_percent: 100,
            material: Material::Solid,
            glass: None,
            language: "en".into(),
        }
    }

    pub fn dark(&self) -> bool {
        self.theme != Theme::Light
    }

    /// Whether what is behind the window shows through its surfaces.
    pub fn see_through(&self) -> bool {
        self.material != Material::Solid
    }

    /// The washes for HyperGlass: `surface` (0 to 100, 50 as the file gives them) scales their strength.
    pub fn glass_wash(&self) -> Wash {
        let k = self.glass.map(|g| g[4] as f32 / 50.0).unwrap_or(1.0);
        let scale = |c: Color| Color { a: (c.a * k).clamp(0.0, 1.0), ..c };
        Wash { window: scale(self.wash.window), sidebar: scale(self.wash.sidebar), content: scale(self.wash.content), card: scale(self.wash.card) }
    }

    /// The text size in pixels at 96 dpi.
    pub fn text_px(&self) -> f32 {
        13.0 * self.text_percent as f32 / 100.0
    }

    pub fn parse(json: &str) -> Option<Look> {
        #[derive(Deserialize)]
        struct Glass {
            frost: u8,
            tint: u8,
            refraction: u8,
            saturation: u8,
            surface: u8,
        }
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            theme: String,
            #[serde(default)]
            language: String,
            #[serde(default)]
            accent: String,
            #[serde(default)]
            font: String,
            #[serde(default)]
            text_percent: u32,
            #[serde(default)]
            material: String,
            #[serde(default)]
            glass: Option<Glass>,
            #[serde(default)]
            colors: std::collections::BTreeMap<String, String>,
        }
        let f: File = serde_json::from_str(json).ok()?;
        let theme = match f.theme.as_str() {
            "light" => Theme::Light,
            "black" => Theme::Black,
            _ => Theme::Dark,
        };
        let mut look = Look::plain(theme);
        let base = look.palette.window;
        let p = &mut look.palette;
        for (key, value) in &f.colors {
            let Some(c) = Color::parse(value) else { continue };
            let c = c.over(base);
            let slot = match key.as_str() {
                "window" => &mut p.window,
                "sidebar" => &mut p.sidebar,
                "content" => &mut p.content,
                "card" => &mut p.card,
                "text" => &mut p.text,
                "text_secondary" => &mut p.text_secondary,
                "text_tertiary" => &mut p.text_tertiary,
                "border" => &mut p.border,
                "divider" => &mut p.divider,
                "accent" => &mut p.accent,
                "accent_text" => &mut p.accent_text,
                "hover" => &mut p.hover,
                "pressed" => &mut p.pressed,
                "selection" => &mut p.selection,
                "danger" => &mut p.danger,
                _ => continue,
            };
            *slot = c;
        }
        // The translucent overlays are meant to lie over the content they sit on, not the window base.
        for (key, over) in [("hover", p.content), ("pressed", p.content), ("selection", p.content), ("sidebar", p.window)] {
            if let Some(c) = f.colors.get(key).and_then(|v| Color::parse(v)) {
                let slot = match key {
                    "hover" => &mut p.hover,
                    "pressed" => &mut p.pressed,
                    "selection" => &mut p.selection,
                    _ => &mut p.sidebar,
                };
                *slot = c.over(over);
            }
        }
        if let Some(a) = Color::parse(&f.accent) {
            p.accent = a.over(base);
        }
        for (key, slot) in [("window", &mut look.wash.window), ("sidebar", &mut look.wash.sidebar), ("content", &mut look.wash.content), ("card", &mut look.wash.card)] {
            if let Some(c) = f.colors.get(key).and_then(|v| Color::parse(v)) {
                *slot = c;
            }
        }
        if !f.font.trim().is_empty() {
            look.font = f.font.trim().to_string();
        }
        if (75..=150).contains(&f.text_percent) {
            look.text_percent = f.text_percent;
        }
        look.material = match f.material.as_str() {
            "mica" => Material::Mica,
            "mica_alt" => Material::MicaAlt,
            "acrylic" => Material::Acrylic,
            "glass" => Material::Glass,
            _ => Material::Solid,
        };
        if theme == Theme::Black {
            look.material = Material::Solid;
        }
        look.glass = f.glass.map(|g| [g.frost, g.tint, g.refraction, g.saturation, g.surface]);
        if !f.language.is_empty() {
            look.language = f.language;
        }
        Some(look)
    }

    pub fn load(path: &Path) -> Option<Look> {
        Look::parse(&std::fs::read_to_string(path).ok()?)
    }
}

/// Where `look.json` is: `RUSTYFILES_LOOK`, else two folders above the
/// program (`<add-ons folder>\<id>\<version>\rustycleaner.exe`).
pub fn look_path(exe: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RUSTYFILES_LOOK") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let p = exe.parent()?.parent()?.parent()?.join("look.json");
    p.is_file().then_some(p)
}

/// `--theme light|dark|black|system` from the command line.
pub fn theme_arg(args: &[String]) -> Option<Theme> {
    let i = args.iter().position(|a| a == "--theme")?;
    match args.get(i + 1)?.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        "black" => Some(Theme::Black),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colours() {
        assert_eq!(Color::parse("#FF0000"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(Color::parse("#ffffff80").map(|c| (c.a * 255.0).round() as u8), Some(128));
        assert_eq!(Color::parse("red"), None);
        assert_eq!(Color::parse("#12345"), None);
        assert_eq!(Color::rgb(0x11, 0x22, 0x33).colorref(), 0x00332211);
    }

    #[test]
    fn reads_the_documented_example() {
        let json = r##"{
          "version": 1, "theme": "dark", "theme_setting": "system", "language": "de", "accent": "#29F7FF",
          "font": "Segoe UI Variable Text", "text_percent": 112, "material": "glass",
          "glass": { "frost": 50, "tint": 50, "refraction": 50, "saturation": 50, "surface": 50 },
          "colors": { "window": "#20202066", "text": "#FFFFFFF0", "accent": "#29F7FF", "danger": "#FF99A4", "unknown": "#000000" }
        }"##;
        let l = Look::parse(json).unwrap();
        assert_eq!(l.theme, Theme::Dark);
        assert_eq!(l.material, Material::Glass);
        assert_eq!(l.glass, Some([50; 5]));
        assert_eq!(l.text_percent, 112);
        assert_eq!(l.language, "de");
        assert_eq!(l.palette.accent, Color::rgb(0x29, 0xF7, 0xFF));
        assert_eq!(l.palette.danger, Color::rgb(0xFF, 0x99, 0xA4));
        assert_eq!(l.palette.text.a, 1.0, "translucent colours become opaque");
        assert!((l.wash.window.a - 0x66 as f32 / 255.0).abs() < 0.01, "but the wash keeps its alpha");
        assert!(l.see_through());
        assert!((l.glass_wash().window.a - l.wash.window.a).abs() < 0.01, "surface 50 leaves the wash as it is");
        assert!((l.palette.text.r - 0xF0 as f32 / 255.0).abs() < 0.01);
    }

    #[test]
    fn black_is_always_solid_and_bad_values_keep_defaults() {
        let l = Look::parse(r#"{"theme":"black","material":"mica","text_percent":400,"font":"  "}"#).unwrap();
        assert_eq!(l.material, Material::Solid);
        assert_eq!(l.text_percent, 100);
        assert_eq!(l.font, "Segoe UI Variable Text");
        assert_eq!(l.palette.window, Color::rgb(0, 0, 0));
        assert!(Look::parse("not json").is_none());
    }

    #[test]
    fn theme_argument() {
        let a = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(theme_arg(&a("--theme light --lang de")), Some(Theme::Light));
        assert_eq!(theme_arg(&a("--theme system")), None);
        assert_eq!(theme_arg(&a("--lang de")), None);
    }
}
