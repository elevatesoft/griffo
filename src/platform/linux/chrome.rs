#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Desktop {
    Gnome,
    Plasma,
    Server,
}

impl Desktop {
    pub fn detect() -> Self {
        if std::env::var_os("GTK_CSD").is_some_and(|value| value == "0") {
            return Self::Server;
        }
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .or_else(|_| std::env::var("XDG_SESSION_DESKTOP"))
            .unwrap_or_default();
        if desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("kde") || name.eq_ignore_ascii_case("plasma"))
        {
            Self::Plasma
        } else {
            Self::Gnome
        }
    }

    pub fn class(self) -> &'static std::ffi::CStr {
        match self {
            Self::Gnome => c"gnome",
            Self::Plasma => c"plasma",
            Self::Server => c"server",
        }
    }

    pub fn strip(self) -> i32 {
        match self {
            Self::Gnome => 46,
            Self::Plasma | Self::Server => 32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Minimize,
    Maximize,
    Close,
}

pub(super) fn button_order(layout: &str) -> (Vec<Button>, Vec<Button>) {
    use Button::*;
    let (left, right) = layout.split_once(':').unwrap_or(("", layout));
    let mut seen = Vec::new();
    let mut side = |value: &str| {
        value
            .split(',')
            .filter_map(|name| {
                let button = match name.trim() {
                    "minimize" => Minimize,
                    "maximize" => Maximize,
                    "close" => Close,
                    _ => return None,
                };
                if seen.contains(&button) {
                    return None;
                }
                seen.push(button);
                Some(button)
            })
            .collect()
    };
    (side(left), side(right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Button::*;

    #[test]
    fn buttons_follow_desktop_side_and_order() {
        assert_eq!(button_order(":close"), (vec![], vec![Close]));
        assert_eq!(
            button_order("close,menu,minimize:maximize,close"),
            (vec![Close, Minimize], vec![Maximize])
        );
        assert_eq!(button_order(":"), (vec![], vec![]));
    }
}
