use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    colors::Prefs,
    reader::{margins::Mode, prefs},
};

const KEY: PCWSTR = w!("Software\\Elevatesoft\\Griffo");

#[derive(Clone, Default)]
pub(in crate::platform::windows) struct Values {
    pub colors: Prefs,
    pub margins: Mode,
    pub font: String,
}

impl Values {
    pub fn load(read: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            colors: prefs::load(&read),
            margins: prefs::margin_mode(read("PageMargins").as_deref()),
            font: read("InterfaceFont").unwrap_or_default(),
        }
    }

    pub fn store(&self, mut write: impl FnMut(&str, &str)) {
        prefs::store(self.colors, &mut write);
        write("PageMargins", prefs::margin_value(self.margins));
        write("InterfaceFont", &self.font);
    }

    pub fn read_registry() -> Self {
        Self::load(|key| {
            let name = wide(key);
            let mut value = [0_u16; 256];
            let mut size = (value.len() * 2) as u32;
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    PCWSTR(name.as_ptr()),
                    RRF_RT_REG_SZ,
                    None,
                    Some(value.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            (status == ERROR_SUCCESS).then(|| {
                String::from_utf16_lossy(
                    &value[..value
                        .iter()
                        .position(|&unit| unit == 0)
                        .unwrap_or(value.len())],
                )
            })
        })
    }

    pub fn write_registry(&self) {
        self.store(|key, value| {
            let name = wide(key);
            let value = wide(value);
            unsafe {
                let _ = RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    PCWSTR(name.as_ptr()),
                    REG_SZ.0,
                    Some(value.as_ptr().cast()),
                    (value.len() * 2) as u32,
                );
            }
        });
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::colors::{Appearance, Choice, Rgb};

    use super::*;

    #[test]
    fn windows_settings_values_round_trip_without_touching_registry() {
        let mut data = BTreeMap::new();
        let mut values = Values::default();
        values.colors.appearance = Appearance::Dark;
        values.colors.reduce_motion = true;
        values.colors.select.choice = Choice::Preset(2);
        values.colors.accent.choice = Choice::Custom;
        values.colors.accent.custom = Some(Rgb(0, 133, 126));
        values.margins = Mode::All;
        values.font = "Arial".into();
        values.store(|key, value| {
            data.insert(key.to_owned(), value.to_owned());
        });
        let round_trip = Values::load(|key| data.get(key).cloned());
        assert_eq!(round_trip.colors, values.colors);
        assert!(round_trip.margins == values.margins);
        assert_eq!(round_trip.font, values.font);
    }
}
