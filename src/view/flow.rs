use std::{
    cell::{Cell, Ref, RefCell},
    collections::HashMap,
    path::PathBuf,
};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAttachmentAttributeName, NSAutoresizingMaskOptions, NSBackgroundColorAttributeName,
    NSBaselineOffsetAttributeName, NSColor, NSDragOperation, NSDraggingDestination, NSDraggingInfo,
    NSFont, NSFontAttributeName, NSFontFeatureSelectorIdentifierKey,
    NSFontFeatureSettingsAttribute, NSFontFeatureTypeIdentifierKey, NSFontManager, NSFontTraitMask,
    NSForegroundColorAttributeName, NSImage, NSKernAttributeName, NSLayoutManager,
    NSLinkAttributeName, NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSPasteboard,
    NSPasteboardTypeFileURL, NSScrollView, NSStrikethroughStyleAttributeName, NSTextAlignment,
    NSTextAttachment, NSTextAttachmentCell, NSTextBlock, NSTextBlockDimension, NSTextBlockLayer,
    NSTextBlockValueType, NSTextContainer, NSTextStorage, NSTextTab, NSTextTable, NSTextTableBlock,
    NSTextTableLayoutAlgorithm, NSTextView, NSToolTipAttributeName, NSUnderlineStyleAttributeName,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSMutableAttributedString, NSNumber, NSPoint, NSRange, NSRect,
    NSSize, NSString, NSURL, ns_string,
};

use crate::document::flow::{
    Alignment, Block, FlowDoc, Image, Inline, Link, Paragraph, RunStyle, Table, TableWidth,
};

const SCALE: f64 = 4.0 / 3.0;
const MAX_HEIGHT: f64 = 100_000_000.0;
const TOP_INSET: f64 = 70.0;

#[derive(Clone)]
pub(crate) struct FlowView {
    text: Retained<ReaderText>,
    container: Retained<NSTextContainer>,
    width: f64,
}

#[allow(dead_code)]
pub(crate) struct Heading {
    pub title: String,
    pub level: u8,
    pub offset: usize,
}

struct TextState {
    storage: Retained<NSTextStorage>,
    content: RefCell<TextContent>,
    dark: Cell<Option<bool>>,
    open: fn(PathBuf),
}

struct TextContent {
    headings: Vec<Heading>,
    anchors: HashMap<String, usize>,
    paint: Paint,
    case_edits: Vec<CaseEdit>,
}

struct CaseEdit {
    display: NSRange,
    original: char,
}

#[derive(Default)]
struct Paint {
    ranges: Vec<(NSRange, Option<u32>, Option<u32>)>,
    borders: Vec<Retained<NSTextTableBlock>>,
}

