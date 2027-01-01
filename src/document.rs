pub(crate) mod flow;
mod pdf;

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) use pdf::VerifiedCopy;
#[cfg(windows)]
pub(crate) use pdf::file_save::{copy_unedited, replace_existing};
pub(crate) use pdf::{FixedPdf, raster_bytes};

use std::{
    fmt, io,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Page {
    pub index: usize,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Theme {
    Light,
    Dark,
}

pub(crate) struct Raster {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct Glyph {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub separator: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutlineEntry {
    pub title: String,
    pub page: Option<usize>,
    pub depth: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageContentBounds {
    pub top_bottom: PageRect,
    pub all_sides: PageRect,
    pub visible: PageRect,
    pub blank: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SearchHit {
    pub rects: Vec<PageRect>,
}

#[derive(Clone, Default)]
pub(crate) struct SaveGate(Arc<OnceLock<Claim>>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Claim {
    Replacing,
    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    Abandoned,
}

impl SaveGate {
    pub fn replace(&self) -> Result<(), SaveError> {
        if *self.0.get_or_init(|| Claim::Replacing) == Claim::Replacing {
            Ok(())
        } else {
            Err(SaveError::Io(io::ErrorKind::Interrupted.into()))
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    pub fn abandon(&self) -> bool {
        *self.0.get_or_init(|| Claim::Abandoned) == Claim::Abandoned
    }
}

#[derive(Debug)]
pub(crate) enum SaveError {
    InvalidPages,
    OnePage,
    Unsupported,
    Signed,
    Encrypted,
    Xfa,
    PageReferences,
    TooLarge,
    Damaged,
    Fidelity,
    Exists,
    SourceChanged,
    Io(io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPages => f.write_str("A PDF copy must keep at least one page, in order."),
            Self::OnePage => f.write_str("This PDF has only one page. There are no pages to remove."),
            Self::Unsupported => f.write_str("This PDF can’t be edited safely."),
            Self::Signed => {
                f.write_str("This PDF is signed. Removing pages would invalidate its signature.")
            }
            Self::Encrypted => {
                f.write_str("This PDF is encrypted. Griffo can open it, but can’t remove pages.")
            }
            Self::Xfa => f.write_str("Pages can’t be removed from this XFA form."),
            Self::PageReferences => f.write_str(
                "This PDF still references a removed page from kept content. The PDF was not changed.",
            ),
            Self::TooLarge => {
                f.write_str("Removing pages would make this PDF larger. The PDF was not changed.")
            }
            Self::Damaged => f.write_str("A readable PDF copy couldn’t be created."),
            Self::Fidelity => f.write_str(
                "Saving would change content on the pages you kept. The PDF was not changed.",
            ),
            Self::Exists => f.write_str("A file already exists at that location."),
            Self::SourceChanged => {
                f.write_str("This PDF changed on disk. Reopen it before saving.")
            }
            Self::Io(error) => write!(f, "The PDF copy couldn’t be written: {error}"),
        }
    }
}

#[derive(Debug)]
pub(crate) enum OpenError {
    Password,
    WrongPassword,
    Unsupported,
    Protected,
    Damaged,
    TooLarge,
    Io(io::Error),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password => f.write_str("This PDF requires a password."),
            Self::WrongPassword => f.write_str("That password didn’t unlock the PDF."),
            Self::Unsupported => f.write_str("This file or feature isn’t supported."),
            Self::Protected => f.write_str("This book is copy-protected, so Griffo can’t open it."),
            Self::Damaged => f.write_str("This document is damaged or incomplete."),
            Self::TooLarge => f.write_str("This document exceeds Griffo’s size limit."),
            Self::Io(error) => write!(f, "The file couldn’t be read: {error}"),
        }
    }
}
