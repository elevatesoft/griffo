mod formula;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap},
    ptr::NonNull,
};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAttachmentAttributeName, NSAutoresizingMaskOptions, NSBackgroundColorAttributeName,
    NSBaselineOffsetAttributeName, NSBezierPath, NSColor, NSFont, NSFontAttributeName,
    NSFontDescriptor, NSFontFeatureSelectorIdentifierKey, NSFontFeatureSettingsAttribute,
    NSFontFeatureTypeIdentifierKey, NSFontManager, NSFontTraitMask, NSForegroundColorAttributeName,
    NSImage, NSKernAttributeName, NSLayoutManager, NSLayoutManagerDelegate, NSLinkAttributeName,
    NSMutableParagraphStyle, NSParagraphStyle, NSParagraphStyleAttributeName, NSPasteboard,
    NSScrollView, NSStrikethroughStyleAttributeName, NSTextAlignment, NSTextAttachment,
    NSTextAttachmentCell, NSTextBlock, NSTextBlockDimension, NSTextBlockLayer,
    NSTextBlockValueType, NSTextContainer, NSTextStorage, NSTextTab, NSTextTable, NSTextTableBlock,
    NSTextTableLayoutAlgorithm, NSTextView, NSToolTipAttributeName, NSUnderlineStyleAttributeName,
    NSView, NSViewBoundsDidChangeNotification,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSIntersectsRect, NSMutableAttributedString, NSNotification,
    NSNotificationCenter, NSNumber, NSPoint, NSRange, NSRect, NSSize, NSString,
    NSStringCompareOptions, ns_string,
};

use crate::colors::{Prefs, Rgb, code as code_ink, ink as paper_ink, paper, secondary};
use crate::document::flow::{
    Alignment, Block, FlowDoc, Image, Inline, Link, Math, Paragraph, RunStyle, TAB, Table,
    TableWidth, Token, hanging_columns,
};
use crate::document::{OutlineEntry, Theme};
use formula::FormulaCell;

mod picture;

use picture::PictureCell;

const SCALE: f64 = 4.0 / 3.0;
const MAX_WIDTH: f64 = 16_384.0;
const MAX_HEIGHT: f64 = 100_000_000.0;
const TOP_INSET: f64 = 64.0;
const CODE_WIDTH: f64 = 760.0;
const CODE_TOP: f64 = 20.0;
const CODE_SIDE: f64 = 44.0;
const CODE_ADVANCE: f64 = 0.6;
const MIN_HANGING_LINE: usize = 24;

#[derive(Clone)]
pub(crate) struct FlowView {
    text: Retained<ReaderText>,
    container: Retained<NSTextContainer>,
    width: f64,
    code: bool,
}

struct Heading {
    title: String,
    level: u8,
    offset: usize,
    order: Option<usize>,
}

type Find = crate::find::FlowFind<Retained<NSString>, NSRange>;

struct TextState {
    storage: Retained<NSTextStorage>,
    manager: Retained<NSLayoutManager>,
    content: RefCell<TextContent>,
    dark: Cell<Option<bool>>,
    prefs: Cell<Prefs>,
    find: RefCell<Option<Find>>,
    marked: RefCell<BTreeSet<usize>>,
    pinned: Cell<Option<(usize, f64)>>,
    revealing: Cell<bool>,
    scrolled: Cell<Option<fn(&NSView)>>,
}

struct TextContent {
    headings: Vec<Heading>,
    anchors: HashMap<String, usize>,
    paint: Paint,
    case_edits: Vec<CaseEdit>,
    formulas: Vec<FormulaSpot>,
}

struct CaseEdit {
    display: NSRange,
    original: Option<char>,
}

