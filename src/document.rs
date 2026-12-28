#[cfg(any(target_os = "macos", test))]
pub(crate) mod flow;
mod pdf;

pub(crate) use pdf::{FixedPdf, raster_bytes};

use std::{fmt, io};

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

#[allow(dead_code, reason = "the screen-only trim interface lands separately")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageContentBounds {
    pub top_bottom: PageRect,
    pub all_sides: PageRect,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SearchHit {
    pub rects: Vec<PageRect>,
}

#[derive(Debug)]
pub(crate) enum OpenError {
    Password,
    WrongPassword,
    Unsupported,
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
            Self::Damaged => f.write_str("This document is damaged or incomplete."),
            Self::TooLarge => f.write_str("This document exceeds Griffo’s size limit."),
            Self::Io(error) => write!(f, "The file couldn’t be read: {error}"),
        }
    }
}
