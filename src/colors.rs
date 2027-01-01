use std::fmt;

use crate::document::{Theme, flow::Token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rgb(pub u8, pub u8, pub u8);

const fn hex(value: u32) -> Rgb {
    Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

const BLACK: Rgb = hex(0x000000);
const WHITE: Rgb = hex(0xFFFFFF);

pub(crate) const ACCENTS: [(Rgb, Rgb); 6] = [
    (hex(0x000000), hex(0xE6E6E6)),
    (hex(0xC22F20), hex(0xFF8272)),
    (hex(0xA85200), hex(0xF2A65A)),
    (hex(0x1E7A3C), hex(0x74CC8E)),
    (hex(0x1F5FCC), hex(0x86B4FF)),
    (hex(0x7A45C2), hex(0xC3A2FA)),
];

pub(crate) const SELECTS: [(Rgb, Rgb); 6] = [
    (hex(0xD4D4D4), hex(0x4F4F4F)),
    (hex(0xFFE27A), hex(0x665200)),
    (hex(0xFFCFA3), hex(0x6E431A)),
    (hex(0xBDE6C1), hex(0x23562F)),
    (hex(0xBCDBFF), hex(0x234B78)),
    (hex(0xFFC8D8), hex(0x6B3049)),
];

pub(crate) fn paper(theme: Theme) -> Rgb {
    by_theme((WHITE, hex(0x1A1A1A)), theme)
}

pub(crate) fn ink(theme: Theme) -> Rgb {
    by_theme((BLACK, hex(0xE6E6E6)), theme)
}

pub(crate) fn secondary(theme: Theme) -> Rgb {
    by_theme((hex(0x6B6B6B), hex(0x9A9A9A)), theme)
}

pub(crate) fn formula(rgb: Option<u32>, background: Rgb, theme: Theme) -> Rgb {
    let start = rgb.map_or_else(|| ink(theme), hex);
    if start.contrast(background) >= 4.5 {
        return start;
    }
    let toward = if WHITE.contrast(background) > BLACK.contrast(background) {
        WHITE
    } else {
        BLACK
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..8 {
        let middle = (low + high) / 2.0;
        if start.mix(toward, middle).contrast(background) >= 4.5 {
            high = middle;
        } else {
            low = middle;
        }
    }
    start.mix(toward, high)
}

pub(crate) fn code(token: Token, theme: Theme) -> Rgb {
    let pair = match token {
        Token::Text => (hex(0x1A1A1A), hex(0xD6D6D6)),
        Token::Keyword => (hex(0xB3261E), hex(0xF0A35E)),
        Token::Name => (hex(0x1F5FCC), hex(0x7DB8F0)),
        Token::String => (hex(0x1B7A3D), hex(0x8CCB8C)),
        Token::Number => (hex(0x7645C4), hex(0xC9A0EC)),
        Token::Comment => (hex(0x6B6B6B), hex(0x8A8A8A)),
    };
    by_theme(pair, theme)
}

pub(crate) fn by_theme(pair: (Rgb, Rgb), theme: Theme) -> Rgb {
    match theme {
        Theme::Light => pair.0,
        Theme::Dark => pair.1,
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

impl Rgb {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let digits = text.strip_prefix('#').unwrap_or(text);
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        match digits.len() {
            6 => Some(hex(value)),
            3 => Some(Rgb(
                (value >> 8) as u8 * 17,
                (value >> 4 & 15) as u8 * 17,
                (value & 15) as u8 * 17,
            )),
            _ => None,
        }
    }

    pub fn mix(self, other: Self, amount: f64) -> Self {
        let blend = |a: u8, b: u8| {
            (f64::from(a) + (f64::from(b) - f64::from(a)) * amount.clamp(0.0, 1.0)).round() as u8
        };
        Self(
            blend(self.0, other.0),
            blend(self.1, other.1),
            blend(self.2, other.2),
        )
    }

    fn linear(self) -> [f64; 3] {
        [self.0, self.1, self.2].map(|value| {
            let value = f64::from(value) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        })
    }

    pub fn contrast(self, other: Self) -> f64 {
        let luminance = |color: Self| {
            let [r, g, b] = color.linear();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(self), luminance(other));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn oklab(self) -> [f64; 3] {
        let [r, g, b] = self.linear();
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        [
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        ]
    }

    fn from_oklab([light, a, b]: [f64; 3]) -> Option<Self> {
        let l = (light + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m = (light - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s = (light - 0.0894841775 * a - 1.2914855480 * b).powi(3);
        let rgb = [
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
        ];
        if rgb.iter().any(|v| !(-0.0001..=1.0001).contains(v)) {
            return None;
        }
        let [r, g, b] = rgb.map(|v| {
            let v = v.clamp(0.0, 1.0);
            let v = if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            (v * 255.0).round() as u8
        });
        Some(Self(r, g, b))
    }

    fn at_lightness([_, a, b]: [f64; 3], light: f64) -> Self {
        let at = |chroma: f64| Self::from_oklab([light, a * chroma, b * chroma]);
        if let Some(color) = at(1.0) {
            return color;
        }
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..20 {
            let middle = (low + high) / 2.0;
            if at(middle).is_some() {
                low = middle;
            } else {
                high = middle;
            }
        }
        at(low).unwrap_or(if light > 0.5 { WHITE } else { BLACK })
    }

    fn readable(self, theme: Theme, minimum: f64) -> Self {
        let paper = paper(theme);
        let lab = self.oklab();
        let step = match theme {
            Theme::Light => -0.005,
            Theme::Dark => 0.005,
        };
        let mut color = self;
        let mut light = lab[0];
        while color.contrast(paper) < minimum && (0.0..=1.0).contains(&light) {
            light += step;
            color = Self::at_lightness(lab, light.clamp(0.0, 1.0));
        }
        color
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Preset(usize),
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pick {
    pub choice: Choice,
    pub custom: Option<Rgb>,
}

impl Default for Pick {
    fn default() -> Self {
        Self {
            choice: Choice::Preset(0),
            custom: None,
        }
    }
}

impl Pick {
    pub fn typed(&self, presets: &[(Rgb, Rgb); 6], theme: Theme) -> Rgb {
        match (self.choice, self.custom) {
            (Choice::Custom, Some(color)) => color,
            (Choice::Preset(index), _) => by_theme(presets[index], theme),
            (Choice::Custom, None) => by_theme(presets[0], theme),
        }
    }

    pub fn enter(&mut self, color: Rgb, presets: &[(Rgb, Rgb); 6], theme: Theme) {
        if let Some(index) = presets
            .iter()
            .position(|&pair| by_theme(pair, theme) == color)
        {
            self.choice = Choice::Preset(index);
        } else {
            self.choice = Choice::Custom;
            self.custom = Some(color);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct Prefs {
    pub appearance: Appearance,
    pub accent: Pick,
    pub select: Pick,
    pub reduce_motion: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Marks {
    pub accent: Rgb,
    pub select: Rgb,
    pub select_ink: Rgb,
    pub outline_current: bool,
}

impl Prefs {
    pub fn marks(&self, theme: Theme) -> Marks {
        let accent = self.accent.typed(&ACCENTS, theme).readable(theme, 4.5);
        let select = self.select.typed(&SELECTS, theme).readable(theme, 1.25);
        let normal = ink(theme);
        let select_ink = if normal.contrast(select) >= 4.5 {
            normal
        } else if BLACK.contrast(select) >= WHITE.contrast(select) {
            BLACK
        } else {
            WHITE
        };
        Marks {
            accent,
            select,
            select_ink,
            outline_current: accent.contrast(select) < 1.5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom(accent: u32, select: u32) -> Prefs {
        let pick = |value| Pick {
            choice: Choice::Custom,
            custom: Some(hex(value)),
        };
        Prefs {
            accent: pick(accent),
            select: pick(select),
            ..Prefs::default()
        }
    }

    fn near(a: Rgb, b: Rgb) -> bool {
        a.0.abs_diff(b.0) <= 5 && a.1.abs_diff(b.1) <= 5 && a.2.abs_diff(b.2) <= 5
    }

    #[test]
    fn typed_colours_adjust_to_the_values_in_the_design() {
        for (typed, light, dark) in [
            (0xFFD400, 0x8C7405, 0xFFD400),
            (0x0B7A75, 0x0B7A75, 0x30918B),
            (0x0A1F5C, 0x0A1F5C, 0x6281C7),
        ] {
            let prefs = custom(typed, 0xD4D4D4);
            assert!(near(prefs.marks(Theme::Light).accent, hex(light)));
            assert!(near(prefs.marks(Theme::Dark).accent, hex(dark)));
        }
        for (typed, light, light_ink, dark, dark_ink) in [
            (0xFFFCE0, 0xE9E6CB, 0x000000, 0xFFFCE0, 0x000000),
            (0x0A1F5C, 0x0A1F5C, 0xFFFFFF, 0x122966, 0xE6E6E6),
            (0xFF7A59, 0xFF7A59, 0x000000, 0xFF7A59, 0x000000),
        ] {
            let prefs = custom(0x000000, typed);
            let marks = prefs.marks(Theme::Light);
            assert!(near(marks.select, hex(light)));
            assert_eq!(marks.select_ink, hex(light_ink));
            let marks = prefs.marks(Theme::Dark);
            assert!(near(marks.select, hex(dark)));
            assert_eq!(marks.select_ink, hex(dark_ink));
        }
    }

    #[test]
    fn presets_are_never_adjusted() {
        for theme in [Theme::Light, Theme::Dark] {
            for index in 0..6 {
                let pick = Pick {
                    choice: Choice::Preset(index),
                    custom: None,
                };
                let marks = Prefs {
                    accent: pick,
                    select: pick,
                    ..Prefs::default()
                }
                .marks(theme);
                assert_eq!(marks.accent, by_theme(ACCENTS[index], theme));
                assert_eq!(marks.select, by_theme(SELECTS[index], theme));
                assert_eq!(marks.select_ink, ink(theme));
            }
        }
    }

    #[test]
    fn every_custom_colour_stays_readable() {
        for index in 0..4096_u32 {
            let value =
                (index >> 8 & 15) * 0x110000 + (index >> 4 & 15) * 0x1100 + (index & 15) * 0x11;
            for theme in [Theme::Light, Theme::Dark] {
                let marks = custom(value, value).marks(theme);
                assert!(marks.accent.contrast(paper(theme)) >= 4.5);
                assert!(marks.select.contrast(paper(theme)) >= 1.25);
                assert!(marks.select_ink.contrast(marks.select) >= 4.5);
            }
        }
    }

    #[test]
    fn hex_entry_accepts_short_forms_and_recognises_presets() {
        assert_eq!(Rgb::parse("0B7"), Some(hex(0x00BB77)));
        assert_eq!(Rgb::parse(" #0b7a75 "), Some(hex(0x0B7A75)));
        for invalid in ["", "#0B7G", "0B7A", "+12345", "#0B7A755"] {
            assert_eq!(Rgb::parse(invalid), None);
        }
        let mut pick = Pick::default();
        pick.enter(hex(0x0B7A75), &ACCENTS, Theme::Light);
        assert_eq!(pick.choice, Choice::Custom);
        pick.enter(hex(0x1F5FCC), &ACCENTS, Theme::Light);
        assert_eq!(pick.choice, Choice::Preset(4));
        assert_eq!(pick.custom, Some(hex(0x0B7A75)));
        assert_eq!(pick.typed(&ACCENTS, Theme::Dark), hex(0x86B4FF));
    }
}