struct FormulaSpot {
    display: NSRange,
    source: NSRange,
    formula: FormulaCell,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Ink {
    Text(Option<u32>),
    Code(Token),
    Muted,
}

#[derive(Default)]
struct Paint {
    ranges: Vec<(NSRange, Ink, Option<u32>)>,
    borders: Vec<Retained<NSTextTableBlock>>,
}

define_class!(
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoFlowText"]
    #[ivars = TextState]
    struct ReaderText;

    unsafe impl NSObjectProtocol for ReaderText {}

    unsafe impl NSLayoutManagerDelegate for ReaderText {
        #[unsafe(method(layoutManager:shouldBreakLineByWordBeforeCharacterAtIndex:))]
        fn breaks_line(&self, _: &NSLayoutManager, index: usize) -> bool {
            let storage = &self.ivars().storage;
            line_baseline(storage, index).is_none_or(|top| top > 0)
                || index == 0
                || matches!(storage.string().characterAtIndex(index - 1), 9 | 32)
        }

        #[unsafe(method(layoutManager:shouldSetLineFragmentRect:lineFragmentUsedRect:baselineOffset:inTextContainer:forGlyphRange:))]
        fn places_line(
            &self,
            manager: &NSLayoutManager,
            _: NonNull<NSRect>,
            used: NonNull<NSRect>,
            baseline: NonNull<f64>,
            _: &NSTextContainer,
            glyphs: NSRange,
        ) -> bool {
            self.center_line(manager, baseline, unsafe { used.as_ref().size.height }, glyphs)
        }
    }

    impl ReaderText {
        #[unsafe(method(updateDragTypeRegistration))]
        fn leave_drops_to_the_window(&self) { self.unregisterDraggedTypes(); }

        #[unsafe(method(clickedOnLink:atIndex:))]
        fn activate_link(&self, link: &AnyObject, _: usize) {
            if let Some(anchor) = link.downcast_ref::<NSString>()
                && let Some(offset) = self.ivars().content.borrow().anchors.get(&anchor.to_string()).copied() {
                self.scrollRangeToVisible(NSRange::new(offset, 0));
            }
        }

        #[unsafe(method(writeSelectionToPasteboard:type:))]
        fn write_selection(&self, pasteboard: &NSPasteboard, kind: &NSString) -> bool {
            if let Some(text) = self.copy_view() {
                text.writeSelectionToPasteboard_type(pasteboard, kind)
            } else {
                unsafe { objc2::msg_send![super(self), writeSelectionToPasteboard: pasteboard, type: kind] }
            }
        }

        #[unsafe(method(writeSelectionToPasteboard:types:))]
        fn write_selection_types(&self, pasteboard: &NSPasteboard, kinds: &NSArray<NSString>) -> bool {
            let Some(text) = self.copy_view() else {
                return unsafe { objc2::msg_send![super(self), writeSelectionToPasteboard: pasteboard, types: kinds] };
            };
            text.writeSelectionToPasteboard_types(pasteboard, kinds)
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { let _: () = objc2::msg_send![super(self), viewDidChangeEffectiveAppearance]; }
            self.refresh_colors();
        }

        #[unsafe(method(clipDidScroll:))]
        fn clip_changed(&self, _: &NSNotification) {
            self.mark_visible();
            if !self.ivars().revealing.get()
                && let Some(scrolled) = self.ivars().scrolled.get() {
                scrolled(self);
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            unsafe { let _: () = objc2::msg_send![super(self), drawRect: dirty]; }
            self.outline_match(dirty);
        }
    }
);

impl ReaderText {
    fn center_line(
        &self,
        manager: &NSLayoutManager,
        baseline: NonNull<f64>,
        used_height: f64,
        glyphs: NSRange,
    ) -> bool {
        let storage = &self.ivars().storage;
        let index = manager.characterIndexForGlyphAtIndex(glyphs.location);
        let Some(top) = line_baseline(storage, index) else {
            return false;
        };
        let mut top = f64::from(top.abs());
        let first = index == 0 || storage.string().characterAtIndex(index - 1) == 10;
        let math = !self.ivars().content.borrow().formulas.is_empty();
        if (first || math)
            && let Some(style) = unsafe {
                storage.attribute_atIndex_effectiveRange(
                    NSParagraphStyleAttributeName,
                    index,
                    std::ptr::null_mut(),
                )
            }
            .and_then(|style| style.downcast::<NSParagraphStyle>().ok())
        {
            let space = if first {
                style.paragraphSpacingBefore()
            } else {
                0.0
            };
            top += space;
            if math && used_height > style.minimumLineHeight() {
                return false;
            }
        }
        let shift = top - unsafe { *baseline.as_ref() };
        unsafe { *baseline.as_ptr() += shift };
        shift != 0.0
    }

    fn copy_view(&self) -> Option<Retained<NSTextView>> {
        let original = self.original_selection()?;
        let text = NSTextView::initWithFrame(self.mtm().alloc(), NSRect::ZERO);
        text.setRichText(true);
        unsafe { text.textStorage() }?.setAttributedString(&original);
        text.setSelectedRange(NSRange::new(0, original.length()));
        Some(text)
    }

    fn original_selection(&self) -> Option<Retained<NSMutableAttributedString>> {
        let state = self.ivars();
        let content = state.content.borrow();
        if content.case_edits.is_empty() && content.formulas.is_empty() {
            return None;
        }
        let selections = self.selectedRanges();
        let selected: Vec<_> = (0..selections.count())
            .map(|i| unsafe { selections.objectAtIndex(i).rangeValue() })
            .collect();
        let edits = |range: NSRange| {
            let start = content
                .case_edits
                .partition_point(|e| end(e.display) <= range.location);
            let tail = &content.case_edits[start..];
            &tail[..tail.partition_point(|e| e.display.location < end(range))]
        };
        let formulas = |range: NSRange| {
            let start = content
                .formulas
                .partition_point(|spot| end(spot.display) <= range.location);
            let tail = &content.formulas[start..];
            &tail[..tail.partition_point(|spot| spot.display.location < end(range))]
        };
        if !selected.iter().any(|&range| {
            range.length != 0 && (!edits(range).is_empty() || !formulas(range).is_empty())
        }) {
            return None;
        }
        let original = NSMutableAttributedString::new();
        for range in selected
            .into_iter()
            .filter(|r| r.length > 0 && end(*r) <= state.storage.length())
        {
            let fragment = NSMutableAttributedString::initWithAttributedString(
                NSMutableAttributedString::alloc(),
                &state.storage.attributedSubstringFromRange(range),
            );
            let mut edits = edits(range).iter().rev().peekable();
            let mut formulas = formulas(range).iter().rev().peekable();
            while edits.peek().is_some() || formulas.peek().is_some() {
                let use_math = formulas.peek().is_some_and(|spot| {
                    edits
                        .peek()
                        .is_none_or(|edit| spot.display.location > edit.display.location)
                });
                let mut buffer = [0; 4];
                let (display, source) = if use_math {
                    let spot = formulas.next().unwrap();
                    (spot.display, spot.formula.source.as_str())
                } else {
                    let edit = edits.next().unwrap();
                    (
                        edit.display,
                        edit.original
                            .as_ref()
                            .map_or("", |c| c.encode_utf8(&mut buffer)),
                    )
                };
                let start = range.location.max(display.location);
                let count = end(range).min(end(display)) - start;
                let at = NSRange::new(start - range.location, count);
                if use_math {
                    unsafe { fragment.removeAttribute_range(NSAttachmentAttributeName, at) };
                }
                fragment.replaceCharactersInRange_withString(at, &NSString::from_str(source));
            }
            if original.length() > 0 {
                original.replaceCharactersInRange_withString(
                    NSRange::new(original.length(), 0),
                    ns_string!("\n"),
                );
            }
            original.appendAttributedString(&fragment);
        }
        Some(original)
    }

    fn refresh_colors(&self) {
        let dark = self
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[
                unsafe { NSAppearanceNameAqua },
                unsafe { NSAppearanceNameDarkAqua },
            ]))
            .is_some_and(|n| &*n == unsafe { NSAppearanceNameDarkAqua });
        if self.ivars().dark.replace(Some(dark)) == Some(dark) {
            return;
        }
        let state = self.ivars();
        let handling_scroll = state.revealing.replace(true);
        let scroll = self.enclosingScrollView().map(|scroll| {
            let clip = scroll.contentView();
            let origin = clip.bounds().origin;
            (scroll, clip, origin)
        });
        self.setBackgroundColor(&gray(if dark { 0x1a } else { 0xff }));
        if let Some((scroll, _, _)) = &scroll {
            scroll.setBackgroundColor(&gray(if dark { 0x1a } else { 0xff }));
        }
        state.content.borrow().paint.apply(&state.storage, dark);
        self.refresh_marks();
        if let Some((scroll, clip, origin)) = scroll
            && clip.bounds().origin != origin
        {
            clip.scrollToPoint(origin);
            scroll.reflectScrolledClipView(&clip);
        }
        state.revealing.set(handling_scroll);
    }

