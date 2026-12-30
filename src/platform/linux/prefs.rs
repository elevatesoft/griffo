use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Prefs {
    pub appearance: Appearance,
    pub reduce_motion: bool,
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
                _ => {}
            }
        }
        prefs
    }

    pub fn save(self) -> io::Result<()> {
        let path = path().ok_or(io::ErrorKind::NotFound)?;
        self.save_at(&path)
    }

    fn save_at(self, path: &Path) -> io::Result<()> {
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
                    "appearance={name}\nreduce_motion={}",
                    self.reduce_motion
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
                reduce_motion: true
            }
        );
    }
}
