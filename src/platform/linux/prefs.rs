use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use crate::colors::{Choice, Pick, Rgb};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Prefs {
    pub appearance: Appearance,
    pub reduce_motion: bool,
    pub margins: usize,
    pub accent: Pick,
    pub select: Pick,
    pub font: Option<String>,
}

fn path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".config"))
        })?;
    Some(base.join("griffo/preferences"))
}

impl Prefs {
    pub fn load() -> Self {
        path()
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|text| Self::decode(&text))
            .unwrap_or_default()
    }

    fn decode(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            match line {
                "appearance=light" => prefs.appearance = Appearance::Light,
                "appearance=dark" => prefs.appearance = Appearance::Dark,
                "appearance=system" => prefs.appearance = Appearance::System,
                "reduce_motion=true" => prefs.reduce_motion = true,
                "reduce_motion=false" => prefs.reduce_motion = false,
                _ => {
                    let Some((key, value)) = line.split_once('=') else {
                        continue;
                    };
                    match key {
                        "margins" => {
                            if let Some(margins) = value.parse::<usize>().ok().filter(|n| *n < 3) {
                                prefs.margins = margins;
                            }
                        }
                        "accent" => prefs.accent = decode_pick(value),
                        "select" => prefs.select = decode_pick(value),
                        "font" if !value.is_empty() && !value.chars().any(char::is_control) => {
                            prefs.font = Some(value.to_owned());
                        }
                        _ => {}
                    }
                }
            }
        }
        prefs
    }

    pub fn save(&self) -> io::Result<()> {
        let path = path().ok_or(io::ErrorKind::NotFound)?;
        self.save_at(&path)
    }

    fn save_at(&self, path: &Path) -> io::Result<()> {
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(dir)?;
        let name = match self.appearance {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        };
        for attempt in 0..32 {
            let staged = dir.join(format!(".preferences-{}-{attempt}", std::process::id()));
            let mut file = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staged)
            {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            let result = (|| {
                writeln!(
                    file,
                    "appearance={name}\nreduce_motion={}\nmargins={}\naccent={}\nselect={}\nfont={}",
                    self.reduce_motion,
                    self.margins,
                    encode_pick(self.accent),
                    encode_pick(self.select),
                    self.font.as_deref().unwrap_or_default(),
                )?;
                file.sync_all()?;
                fs::rename(&staged, path)
            })();
            if result.is_err() {
                let _ = fs::remove_file(&staged);
            }
            return result;
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

fn decode_pick(value: &str) -> Pick {
    let (choice, custom) = value.split_once(',').unwrap_or((value, ""));
    let custom = Rgb::parse(custom);
    let choice = match choice {
        "custom" if custom.is_some() => Choice::Custom,
        other => Choice::Preset(other.parse::<usize>().ok().filter(|n| *n < 6).unwrap_or(0)),
    };
    Pick { choice, custom }
}

fn encode_pick(pick: Pick) -> String {
    let choice = match pick.choice {
        Choice::Preset(index) => index.to_string(),
        Choice::Custom => "custom".to_owned(),
    };
    format!(
        "{choice},{}",
        pick.custom.map(|rgb| rgb.to_string()).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_preferences_leave_defaults_intact() {
        assert_eq!(
            Prefs::decode("appearance=invalid\nreduce_motion=maybe"),
            Prefs::default()
        );
        assert_eq!(
            Prefs::decode("future=yes\nappearance=dark\nreduce_motion=true"),
            Prefs {
                appearance: Appearance::Dark,
                reduce_motion: true,
                ..Prefs::default()
            }
        );
    }

    #[test]
    fn color_custom_remains_available_after_selecting_a_preset() {
        let pick = Pick {
            choice: Choice::Preset(2),
            custom: Some(Rgb(0, 133, 126)),
        };
        assert_eq!(decode_pick(&encode_pick(pick)), pick);
        assert_eq!(decode_pick("file,invalid"), Pick::default());
    }
}