    fn theme(&self) -> Theme {
        if self.ivars().dark.get() == Some(true) {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    fn refresh_marks(&self) {
        let state = self.ivars();
        let marks = state.prefs.get().marks(self.theme());
        let selection = mark_attributes(marks.select, marks.select_ink);
        unsafe { self.setSelectedTextAttributes(&selection) };
        if let Some(find) = state.find.borrow().as_ref() {
            state.marked.borrow_mut().clear();
            self.mark_matches(find);
        }
    }

    fn mark_visible(&self) {
        if let Ok(find) = self.ivars().find.try_borrow()
            && let Some(find) = find.as_ref()
        {
            self.mark_matches(find);
        }
    }

    fn mark_matches(&self, find: &Find) {
        let state = self.ivars();
        let Some(container) = (unsafe { self.textContainer() }) else {
            return;
        };
        let mut visible = self.visibleRect();
        let origin = self.textContainerOrigin();
        visible.origin.x -= origin.x;
        visible.origin.y -= origin.y;
        let shown = unsafe {
            let glyphs = state
                .manager
                .glyphRangeForBoundingRect_inTextContainer(visible, &container);
            state
                .manager
                .characterRangeForGlyphRange_actualGlyphRange(glyphs, std::ptr::null_mut())
        };
        let first = find.hits.partition_point(|hit| end(*hit) <= shown.location);
        let last = find.hits.partition_point(|hit| hit.location < end(shown));
        let Ok(mut marked) = state.marked.try_borrow_mut() else {
            return;
        };
        let theme = self.theme();
        let marks = state.prefs.get().marks(theme);
        let inactive = mark_attributes(marks.select, marks.select_ink);
        let active = mark_attributes(marks.accent, paper(theme));
        for (i, &range) in find.hits.iter().enumerate().take(last).skip(first) {
            if !marked.insert(i) {
                continue;
            }
            let attrs = if i == find.current {
                &active
            } else {
                &inactive
            };
            unsafe {
                state
                    .manager
                    .addTemporaryAttributes_forCharacterRange(attrs, range)
            };
        }
        self.setNeedsDisplayInRect(self.visibleRect());
    }

    fn outline_match(&self, dirty: NSRect) {
        let state = self.ivars();
        let theme = self.theme();
        if !state.prefs.get().marks(theme).outline_current {
            return;
        }
        let Some(range) = state
            .find
            .borrow()
            .as_ref()
            .and_then(|find| find.hits.get(find.current).copied())
        else {
            return;
        };
        let Some(container) = (unsafe { self.textContainer() }) else {
            return;
        };
        let manager = &state.manager;
        let glyphs = unsafe {
            manager.glyphRangeForCharacterRange_actualCharacterRange(range, std::ptr::null_mut())
        };
        let origin = self.textContainerOrigin();
        let mut at = glyphs.location;
        color(paper_ink(theme)).setStroke();
        while at < end(glyphs) {
            let mut line = NSRange::new(0, 0);
            unsafe { manager.lineFragmentRectForGlyphAtIndex_effectiveRange(at, &mut line) };
            let stop = end(line).min(end(glyphs));
            if stop <= at {
                break;
            }
            let mut rect = manager
                .boundingRectForGlyphRange_inTextContainer(NSRange::new(at, stop - at), &container);
            rect.origin.x += origin.x;
            rect.origin.y += origin.y;
            if NSIntersectsRect(rect, dirty) {
                let path = NSBezierPath::bezierPathWithRect(rect);
                path.setLineWidth(2.0);
                path.stroke();
            }
            at = stop;
        }
    }
}

fn line_baseline(storage: &NSTextStorage, index: usize) -> Option<i32> {
    if index >= storage.length() {
        return None;
    }
    unsafe {
        storage.attribute_atIndex_effectiveRange(
            ns_string!("GriffoBaseline"),
            index,
            std::ptr::null_mut(),
        )
    }?
    .downcast::<NSNumber>()
    .ok()
    .map(|n| n.intValue())
}

fn color(Rgb(r, g, b): Rgb) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        1.0,
    )
}

fn mark_attributes(
    background: Rgb,
    foreground: Rgb,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    NSDictionary::from_slices(
        &unsafe {
            [
                NSBackgroundColorAttributeName,
                NSForegroundColorAttributeName,
            ]
        },
        &[&*color(background), &*color(foreground)],
    )
}

fn end(range: NSRange) -> usize {
    range.location.saturating_add(range.length)
}

impl Paint {
    fn apply(&self, storage: &NSMutableAttributedString, dark: bool) {
        let mut colors = HashMap::new();
        storage.beginEditing();
        for &(range, fg, bg) in &self.ranges {
            let fg = colors
                .entry((fg, bg.is_none()))
                .or_insert_with(|| match fg {
                    Ink::Text(fg) => ink(fg, dark, bg.is_none()),
                    Ink::Code(token) => color(code_ink(
                        token,
                        if dark { Theme::Dark } else { Theme::Light },
                    )),
                    Ink::Muted => color(secondary(if dark { Theme::Dark } else { Theme::Light })),
                });
            unsafe {
                storage.addAttribute_value_range(NSForegroundColorAttributeName, fg, range);
            }
            if let Some(bg) = bg {
                let bg = colors
                    .entry((Ink::Text(Some(bg)), false))
                    .or_insert_with(|| ink(Some(bg), dark, false));
                unsafe {
                    storage.addAttribute_value_range(NSBackgroundColorAttributeName, bg, range);
                }
            }
        }
        storage.endEditing();
        let border = gray(if dark { 0x3d } else { 0xda });
        for block in &self.borders {
            block.setBorderColor(Some(&border));
        }
    }
}

fn extend_find(find: &mut Find, text: &NSString) {
    let length = text.length();
    find.extend(end, |query, offset| {
        if offset >= length {
            return None;
        }
        let hit = text.rangeOfString_options_range(
            query,
            NSStringCompareOptions::CaseInsensitiveSearch,
            NSRange::new(offset, length - offset),
        );
        (hit.location < length && hit.length > 0).then_some(hit)
    });
}

