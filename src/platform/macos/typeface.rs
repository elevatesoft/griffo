use std::cell::RefCell;

use objc2::{AnyThread, MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSAttributedStringNSExtendedStringDrawing, NSFont, NSFontAttributeName, NSFontManager,
    NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold, NSScreen,
    NSStringDrawingOptions,
};
use objc2_foundation::{
    NSArray, NSMutableAttributedString, NSNumber, NSRange, NSRect, NSSize, NSString,
};

use crate::fonts::{Member, matching, needed, weights};

use super::{paper::Weight, prefs};

const KEY: &str = "InterfaceFont";

#[derive(Clone)]
pub(super) struct Face {
    pub font: Retained<NSFont>,
    pub drop: Option<f64>,
}

struct Interface {
    chosen: Option<String>,
    names: Option<[String; 3]>,
    faces: Vec<(f64, Weight, Face)>,
}

thread_local! {
    static INTERFACE: RefCell<Interface> = RefCell::new(Interface::new(
        prefs::read(KEY).filter(|name| !name.is_empty()),
    ));
}

impl Interface {
    fn new(chosen: Option<String>) -> Self {
        Self {
            names: chosen.as_deref().and_then(members),
            chosen,
            faces: Vec::new(),
        }
    }
}

pub(super) fn chosen() -> Option<(String, bool)> {
    INTERFACE.with_borrow(|s| s.chosen.clone().map(|name| (name, s.names.is_some())))
}

pub(super) fn choose(family: Option<String>) {
    prefs::write(KEY, family.as_deref().unwrap_or_default());
    INTERFACE.replace(Interface::new(family));
}

pub(super) fn face(size: f64, weight: Weight) -> Face {
    INTERFACE.with_borrow_mut(|s| {
        let found = s
            .faces
            .iter()
            .find(|(known, heavy, _)| *known == size && *heavy == weight);
        if let Some((.., face)) = found {
            return face.clone();
        }
        let face = s
            .names
            .as_ref()
            .and_then(|names| custom(&names[weight as usize], size))
            .unwrap_or_else(|| Face {
                font: system(size, weight),
                drop: None,
            });
        s.faces.push((size, weight, face.clone()));
        face
    })
}

pub(super) fn family_face(family: &str) -> Option<Face> {
    custom(&members(family)?[0], 13.0)
}

pub(super) fn system(size: f64, weight: Weight) -> Retained<NSFont> {
    let weight = unsafe {
        match weight {
            Weight::Regular => NSFontWeightRegular,
            Weight::Medium => NSFontWeightMedium,
            Weight::Semibold => NSFontWeightSemibold,
        }
    };
    NSFont::systemFontOfSize_weight(size, weight)
}

fn custom(name: &str, size: f64) -> Option<Face> {
    let font = NSFont::fontWithName_size(&NSString::from_str(name), size)?;
    let system = system(size, Weight::Regular);
    let scale = MainThreadMarker::new()
        .and_then(NSScreen::mainScreen)
        .map_or(1.0, |screen| screen.backingScaleFactor());
    let taller = (capital(&font) - capital(&system)) / 2.0;
    let below = |font: &NSFont| (-font.descender()).round();
    let drop = below(&font) - below(&system) + (taller * scale).round() / scale;
    Some(Face {
        font,
        drop: Some(drop),
    })
}

pub(super) fn capital(font: &NSFont) -> f64 {
    ink("H", font).size.height
}

fn ink(text: &str, font: &NSFont) -> NSRect {
    let text = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(text),
    );
    unsafe {
        text.addAttribute_value_range(NSFontAttributeName, font, NSRange::new(0, text.length()));
    }
    text.boundingRectWithSize_options_context(
        NSSize::new(10_000.0, 10_000.0),
        NSStringDrawingOptions::UsesDeviceMetrics,
        None,
    )
}

fn members(family: &str) -> Option<[String; 3]> {
    let manager = NSFontManager::sharedFontManager(MainThreadMarker::new()?);
    let members = manager.availableMembersOfFontFamily(&NSString::from_str(family))?;
    let members = (0..members.count())
        .filter_map(|index| {
            let member = members.objectAtIndex(index).downcast::<NSArray>().ok()?;
            let number = |at| {
                let value = member.objectAtIndex(at).downcast::<NSNumber>().ok()?;
                Some(value.integerValue())
            };
            let traits = number(3)?;
            Some(Member {
                name: member
                    .objectAtIndex(0)
                    .downcast::<NSString>()
                    .ok()?
                    .to_string(),
                weight: number(2)?,
                italic: traits & 1 != 0,
                width: (traits & 0x60) as usize,
            })
        })
        .collect::<Vec<_>>();
    weights(&members)
}

pub(super) fn installed(mtm: MainThreadMarker) -> Vec<String> {
    let families = NSFontManager::sharedFontManager(mtm).availableFontFamilies();
    let mut names = (0..families.count())
        .map(|index| families.objectAtIndex(index).to_string())
        .filter(|name| !name.starts_with('.') && name != "Apple Symbols" && usable(name))
        .collect::<Vec<_>>();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

fn usable(family: &str) -> bool {
    let Some(names) = members(family) else {
        return false;
    };
    let Some(font) = NSFont::fontWithName_size(&NSString::from_str(&names[0]), 13.0) else {
        return false;
    };
    if font.fontDescriptor().symbolicTraits().0 >> 28 == 12 {
        return false;
    }
    let covered = font.coveredCharacterSet();
    if !needed().all(|letter| covered.longCharacterIsMember(letter as u32)) {
        return false;
    }
    let (capital, tall) = (ink("H", &font), ink("Ålgjpqy", &font));
    let middle = capital.origin.y + capital.size.height / 2.0;
    let above = tall.origin.y + tall.size.height - middle;
    above.round() <= 9.0 && (middle - tall.origin.y).round() <= 12.0
}

pub(super) fn search(families: &[String], query: &str) -> Vec<Option<String>> {
    let mut names = vec![String::from("System font")];
    names.extend_from_slice(families);
    matching(&names, query)
        .into_iter()
        .map(|name| Some(name).filter(|name| name != "System font"))
        .collect()
}
