use crate::{
    colors::{ACCENTS, Appearance, Pick, Prefs, Rgb, SELECTS},
    fonts,
    reader::margins::Mode,
};

use super::{Control, Panel};

pub(in crate::platform::windows) const SYSTEM_FONT: &str = "System font";
pub(in crate::platform::windows) const FONT_TOP: f32 = 286.0;
pub(in crate::platform::windows) const FONT_ROW: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::platform::windows) enum ColorRow {
    Accent,
    Select,
}

impl ColorRow {
    pub fn presets(self) -> &'static [(Rgb, Rgb); 6] {
        match self {
            Self::Accent => &ACCENTS,
            Self::Select => &SELECTS,
        }
    }

    pub fn pick(self, prefs: &Prefs) -> Pick {
        match self {
            Self::Accent => prefs.accent,
            Self::Select => prefs.select,
        }
    }

    pub fn pick_mut(self, prefs: &mut Prefs) -> &mut Pick {
        match self {
            Self::Accent => &mut prefs.accent,
            Self::Select => &mut prefs.select,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::platform::windows) struct ChoiceWord {
    pub label: &'static str,
    pub control: Control,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub selected: bool,
}

pub(in crate::platform::windows) fn choice_words(
    panel: &Panel,
    mut measure: impl FnMut(&str, bool) -> f32,
) -> Vec<ChoiceWord> {
    let prefs = panel.values.colors;
    let mut words = Vec::with_capacity(8);
    let mut row = |top, choices: &[(&'static str, Control, bool)]| {
        let mut left = 152.0;
        for &(label, control, selected) in choices {
            let right = left + measure(label, selected);
            words.push(ChoiceWord {
                label,
                control,
                left,
                top,
                right,
                selected,
            });
            left = right + 20.0;
        }
    };
    row(
        58.0,
        &[
            (
                "System",
                Control::Appearance(Appearance::System),
                prefs.appearance == Appearance::System,
            ),
            (
                "Light",
                Control::Appearance(Appearance::Light),
                prefs.appearance == Appearance::Light,
            ),
            (
                "Dark",
                Control::Appearance(Appearance::Dark),
                prefs.appearance == Appearance::Dark,
            ),
        ],
    );
    row(
        98.0,
        &[
            ("Off", Control::Motion(false), !prefs.reduce_motion),
            ("On", Control::Motion(true), prefs.reduce_motion),
        ],
    );
    row(
        138.0,
        &[
            (
                "Original",
                Control::Margins(Mode::Original),
                panel.values.margins == Mode::Original,
            ),
            (
                "Top and bottom",
                Control::Margins(Mode::Vertical),
                panel.values.margins == Mode::Vertical,
            ),
            (
                "All sides",
                Control::Margins(Mode::All),
                panel.values.margins == Mode::All,
            ),
        ],
    );
    words
}

pub(in crate::platform::windows) struct FontMenu {
    pub names: Vec<String>,
    pub visible: Vec<String>,
    pub query: String,
    pub active: usize,
    pub scroll: f32,
}

impl FontMenu {
    pub fn new(mut names: Vec<String>, selected: &str) -> Self {
        names.insert(0, SYSTEM_FONT.into());
        let active = names.iter().position(|name| name == selected).unwrap_or(0);
        let mut menu = Self {
            visible: names.clone(),
            names,
            query: String::new(),
            active,
            scroll: 0.0,
        };
        menu.show_active();
        menu
    }

    pub fn filter(&mut self) {
        self.visible = fonts::matching(&self.names, &self.query);
        self.active = 0;
        self.scroll = 0.0;
    }

    pub fn step(&mut self, direction: i32) {
        self.active = self
            .active
            .saturating_add_signed(direction as isize)
            .min(self.visible.len().saturating_sub(1));
        self.show_active();
    }

    pub fn scroll(&mut self, amount: f32) {
        self.scroll = (self.scroll + amount).clamp(0.0, self.limit());
    }

    pub fn limit(&self) -> f32 {
        (self.visible.len() as f32 * FONT_ROW - (512.0 - FONT_TOP)).max(0.0)
    }

    fn show_active(&mut self) {
        let y = self.active as f32 * FONT_ROW;
        if y < self.scroll {
            self.scroll = y;
        } else if y + FONT_ROW > self.scroll + 512.0 - FONT_TOP {
            self.scroll = y + FONT_ROW - (512.0 - FONT_TOP);
        }
    }
}

pub(in crate::platform::windows) const HUES: [Rgb; 7] = [
    Rgb(255, 0, 0),
    Rgb(255, 255, 0),
    Rgb(0, 255, 0),
    Rgb(0, 255, 255),
    Rgb(0, 0, 255),
    Rgb(255, 0, 255),
    Rgb(255, 0, 0),
];

pub(in crate::platform::windows) fn field_color(x: f32, y: f32) -> Rgb {
    let hue = x.clamp(0.0, 1.0) * 6.0;
    let left = (hue as usize).min(5);
    let base = HUES[left].mix(HUES[left + 1], f64::from(hue - left as f32));
    let amount = f64::from((y * 2.0 - 1.0).abs());
    base.mix(
        if y < 0.5 {
            Rgb(255, 255, 255)
        } else {
            Rgb(0, 0, 0)
        },
        amount,
    )
}

pub(in crate::platform::windows) fn field_point(Rgb(r, g, b): Rgb) -> (f32, f32) {
    let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    let delta = high - low;
    let hue = if delta == 0.0 {
        0.0
    } else if high == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if high == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    (
        hue / 6.0,
        if high + low > 1.0 {
            (1.0 - low) / 2.0
        } else {
            1.0 - high / 2.0
        },
    )
}
