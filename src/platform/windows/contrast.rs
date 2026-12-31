use std::mem::size_of;

use windows::Win32::{
    Graphics::Gdi::{
        COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW,
        COLOR_WINDOWTEXT, GetSysColor, SYS_COLOR_INDEX,
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        },
    },
};

use crate::{
    colors::{Marks, Rgb, ink, paper},
    document::Theme,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Contrast {
    pub paper: Rgb,
    pub text: Rgb,
    pub button: Rgb,
    pub disabled: Rgb,
    pub highlight: Rgb,
    pub highlight_text: Rgb,
}

#[derive(Clone, Copy)]
pub(super) enum Role {
    Paper,
    Text,
    Button,
    Disabled,
    Highlight,
}

impl Contrast {
    pub fn read() -> Option<Self> {
        let mut settings = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                settings.cbSize,
                Some(std::ptr::from_mut(&mut settings).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            )
            .ok()?;
        }
        (settings.dwFlags & HCF_HIGHCONTRASTON == HCF_HIGHCONTRASTON).then(|| Self {
            paper: system(COLOR_WINDOW),
            text: system(COLOR_WINDOWTEXT),
            button: system(COLOR_BTNTEXT),
            disabled: system(COLOR_GRAYTEXT),
            highlight: system(COLOR_HIGHLIGHT),
            highlight_text: system(COLOR_HIGHLIGHTTEXT),
        })
    }

    pub fn theme(&self) -> Theme {
        let white = self.paper.contrast(Rgb(255, 255, 255));
        if white > self.paper.contrast(Rgb(0, 0, 0)) {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    pub fn role(&self, role: Role) -> Rgb {
        match role {
            Role::Paper => self.paper,
            Role::Text => self.text,
            Role::Button => self.button,
            Role::Disabled => self.disabled,
            Role::Highlight => self.highlight,
        }
    }

    pub fn marks(&self) -> Marks {
        Marks {
            accent: self.text,
            select: self.highlight,
            select_ink: self.highlight_text,
            outline_current: false,
        }
    }

    pub fn recolor(&self, bgra: &mut [u8]) {
        let theme = self.theme();
        let (low, high) = (f32::from(paper(theme).0), f32::from(ink(theme).0));
        let table = |from: u8, to: u8| -> [u8; 256] {
            let (from, to) = (f32::from(from), f32::from(to));
            std::array::from_fn(|value| {
                let amount = ((value as f32 - low) / (high - low)).clamp(0.0, 1.0);
                (from + (to - from) * amount).round() as u8
            })
        };
        let tables = [
            table(self.paper.2, self.text.2),
            table(self.paper.1, self.text.1),
            table(self.paper.0, self.text.0),
        ];
        for pixel in bgra.as_chunks_mut::<4>().0 {
            for (value, table) in pixel.iter_mut().zip(&tables) {
                *value = table[usize::from(*value)];
            }
        }
    }
}

fn system(index: SYS_COLOR_INDEX) -> Rgb {
    let [r, g, b, _] = unsafe { GetSysColor(index) }.to_le_bytes();
    Rgb(r, g, b)
}

#[cfg(test)]
pub(super) const NIGHT_SKY: Contrast = Contrast {
    paper: Rgb(0, 0, 0),
    text: Rgb(255, 255, 255),
    button: Rgb(0xFF, 0xEE, 0x32),
    disabled: Rgb(0xA6, 0xA6, 0xA6),
    highlight: Rgb(0xD6, 0xB4, 0xFD),
    highlight_text: Rgb(0x2B, 0x2B, 0x2B),
};

#[cfg(test)]
mod tests {
    use super::{Contrast, NIGHT_SKY};
    use crate::{colors::Rgb, document::Theme};

    #[test]
    fn pages_take_the_contrast_theme_colors() {
        let desert = Contrast {
            paper: Rgb(0xFF, 0xFA, 0xEF),
            text: Rgb(0x3D, 0x3D, 0x3D),
            ..NIGHT_SKY
        };
        assert!(NIGHT_SKY.theme() == Theme::Dark && desert.theme() == Theme::Light);
        let mut page = [26, 26, 26, 255, 230, 230, 230, 255];
        NIGHT_SKY.recolor(&mut page);
        assert_eq!(page, [0, 0, 0, 255, 255, 255, 255, 255]);
        let mut page = [255, 255, 255, 255, 0, 0, 0, 255];
        desert.recolor(&mut page);
        assert_eq!(page, [0xEF, 0xFA, 0xFF, 255, 0x3D, 0x3D, 0x3D, 255]);
    }
}