fn formula_find(find: &mut Find, text: &NSString, formulas: &[FormulaSpot]) {
    if formulas.is_empty() {
        extend_find(find, text);
        return;
    }
    let mut source = String::new();
    let mut previous = 0;
    for spot in formulas {
        source.push_str(
            &text
                .substringWithRange(NSRange::new(previous, spot.display.location - previous))
                .to_string(),
        );
        source.push_str(&spot.formula.source);
        previous = end(spot.display);
    }
    source.push_str(&text.substringFromIndex(previous).to_string());
    let source = NSString::from_str(&source);
    let locate = |offset, right| {
        let at = formulas.partition_point(|spot| spot.source.location < offset);
        match at.checked_sub(1).map(|at| &formulas[at]) {
            Some(spot) if offset < end(spot.source) => spot.display.location + usize::from(right),
            Some(spot) => end(spot.display) + offset - end(spot.source),
            None => offset,
        }
    };
    let length = source.length();
    find.extend(end, |query, offset| {
        let n = formulas.partition_point(|spot| end(spot.display) <= offset);
        let offset = n.checked_sub(1).map_or(offset, |n| {
            end(formulas[n].source) + offset - end(formulas[n].display)
        });
        if offset >= length {
            return None;
        }
        let hit = source.rangeOfString_options_range(
            query,
            NSStringCompareOptions::CaseInsensitiveSearch,
            NSRange::new(offset, length - offset),
        );
        (hit.location < length && hit.length > 0).then(|| {
            let start = locate(hit.location, false);
            NSRange::new(start, locate(end(hit), true) - start)
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_keeps_utf16_ranges_and_extends_across_an_append() {
        let mut find = Find::new(NSString::from_str("café"));
        extend_find(&mut find, &NSString::from_str("📄 CAFÉ caf"));
        assert_eq!(find.hits, vec![NSRange::new(3, 4)]);
        extend_find(&mut find, &NSString::from_str("📄 CAFÉ cafe\u{301}"));
        assert_eq!(find.hits, vec![NSRange::new(3, 4), NSRange::new(8, 5)]);
    }
}

impl FlowView {
    pub(crate) fn preferred_width(doc: &FlowDoc) -> f64 {
        if doc.code {
            return CODE_WIDTH;
        }
        column_width(doc) + 184.0
    }

    pub(crate) fn new(
        mtm: MainThreadMarker,
        scroll: &NSScrollView,
        doc: FlowDoc,
        prefs: Prefs,
    ) -> Self {
        let size = scroll.contentSize();
        let code = doc.code;
        let width = if code { MAX_WIDTH } else { column_width(&doc) };
        let fitted = fit_width(size.width, width, code);
        let storage = NSTextStorage::new();
        let manager = NSLayoutManager::new();
        manager.setAllowsNonContiguousLayout(true);
        storage.addLayoutManager(&manager);
        let container = NSTextContainer::initWithSize(
            NSTextContainer::alloc(),
            NSSize::new(fitted, MAX_HEIGHT),
        );
        container.setLineFragmentPadding(0.0);
        manager.addTextContainer(&container);
        let (attributed, content) = Layout::new(doc, mtm, fitted).styled(mtm, fitted);
        storage.setAttributedString(&attributed);
        let text: Retained<ReaderText> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<ReaderText>().set_ivars(TextState {
                    storage,
                    manager,
                    content: RefCell::new(content),
                    dark: Cell::new(None),
                    prefs: Cell::new(prefs),
                    find: RefCell::new(None),
                    marked: RefCell::default(),
                    pinned: Cell::new(None),
                    revealing: Cell::new(false),
                    scrolled: Cell::new(None),
                })),
                initWithFrame: NSRect::new(NSPoint::ZERO, size),
                textContainer: &*container,
            ]
        };
        text.ivars()
            .manager
            .setDelegate(Some(ProtocolObject::from_ref(&*text)));
        text.setEditable(false);
        text.setSelectable(true);
        text.setRichText(true);
        text.setAutomaticLinkDetectionEnabled(false);
        text.setHorizontallyResizable(false);
        text.setVerticallyResizable(true);
        text.setMaxSize(NSSize::new(MAX_WIDTH, MAX_HEIGHT));
        text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        text.setDrawsBackground(true);
        text.unregisterDraggedTypes();
        unsafe {
            text.setLinkTextAttributes(Some(&NSDictionary::new()));
        }
        scroll.setDocumentView(Some(&text));
        text.refresh_colors();
        let flow = Self {
            text,
            container,
            width,
            code,
        };
        flow.resize(size);
        flow
    }

    pub(crate) fn is_code(&self) -> bool {
        self.code
    }

    pub(crate) fn text(&self) -> &NSTextView {
        &self.text
    }

    pub(crate) fn append(&self, doc: FlowDoc) {
        if doc.blocks.is_empty() {
            return;
        }
        let mtm = self.text.mtm();
        let width = self.container.size().width;
        let (attributed, mut next) = Layout::new(doc, mtm, width).styled(mtm, width);
        let state = self.text.ivars();
        if let Some(dark) = state.dark.get() {
            next.paint.apply(&attributed, dark);
        }
        let start = state.storage.length();
        {
            let mut current = state.content.borrow_mut();
            for (anchor, offset) in next.anchors {
                current.anchors.entry(anchor).or_insert(start + offset);
            }
            for h in &mut next.headings {
                h.offset += start;
            }
            current.headings.append(&mut next.headings);
            for edit in &mut next.case_edits {
                edit.display.location += start;
            }
            current.case_edits.append(&mut next.case_edits);
            let added = current
                .formulas
                .last()
                .map_or(0, |spot| end(spot.source) - end(spot.display));
            for spot in &mut next.formulas {
                spot.display.location += start;
                spot.source.location += start + added;
            }
            current.formulas.append(&mut next.formulas);
            for (range, _, _) in &mut next.paint.ranges {
                range.location += start;
            }
            current.paint.ranges.append(&mut next.paint.ranges);
            current.paint.borders.append(&mut next.paint.borders);
        }
        let selection = self.text.selectedRanges();
        let clip = self.text.enclosingScrollView().map(|scroll| {
            let clip = scroll.contentView();
            let origin = clip.bounds().origin;
            (scroll, clip, origin)
        });
        state.storage.appendAttributedString(&attributed);
        if selection != self.text.selectedRanges() {
            self.text.setSelectedRanges(&selection);
        }
        if let Some((scroll, clip, origin)) = clip
            && clip.bounds().origin != origin
        {
            clip.scrollToPoint(origin);
            scroll.reflectScrolledClipView(&clip);
        }
        if let Some(find) = state.find.borrow_mut().as_mut() {
            formula_find(
                find,
                &state.storage.string(),
                &state.content.borrow().formulas,
            );
            self.text.mark_matches(find);
        }
    }

    pub(crate) fn resize(&self, viewport: NSSize) {
        let width = fit_width(viewport.width, self.width, self.code);
        let top = if self.code { CODE_TOP } else { TOP_INSET };
        let inset = NSSize::new((viewport.width - width).max(0.0) / 2.0, top);
        if self.text.textContainerInset() != inset {
            self.text.setTextContainerInset(inset);
        }
        self.text.setMinSize(NSSize::new(0.0, viewport.height));
        if self.container.size().width != width {
            let state = self.text.ivars();
            for spot in &state.content.borrow().formulas {
                spot.formula.cell.resize(width);
            }
            let len = state.storage.length();
            if !state.content.borrow().formulas.is_empty() {
                unsafe {
                    state
                        .manager
                        .invalidateLayoutForCharacterRange_actualCharacterRange(
                            NSRange::new(0, len),
                            std::ptr::null_mut(),
                        );
                }
            }
            self.container.setSize(NSSize::new(width, MAX_HEIGHT));
        }
    }

    pub(crate) fn heading_count(&self) -> usize {
        self.text.ivars().content.borrow().headings.len()
    }

    pub(crate) fn outline(&self) -> Vec<OutlineEntry> {
        let mut levels = Vec::new();
        let content = self.text.ivars().content.borrow();
        let mut headings = content.headings.iter().enumerate().collect::<Vec<_>>();
        if headings.iter().any(|(_, heading)| heading.order.is_some()) {
            headings.sort_unstable_by_key(|(index, heading)| (heading.order, *index));
        }
        headings
            .into_iter()
            .map(|(index, heading)| {
                while levels.last().is_some_and(|&level| level >= heading.level) {
                    levels.pop();
                }
                let depth = levels.len();
                levels.push(heading.level);
                OutlineEntry {
                    title: heading.title.clone(),
                    depth,
                    page: Some(index),
                }
            })
            .collect()
    }

    pub(crate) fn watch_scroll(&self, scrolled: fn(&NSView)) {
        self.text.ivars().scrolled.set(Some(scrolled));
        if let Some(scroll) = self.text.enclosingScrollView() {
            let clip = scroll.contentView();
            unsafe {
                NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                    &self.text,
                    sel!(clipDidScroll:),
                    Some(NSViewBoundsDidChangeNotification),
                    Some(&clip),
                );
            }
            clip.setPostsBoundsChangedNotifications(true);
        }
    }

    fn visible_offset(&self) -> usize {
        let origin = self.text.textContainerOrigin();
        let y = self.text.visibleRect().origin.y - origin.y + 24.0;
        if y <= 0.0 {
            return 0;
        }
        unsafe {
            self.text
                .ivars()
                .manager
                .characterIndexForPoint_inTextContainer_fractionOfDistanceBetweenInsertionPoints(
                    NSPoint::new(0.0, y),
                    &self.container,
                    std::ptr::null_mut(),
                )
        }
    }

    pub(crate) fn current_heading(&self) -> Option<usize> {
        let state = self.text.ivars();
        if let Some((index, y)) = state.pinned.get() {
            if self
                .text
                .enclosingScrollView()
                .is_some_and(|scroll| (scroll.contentView().bounds().origin.y - y).abs() < 1.0)
            {
                return Some(index);
            }
            state.pinned.set(None);
        }
        let offset = self.visible_offset();
        state
            .content
            .borrow()
            .headings
            .partition_point(|heading| heading.offset <= offset)
            .checked_sub(1)
    }

    pub(crate) fn reveal(&self, heading: usize) {
        let state = self.text.ivars();
        let offset = state
            .content
            .borrow()
            .headings
            .get(heading)
            .map(|h| h.offset);
        let (Some(offset), Some(scroll)) = (offset, self.text.enclosingScrollView()) else {
            return;
        };
        let glyphs = unsafe {
            state
                .manager
                .glyphRangeForCharacterRange_actualCharacterRange(
                    NSRange::new(offset, 1),
                    std::ptr::null_mut(),
                )
        };
        let line = state
            .manager
            .boundingRectForGlyphRange_inTextContainer(glyphs, &self.container);
        let clip = scroll.contentView();
        let mut bounds = clip.bounds();
        bounds.origin.y = self.text.textContainerOrigin().y + line.origin.y - 20.0;
        let target = clip.constrainBoundsRect(bounds).origin;
        state.revealing.set(true);
        clip.scrollToPoint(target);
        scroll.reflectScrolledClipView(&clip);
        state.pinned.set(Some((heading, clip.bounds().origin.y)));
        state.revealing.set(false);
    }

    pub(crate) fn start_find(&self, query: Option<&str>) {
        let state = self.text.ivars();
        if let Some(old) = state.find.borrow_mut().take() {
            let keys = unsafe {
                [
                    NSBackgroundColorAttributeName,
                    NSForegroundColorAttributeName,
                ]
            };
            for i in std::mem::take(&mut *state.marked.borrow_mut()) {
                let range = old.hits[i];
                for key in keys {
                    state
                        .manager
                        .removeTemporaryAttribute_forCharacterRange(key, range);
                }
            }
        }
        if let Some(query) = query.filter(|query| !query.trim().is_empty()) {
            let mut find = Find::new(NSString::from_str(query));
            formula_find(
                &mut find,
                &state.storage.string(),
                &state.content.borrow().formulas,
            );
            if !find.hits.is_empty() {
                find.start_at(self.visible_offset(), end);
            }
            let active = find.hits.get(find.current).copied();
            *state.find.borrow_mut() = Some(find);
            if let Some(range) = active {
                self.text.scrollRangeToVisible(range);
            }
            self.text.mark_visible();
        }
        self.text.setNeedsDisplayInRect(self.text.visibleRect());
    }

    pub(crate) fn step_find(&self, forward: bool) {
        let state = self.text.ivars();
        let range = {
            let mut active = state.find.borrow_mut();
            let Some(find) = active.as_mut().filter(|find| !find.hits.is_empty()) else {
                return;
            };
            let old = find.current;
            let Some(range) = find.step(forward) else {
                return;
            };
            let marks = state.prefs.get().marks(self.text.theme());
            unsafe {
                state.manager.addTemporaryAttributes_forCharacterRange(
                    &mark_attributes(marks.select, marks.select_ink),
                    find.hits[old],
                );
            }
            state.marked.borrow_mut().remove(&find.current);
            range
        };
        self.text.scrollRangeToVisible(range);
        self.text.mark_visible();
    }

    pub(crate) fn find_status(&self) -> String {
        match self.text.ivars().find.borrow().as_ref() {
            None => String::new(),
            Some(find) => find.status(),
        }
    }

    pub(crate) fn set_prefs(&self, prefs: Prefs) {
        if self.text.ivars().prefs.replace(prefs) != prefs {
            self.text.refresh_marks();
        }
    }

    #[allow(dead_code)]
    pub(crate) fn scroll_position(&self) -> f64 {
        let Some(scroll) = self.text.enclosingScrollView() else {
            return 0.0;
        };
        let visible = scroll.contentView().bounds();
        let distance = self.text.bounds().size.height - visible.size.height;
        if distance > 0.0 {
            (visible.origin.y / distance).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

fn column_width(doc: &FlowDoc) -> f64 {
    doc.width.map_or(576.0, |width| width * SCALE)
}

fn fit_width(viewport: f64, width: f64, code: bool) -> f64 {
    let sides = if code { CODE_SIDE * 2.0 } else { 48.0 };
    width.min((viewport - sides).max(40.0))
}

fn gray(value: u8) -> Retained<NSColor> {
    let v = f64::from(value) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(v, v, v, 1.0)
}

fn ink(color: Option<u32>, dark: bool, ensure_contrast: bool) -> Retained<NSColor> {
    let Some(color) = color else {
        return gray(if dark { 0xe6 } else { 0 });
    };
    let [_, r, g, b] = color.to_be_bytes();
    let map = |v| {
        if dark {
            (230.0 - 204.0 * f64::from(v) / 255.0) / 255.0
        } else {
            f64::from(v) / 255.0
        }
    };
    if dark && !(r == g && g == b) {
        let low = r.min(g).min(b);
        let high = r.max(g).max(b);
        let low_out = map(high);
        let high_out = map(low);
        let remap = |v| low_out + (high_out - low_out) * f64::from(v - low) / f64::from(high - low);
        let (r, g, b) = (remap(r), remap(g), remap(b));
        let brightness = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let lift = if ensure_contrast && brightness < 0.60 {
            (0.6 - brightness) / (1.0 - brightness)
        } else {
            0.0
        };
        let lift_channel = |v| v + (1.0 - v) * lift;
        return NSColor::colorWithSRGBRed_green_blue_alpha(
            lift_channel(r),
            lift_channel(g),
            lift_channel(b),
            1.0,
        );
    }
    NSColor::colorWithSRGBRed_green_blue_alpha(map(r), map(g), map(b), 1.0)
}

#[derive(Default)]
struct Layout {
    string: String,
    units: usize,
    headings: Vec<Heading>,
    anchors: HashMap<String, usize>,
    case_edits: Vec<CaseEdit>,
    has_small_caps: HashMap<FontKey, bool>,
    paragraphs: Vec<ParagraphRange>,
    runs: Vec<(NSRange, RunStyle, Option<Link>, Option<Image>)>,
    formulas: Vec<(NSRange, Math, crate::math::Drawing, f64)>,
    width: f64,
    tables: Vec<(usize, Vec<f64>, Option<TableWidth>)>,
    cells: Vec<TextCell>,
}

#[derive(Clone)]
struct ParagraphRange {
    range: NSRange,
    style: crate::document::flow::ParagraphStyle,
    marker: bool,
    hanging: usize,
    listing: bool,
    size: f64,
    cells: Vec<usize>,
}

struct TextCell {
    table: usize,
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
}

type FontKey = (
    Option<std::sync::Arc<str>>,
    u64,
    bool,
    bool,
    bool,
    bool,
    bool,
);

fn font_size(run: &RunStyle) -> f64 {
    run.size * SCALE * if run.script != 0 { 0.73 } else { 1.0 }
}

fn font_key(run: &RunStyle, size: f64) -> FontKey {
    (
        run.font.clone(),
        size.to_bits(),
        run.bold,
        run.semibold,
        run.italic,
        run.monospace,
        run.small_caps,
    )
}

impl Layout {
    fn new(doc: FlowDoc, mtm: MainThreadMarker, width: f64) -> Self {
        let mut layout = Self {
            width,
            ..Self::default()
        };
        layout.blocks(
            doc.blocks,
            &mut Vec::new(),
            &NSFontManager::sharedFontManager(mtm),
        );
        layout
    }

    fn blocks(&mut self, blocks: Vec<Block>, cells: &mut Vec<usize>, fonts: &NSFontManager) {
        for block in blocks {
            match block {
                Block::Paragraph(p) => self.paragraph(p, cells, fonts),
                Block::Table(t) => self.table(t, cells, fonts),
            }
        }
    }

    fn table(&mut self, table: Table, cells: &mut Vec<usize>, fonts: &NSFontManager) {
        let id = self.tables.len();
        self.tables
            .push((table.columns.max(1), table.grid, table.width));
        for cell in table.cells {
            let cell_id = self.cells.len();
            self.cells.push(TextCell {
                table: id,
                row: cell.row,
                column: cell.column,
                rows: cell.rows,
                columns: cell.columns,
            });
            cells.push(cell_id);
            if cell.blocks.is_empty() {
                self.paragraph(Paragraph::default(), cells, fonts);
            } else {
                self.blocks(cell.blocks, cells, fonts);
            }
            cells.pop();
        }
    }

    fn paragraph(&mut self, mut p: Paragraph, cells: &[usize], fonts: &NSFontManager) {
        let start = self.units;
        for anchor in p.anchors {
            self.anchors.entry(anchor).or_insert(start);
        }
        let mut first = RunStyle::default();
        if let Some(r) = p.runs.first() {
            first = r.style.clone();
        }
        if let Some(marker) = &p.marker {
            self.text_run(marker, first.clone(), None, fonts);
        }
        let text_start = self.string.len();
        let first_formula = self.formulas.len();
        let size = p
            .runs
            .iter()
            .map(|r| r.style.size)
            .fold(first.size, f64::max)
            * SCALE;
        for r in p.runs {
            match r.content {
                Inline::Text(text) => self.text_run(&text, r.style, r.link, fonts),
                Inline::Image(image) => {
                    let range = self.append("\u{fffc}");
                    self.runs.push((range, r.style, r.link, Some(image)));
                }
                Inline::Math(math) => {
                    let left = (p.style.left * SCALE).clamp(0.0, self.width * 0.65);
                    let right = (p.style.right * SCALE).clamp(0.0, self.width * 0.25);
                    let inset = left + right;
                    if let Some(drawing) = math.formula.draw(
                        formula::size(math.display),
                        formula::usable(self.width - inset),
                    ) {
                        let range = self.append("\u{fffc}");
                        self.formulas.push((range, math, drawing, inset));
                        self.runs.push((range, r.style, r.link, None));
                    } else {
                        if math.display {
                            p.style.align = Alignment::Left;
                        }
                        let style = Math::source_style(&r.style, math.display);
                        self.text_run(&math.source, style, r.link, fonts);
                    }
                }
            }
        }
        if let Some(contents) = p.contents {
            for entry in contents {
                self.headings.push(Heading {
                    title: entry.title,
                    level: entry.level,
                    offset: start,
                    order: Some(entry.order),
                });
            }
        } else if let Some(level) = p.heading {
            let text = &self.string[text_start..];
            let mut title = text.to_owned();
            if !self.formulas[first_formula..].is_empty() {
                let mut text = text.split('\u{fffc}');
                title = text.next().unwrap_or_default().to_owned();
                for ((_, math, _, _), after) in self.formulas[first_formula..].iter().zip(text) {
                    title.push_str(&math.source);
                    title.push_str(after);
                }
            }
            let title = title.trim();
            if !title.is_empty() {
                self.headings.push(Heading {
                    title: title.chars().take(512).collect(),
                    level,
                    offset: start,
                    order: None,
                });
            }
        }
        let end = self.append("\n");
        let listing = first.token.is_some();
        if p.continues {
            self.case_edits.push(CaseEdit {
                display: end,
                original: None,
            });
        }
        first.small_caps = false;
        first.all_caps = false;
        self.runs.push((end, first, None, None));
        for name in p.names {
            let before = self.string.get(text_start..text_start + name.offset);
            self.headings.push(Heading {
                title: name.title,
                level: name.level,
                offset: start + before.map_or(0, |text| text.encode_utf16().count()),
                order: None,
            });
        }
        let mut paragraph = ParagraphRange {
            range: NSRange::new(start, self.units - start),
            style: p.style,
            marker: p.marker.is_some_and(|m| m.ends_with('\t')),
            hanging: 0,
            listing,
            size,
            cells: cells.to_vec(),
        };
        if paragraph.listing {
            let mut at = start;
            for line in self.string[text_start..].split_inclusive('\n') {
                let hanging = if line.len() > MIN_HANGING_LINE {
                    hanging_columns(line)
                } else {
                    paragraph.hanging
                };
                if hanging != paragraph.hanging {
                    if at > paragraph.range.location {
                        let mut above = paragraph.clone();
                        above.range.length = at - above.range.location;
                        self.paragraphs.push(above);
                        paragraph.range = NSRange::new(at, self.units - at);
                    }
                    paragraph.hanging = hanging;
                }
                at += line.encode_utf16().count();
            }
        }
        self.paragraphs.push(paragraph);
    }

    fn text_run(
        &mut self,
        text: &str,
        mut style: RunStyle,
        link: Option<Link>,
        fonts: &NSFontManager,
    ) {
        if text.is_empty() {
            return;
        }
        if style.small_caps && !style.all_caps {
            let size = font_size(&style);
            if *self
                .has_small_caps
                .entry(font_key(&style, size))
                .or_insert_with(|| supports_small_caps(&native_font(fonts, &style, size)))
            {
                let range = self.append(text);
                self.runs.push((range, style, link, None));
                return;
            }
        } else if !style.all_caps {
            let range = self.append(text);
            self.runs.push((range, style, link, None));
            return;
        }

        let small = !style.all_caps;
        style.small_caps = false;
        style.all_caps = false;
        let mut segment = self.units;
        let mut previous_small = None;
        for ch in text.chars() {
            let upper = ch.to_uppercase();
            let change = !upper.clone().eq([ch]);
            let reduced = small && change;
            if let Some(was_small) = previous_small
                && was_small != reduced
                && self.units > segment
            {
                self.case_run(segment, was_small, &style, &link);
                segment = self.units;
            }
            previous_small = Some(reduced);
            let start = self.units;
            for glyph in upper {
                self.string.push(glyph);
                self.units += glyph.len_utf16();
            }
            if change {
                self.case_edits.push(CaseEdit {
                    display: NSRange::new(start, self.units - start),
                    original: Some(ch),
                });
            }
        }
        self.case_run(segment, previous_small.unwrap_or(false), &style, &link);
    }

    fn case_run(&mut self, start: usize, reduced: bool, style: &RunStyle, link: &Option<Link>) {
        let mut style = style.clone();
        if reduced {
            style.size *= 0.75;
        }
        self.runs.push((
            NSRange::new(start, self.units - start),
            style,
            link.clone(),
            None,
        ));
    }

    fn append(&mut self, text: &str) -> NSRange {
        let start = self.units;
        self.units += text.encode_utf16().count();
        self.string.push_str(text);
        NSRange::new(start, self.units - start)
    }

    fn styled(
        mut self,
        mtm: MainThreadMarker,
        width: f64,
    ) -> (Retained<NSMutableAttributedString>, TextContent) {
        let attributed = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(&self.string),
        );
        let paint = self.apply(mtm, &attributed, width);
        let mut added = 0;
        let formulas = self
            .formulas
            .drain(..)
            .map(|(display, math, drawing, inset)| {
                let source =
                    NSRange::new(display.location + added, math.source.encode_utf16().count());
                added += source.length - display.length;
                let (formula, attachment) = FormulaCell::new(mtm, math, drawing, inset);
                unsafe {
                    attributed.addAttribute_value_range(
                        NSAttachmentAttributeName,
                        &attachment,
                        display,
                    );
                }
                FormulaSpot {
                    display,
                    source,
                    formula,
                }
            })
            .collect();
        (
            attributed,
            TextContent {
                headings: self.headings,
                anchors: self.anchors,
                paint,
                case_edits: self.case_edits,
                formulas,
            },
        )
    }

    fn apply(&self, mtm: MainThreadMarker, text: &NSMutableAttributedString, width: f64) -> Paint {
        let mut paint = Paint::default();
        let tables: Vec<_> = self
            .tables
            .iter()
            .map(|(columns, _, preferred)| {
                let table = NSTextTable::new();
                table.setNumberOfColumns(*columns);
                table.setLayoutAlgorithm(NSTextTableLayoutAlgorithm::FixedLayoutAlgorithm);
                table.setCollapsesBorders(true);
                let (value, kind) = match preferred {
                    Some(TableWidth::Points(p)) if p * SCALE < width * 0.99 => {
                        (p * SCALE, NSTextBlockValueType::AbsoluteValueType)
                    }
                    Some(TableWidth::Fraction(f)) => (
                        (f * 100.0).min(99.0),
                        NSTextBlockValueType::PercentageValueType,
                    ),
                    _ => (99.0, NSTextBlockValueType::PercentageValueType),
                };
                table.setValue_type_forDimension(value, kind, NSTextBlockDimension::Width);
                table
            })
            .collect();
        let cells: Vec<Retained<NSTextTableBlock>> = self
            .cells
            .iter()
            .map(|c| {
                let block =
                    NSTextTableBlock::initWithTable_startingRow_rowSpan_startingColumn_columnSpan(
                        NSTextTableBlock::alloc(),
                        &tables[c.table],
                        c.row as isize,
                        c.rows as isize,
                        c.column as isize,
                        c.columns as isize,
                    );
                block.setWidth_type_forLayer(
                    3.0,
                    NSTextBlockValueType::AbsoluteValueType,
                    NSTextBlockLayer::Padding,
                );
                block.setWidth_type_forLayer(
                    0.5,
                    NSTextBlockValueType::AbsoluteValueType,
                    NSTextBlockLayer::Border,
                );
                let (_, grid, _) = &self.tables[c.table];
                let total: f64 = grid.iter().sum();
                if let Some(span) = grid
                    .get(c.column..c.column + c.columns)
                    .filter(|_| total > 0.0)
                {
                    let portion: f64 = span.iter().sum();
                    if portion > 0.0 {
                        block.setValue_type_forDimension(
                            100.0 * portion / total,
                            NSTextBlockValueType::PercentageValueType,
                            NSTextBlockDimension::Width,
                        );
                    }
                }
                block
            })
            .collect();
        let mut fonts: HashMap<FontKey, Retained<NSFont>> = HashMap::new();
        let manager = NSFontManager::sharedFontManager(mtm);
        let mut images = HashMap::new();
        text.beginEditing();
        for (range, r, link, image) in &self.runs {
            autoreleasepool(|_| {
                let size = font_size(r);
                let font = fonts.entry(font_key(r, size)).or_insert_with(|| {
                    let font = native_font(&manager, r, size);
                    if r.small_caps {
                        small_caps(&font, size).unwrap_or(font)
                    } else {
                        font
                    }
                });
                unsafe {
                    text.addAttribute_value_range(NSFontAttributeName, font, *range);
                    if r.underline || link.is_some() {
                        text.addAttribute_value_range(
                            NSUnderlineStyleAttributeName,
                            &NSNumber::new_i32(1),
                            *range,
                        );
                    }
                    if r.strike {
                        text.addAttribute_value_range(
                            NSStrikethroughStyleAttributeName,
                            &NSNumber::new_i32(1),
                            *range,
                        );
                    }
                    if r.script != 0 {
                        let baseline = f64::from(r.script) * r.size * SCALE * 0.28;
                        text.addAttribute_value_range(
                            NSBaselineOffsetAttributeName,
                            &NSNumber::new_f64(baseline),
                            *range,
                        );
                    }
                    if r.tracking != 0.0 {
                        text.addAttribute_value_range(
                            NSKernAttributeName,
                            &NSNumber::new_f64(r.tracking * SCALE),
                            *range,
                        );
                    }
                    match link {
                        Some(Link::Anchor(anchor)) => text.addAttribute_value_range(
                            NSLinkAttributeName,
                            &NSString::from_str(anchor),
                            *range,
                        ),
                        Some(Link::External(target)) => text.addAttribute_value_range(
                            NSToolTipAttributeName,
                            &NSString::from_str(target),
                            *range,
                        ),
                        None => {}
                    }
                    if let Some(image) = image {
                        let key = (
                            image.data.key(),
                            image.width.to_bits(),
                            image.height.to_bits(),
                        );
                        let attachment = images
                            .entry(key)
                            .or_insert_with(|| make_attachment(mtm, image, width));
                        if let Some(attachment) = attachment {
                            text.addAttribute_value_range(
                                NSAttachmentAttributeName,
                                attachment,
                                *range,
                            );
                        }
                    }
                }
            });
            let ink = if r.muted {
                Ink::Muted
            } else {
                r.token.map_or(Ink::Text(r.color), Ink::Code)
            };
            if let Some((last, fg, bg)) = paint.ranges.last_mut()
                && *fg == ink
                && *bg == r.background
                && last.location + last.length == range.location
            {
                last.length += range.length;
                continue;
            }
            paint.ranges.push((*range, ink, r.background));
        }
        for p in &self.paragraphs {
            autoreleasepool(|_| {
                let style = NSMutableParagraphStyle::new();
                let s = &p.style;
                style.setAlignment(match s.align {
                    Alignment::Left => NSTextAlignment::Left,
                    Alignment::Center => NSTextAlignment::Center,
                    Alignment::Right => NSTextAlignment::Right,
                    Alignment::Justified => NSTextAlignment::Justified,
                });
                let left = (s.left * SCALE).clamp(0.0, width * 0.65);
                let right = (s.right * SCALE).clamp(0.0, width * 0.25);
                style.setHeadIndent(left);
                style.setTailIndent(-right);
                style.setFirstLineHeadIndent(((s.left + s.first) * SCALE).clamp(0.0, width * 0.65));
                style.setParagraphSpacingBefore(s.before * SCALE);
                style.setParagraphSpacing(s.after * SCALE);
                if let Some(height) = s.line_height {
                    style.setMinimumLineHeight(height * SCALE);
                    if s.exact_line_height {
                        style.setMaximumLineHeight(height * SCALE);
                    }
                }
                if let Some(multiple) = s.line_multiple {
                    style.setLineHeightMultiple(multiple);
                }
                if p.marker && left > 0.0 {
                    let tab = unsafe {
                        NSTextTab::initWithTextAlignment_location_options(
                            NSTextTab::alloc(),
                            NSTextAlignment::Left,
                            left,
                            &NSDictionary::new(),
                        )
                    };
                    style.setTabStops(Some(&NSArray::from_slice(&[&*tab])));
                }
                if p.listing {
                    let advance = CODE_ADVANCE * p.size;
                    style.setDefaultTabInterval(TAB as f64 * advance);
                    style.setTabStops(Some(&NSArray::new()));
                    style.setHeadIndent((p.hanging as f64 * advance).min(width * 0.65));
                }
                if let Some(height) = s.line_height.filter(|_| s.centered_lines) {
                    let font = code_font(p.size)
                        .filter(|_| p.listing)
                        .unwrap_or_else(|| NSFont::systemFontOfSize(p.size));
                    let (above, below) = (font.ascender(), -font.descender());
                    let top = ((height * SCALE - above - below) / 2.0 + above).round() as i32;
                    unsafe {
                        text.addAttribute_value_range(
                            ns_string!("GriffoBaseline"),
                            &NSNumber::new_i32(if p.listing { -top } else { top }),
                            p.range,
                        );
                    }
                }
                if !p.cells.is_empty() {
                    let blocks: Vec<&NSTextBlock> = p.cells.iter().map(|&i| &**cells[i]).collect();
                    style.setTextBlocks(&NSArray::from_slice(&blocks));
                }
                unsafe {
                    text.addAttribute_value_range(NSParagraphStyleAttributeName, &style, p.range);
                }
            });
        }
        text.endEditing();
        paint.borders = cells;
        paint
    }
}

fn native_font(manager: &NSFontManager, run: &RunStyle, size: f64) -> Retained<NSFont> {
    let mut traits = NSFontTraitMask::empty();
    if run.bold {
        traits |= NSFontTraitMask::BoldFontMask;
    }
    if run.italic {
        traits |= NSFontTraitMask::ItalicFontMask;
    }
    if let Some(font) = &run.font {
        let fallback = match font.as_ref() {
            "Cambria" => "Times New Roman",
            "Calibri" => "Arial",
            "Aptos" => "Helvetica Neue",
            name => name,
        };
        let find = |name| {
            let family = NSString::from_str(name);
            manager
                .fontWithFamily_traits_weight_size(
                    &family,
                    traits,
                    if run.bold { 9 } else { 5 },
                    size,
                )
                .or_else(|| {
                    NSFont::fontWithName_size(&family, size).map(|font| {
                        if traits.is_empty() {
                            font
                        } else {
                            manager.convertFont_toHaveTrait(&font, traits)
                        }
                    })
                })
        };
        if let Some(font) = find(font).or_else(|| {
            (fallback != font.as_ref())
                .then(|| find(fallback))
                .flatten()
        }) {
            return font;
        }
    }
    let font = if run.monospace {
        code_font(size).unwrap_or_else(|| NSFont::monospacedSystemFontOfSize_weight(size, 0.0))
    } else if run.semibold {
        NSFont::systemFontOfSize_weight(size, 0.3)
    } else if run.bold {
        NSFont::boldSystemFontOfSize(size)
    } else {
        NSFont::systemFontOfSize(size)
    };
    if run.italic {
        manager.convertFont_toHaveTrait(&font, NSFontTraitMask::ItalicFontMask)
    } else {
        font
    }
}

fn code_font(size: f64) -> Option<Retained<NSFont>> {
    thread_local! {
        static DESCRIPTOR: Option<Retained<NSFontDescriptor>> = unsafe {
            Retained::from_raw(CTFontManagerCreateFontDescriptorFromData(
                &NSData::with_bytes(&crate::fonts::code()),
            ))
        };
    }
    DESCRIPTOR.with(|descriptor| NSFont::fontWithDescriptor_size(descriptor.as_ref()?, size))
}

type FontFeature = NSDictionary<NSString, AnyObject>;

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerCreateFontDescriptorFromData(data: &NSData) -> *mut NSFontDescriptor;
    fn CTFontCopyFeatures(font: &NSFont) -> *mut NSArray<FontFeature>;
    static kCTFontFeatureTypeIdentifierKey: &'static NSString;
    static kCTFontFeatureTypeSelectorsKey: &'static NSString;
    static kCTFontFeatureSelectorIdentifierKey: &'static NSString;
}

fn supports_small_caps(font: &NSFont) -> bool {
    unsafe {
        Retained::from_raw(CTFontCopyFeatures(font)).is_some_and(|features| {
            (0..features.count()).any(|i| {
                let feature = features.objectAtIndex(i);
                feature
                    .objectForKey(kCTFontFeatureTypeIdentifierKey)
                    .and_then(|n| n.downcast::<NSNumber>().ok())
                    .is_some_and(|id| id.intValue() == 37)
                    && feature
                        .objectForKey(kCTFontFeatureTypeSelectorsKey)
                        .and_then(|list| list.downcast::<NSArray>().ok())
                        .is_some_and(|list| {
                            (0..list.count()).any(|i| {
                                let value = list.objectAtIndex(i);
                                value
                                    .downcast_ref::<NSDictionary>()
                                    .and_then(|s| {
                                        s.objectForKey(kCTFontFeatureSelectorIdentifierKey)
                                    })
                                    .and_then(|id| id.downcast::<NSNumber>().ok())
                                    .is_some_and(|id| id.intValue() == 1)
                            })
                        })
            })
        })
    }
}

fn small_caps(font: &NSFont, size: f64) -> Option<Retained<NSFont>> {
    let feature = unsafe {
        NSDictionary::from_slices(
            &[
                NSFontFeatureTypeIdentifierKey,
                NSFontFeatureSelectorIdentifierKey,
            ],
            &[&*NSNumber::new_i32(37), &*NSNumber::new_i32(1)],
        )
    };
    let features = NSArray::from_slice(&[&*feature]);
    let attrs: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&[unsafe { NSFontFeatureSettingsAttribute }], &[&features]);
    let descriptor = unsafe {
        font.fontDescriptor()
            .fontDescriptorByAddingAttributes(&attrs)
    };
    NSFont::fontWithDescriptor_size(&descriptor, size)
}

fn make_attachment(
    mtm: MainThreadMarker,
    image: &Image,
    width: f64,
) -> Option<Retained<NSTextAttachment>> {
    let scale = (width / image.width.max(1.0))
        .min(1200.0 / image.height.max(1.0))
        .min(SCALE);
    let size = NSSize::new(image.width * scale, image.height * scale);
    let attachment = NSTextAttachment::new();
    if let crate::document::flow::Picture::Memory(data) = &image.data {
        let native = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(data))?;
        native.setSize(size);
        let cell =
            NSTextAttachmentCell::initImageCell(NSTextAttachmentCell::alloc(mtm), Some(&native));
        attachment.setAttachmentCell(Some(objc2::runtime::ProtocolObject::from_ref(&*cell)));
    } else {
        let cell = PictureCell::new(mtm, image.data.clone(), size);
        attachment.setAttachmentCell(Some(objc2::runtime::ProtocolObject::from_ref(&*cell)));
    }
    Some(attachment)
}