define_class!(
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GriffoFlowText"]
    #[ivars = TextState]
    struct ReaderText;

    unsafe impl NSObjectProtocol for ReaderText {}

    unsafe impl NSDraggingDestination for ReaderText {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if drop_path(sender).is_some() { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drop(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            if let Some(path) = drop_path(sender) {
                (self.ivars().open)(path);
                true
            } else {
                false
            }
        }
    }

    impl ReaderText {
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
    }
);

impl ReaderText {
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
        if content.case_edits.is_empty() {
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
        if !selected
            .iter()
            .any(|&range| range.length != 0 && !edits(range).is_empty())
        {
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
            for edit in edits(range).iter().rev() {
                let start = range.location.max(edit.display.location);
                let count = end(range).min(end(edit.display)) - start;
                fragment.replaceCharactersInRange_withString(
                    NSRange::new(start - range.location, count),
                    &NSString::from_str(edit.original.encode_utf8(&mut [0; 4])),
                );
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
        self.setBackgroundColor(&gray(if dark { 0x1a } else { 0xff }));
        if let Some(scroll) = self.enclosingScrollView() {
            scroll.setBackgroundColor(&gray(if dark { 0x1a } else { 0xff }));
        }
        let state = self.ivars();
        state.content.borrow().paint.apply(&state.storage, dark);
    }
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
                .or_insert_with(|| ink(fg, dark, bg.is_none()));
            unsafe {
                storage.addAttribute_value_range(NSForegroundColorAttributeName, fg, range);
            }
            if let Some(bg) = bg {
                let bg = colors
                    .entry((Some(bg), false))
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

impl FlowView {
    pub(crate) fn preferred_width(doc: &FlowDoc) -> f64 {
        column_width(doc) + 184.0
    }

    pub(crate) fn new(
        mtm: MainThreadMarker,
        scroll: &NSScrollView,
        doc: FlowDoc,
        open: fn(PathBuf),
    ) -> Self {
        let size = scroll.contentSize();
        let width = column_width(&doc);
        let storage = NSTextStorage::new();
        let manager = NSLayoutManager::new();
        manager.setAllowsNonContiguousLayout(true);
        storage.addLayoutManager(&manager);
        let container = NSTextContainer::initWithSize(
            NSTextContainer::alloc(),
            NSSize::new(fit_width(size.width, width), MAX_HEIGHT),
        );
        container.setLineFragmentPadding(0.0);
        manager.addTextContainer(&container);
        let (attributed, content) = Layout::new(doc, mtm).styled(mtm, fit_width(size.width, width));
        storage.setAttributedString(&attributed);
        let text: Retained<ReaderText> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<ReaderText>().set_ivars(TextState {
                    storage,
                    content: RefCell::new(content),
                    dark: Cell::new(None),
                    open,
                })),
                initWithFrame: NSRect::new(NSPoint::ZERO, size),
                textContainer: &*container,
            ]
        };
        text.setEditable(false);
        text.setSelectable(true);
        text.setRichText(true);
        text.setAutomaticLinkDetectionEnabled(false);
        text.setHorizontallyResizable(false);
        text.setVerticallyResizable(true);
        text.setMaxSize(NSSize::new(16_384.0, MAX_HEIGHT));
        text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        text.setDrawsBackground(true);
        text.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]));
        unsafe {
            text.setLinkTextAttributes(Some(&NSDictionary::new()));
        }
        scroll.setDocumentView(Some(&text));
        text.refresh_colors();
        let flow = Self {
            text,
            container,
            width,
        };
        flow.resize(size);
        flow
    }

    pub(crate) fn text(&self) -> &NSTextView {
        &self.text
    }

    pub(crate) fn append(&self, doc: FlowDoc) {
        if doc.blocks.is_empty() {
            return;
        }
        let mtm = self.text.mtm();
        let (attributed, mut next) = Layout::new(doc, mtm).styled(mtm, self.container.size().width);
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
    }

    pub(crate) fn resize(&self, viewport: NSSize) {
        let width = fit_width(viewport.width, self.width);
        let inset = NSSize::new((viewport.width - width).max(0.0) / 2.0, TOP_INSET);
        if self.text.textContainerInset() != inset {
            self.text.setTextContainerInset(inset);
        }
        self.text.setMinSize(NSSize::new(0.0, viewport.height));
        if self.container.size().width != width {
            self.container.setSize(NSSize::new(width, MAX_HEIGHT));
        }
    }

    #[allow(dead_code)]
    pub(crate) fn headings(&self) -> Ref<'_, [Heading]> {
        Ref::map(self.text.ivars().content.borrow(), |content| {
            content.headings.as_slice()
        })
    }

    #[allow(dead_code)]
    pub(crate) fn reveal(&self, heading: usize) {
        if let Some(h) = self.headings().get(heading) {
            self.text.scrollRangeToVisible(NSRange::new(h.offset, 0));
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

fn fit_width(viewport: f64, width: f64) -> f64 {
    width.min((viewport - 48.0).max(40.0))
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
    tables: Vec<(usize, Vec<f64>, Option<TableWidth>)>,
    cells: Vec<TextCell>,
}

struct ParagraphRange {
    range: NSRange,
    style: crate::document::flow::ParagraphStyle,
    marker: bool,
    cells: Vec<usize>,
}

struct TextCell {
    table: usize,
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
}

type FontKey = (Option<std::sync::Arc<str>>, u64, bool, bool, bool, bool);

fn font_size(run: &RunStyle) -> f64 {
    run.size * SCALE * if run.script != 0 { 0.73 } else { 1.0 }
}

fn font_key(run: &RunStyle, size: f64) -> FontKey {
    (
        run.font.clone(),
        size.to_bits(),
        run.bold,
        run.italic,
        run.monospace,
        run.small_caps,
    )
}

impl Layout {
    fn new(doc: FlowDoc, mtm: MainThreadMarker) -> Self {
        let mut layout = Self::default();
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

    fn paragraph(&mut self, p: Paragraph, cells: &[usize], fonts: &NSFontManager) {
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
        for r in p.runs {
            match r.content {
                Inline::Text(text) => self.text_run(&text, r.style, r.link, fonts),
                Inline::Image(image) => {
                    let range = self.append("\u{fffc}");
                    self.runs.push((range, r.style, r.link, Some(image)));
                }
            }
        }
        if let Some(level) = p.heading {
            let title = self.string[text_start..].trim();
            if !title.is_empty() {
                self.headings.push(Heading {
                    title: title.chars().take(512).collect(),
                    level,
                    offset: start,
                });
            }
        }
        let end = self.append("\n");
        first.small_caps = false;
        first.all_caps = false;
        self.runs.push((end, first, None, None));
        self.paragraphs.push(ParagraphRange {
            range: NSRange::new(start, self.units - start),
            style: p.style,
            marker: p.marker.is_some_and(|m| m.ends_with('\t')),
            cells: cells.to_vec(),
        });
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
                    original: ch,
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
        self,
        mtm: MainThreadMarker,
        width: f64,
    ) -> (Retained<NSMutableAttributedString>, TextContent) {
        let attributed = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(&self.string),
        );
        let paint = self.apply(mtm, &attributed, width);
        (
            attributed,
            TextContent {
                headings: self.headings,
                anchors: self.anchors,
                paint,
                case_edits: self.case_edits,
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
                            image.data.as_ptr(),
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
            if let Some((last, fg, bg)) = paint.ranges.last_mut()
                && *fg == r.color
                && *bg == r.background
                && last.location + last.length == range.location
            {
                last.length += range.length;
                continue;
            }
            paint.ranges.push((*range, r.color, r.background));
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
        NSFont::monospacedSystemFontOfSize_weight(size, 0.0)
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

type FontFeature = NSDictionary<NSString, AnyObject>;

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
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

fn drop_path(sender: &ProtocolObject<dyn NSDraggingInfo>) -> Option<PathBuf> {
    let value = sender
        .draggingPasteboard()
        .stringForType(unsafe { NSPasteboardTypeFileURL })?;
    NSURL::URLWithString(&value)
        .filter(|url| url.isFileURL())?
        .path()
        .map(|path| PathBuf::from(path.to_string()))
}

fn make_attachment(
    mtm: MainThreadMarker,
    image: &Image,
    width: f64,
) -> Option<Retained<NSTextAttachment>> {
    let ns_image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&image.data))?;
    let scale = (width / image.width.max(1.0))
        .min(1200.0 / image.height.max(1.0))
        .min(SCALE);
    ns_image.setSize(NSSize::new(image.width * scale, image.height * scale));
    let cell =
        NSTextAttachmentCell::initImageCell(NSTextAttachmentCell::alloc(mtm), Some(&ns_image));
    let attachment = NSTextAttachment::new();
    attachment.setAttachmentCell(Some(objc2::runtime::ProtocolObject::from_ref(&*cell)));
    Some(attachment)
}
