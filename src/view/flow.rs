use std::{cell::Cell, collections::HashMap, path::PathBuf};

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
    NSLinkAttributeName, NSMutableParagraphStyle, NSParagraphStyleAttributeName,
    NSPasteboardTypeFileURL, NSScrollView, NSStrikethroughStyleAttributeName, NSTextAlignment,
    NSTextAttachment, NSTextAttachmentCell, NSTextBlock, NSTextBlockDimension, NSTextBlockLayer,
    NSTextBlockValueType, NSTextContainer, NSTextStorage, NSTextTab, NSTextTable, NSTextTableBlock,
    NSTextTableLayoutAlgorithm, NSTextView, NSToolTipAttributeName, NSUnderlineStyleAttributeName,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSMutableAttributedString, NSNumber, NSPoint, NSRange, NSRect,
    NSSize, NSString, NSURL,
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
    headings: Vec<Heading>,
    anchors: HashMap<String, usize>,
    paint: Paint,
    dark: Cell<Option<bool>>,
    open: fn(PathBuf),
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
                && let Some(&offset) = self.ivars().anchors.get(&anchor.to_string()) {
                    self.scrollRangeToVisible(NSRange::new(offset, 0));
                }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { let _: () = objc2::msg_send![super(self), viewDidChangeEffectiveAppearance]; }
            self.refresh_colors();
        }
    }
);

impl ReaderText {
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
        let mut colors = HashMap::new();
        state.storage.beginEditing();
        for &(range, fg, bg) in &state.paint.ranges {
            let fg = colors
                .entry((fg, bg.is_none()))
                .or_insert_with(|| ink(fg, dark, bg.is_none()));
            unsafe {
                state
                    .storage
                    .addAttribute_value_range(NSForegroundColorAttributeName, fg, range);
            }
            if let Some(bg) = bg {
                let bg = colors
                    .entry((Some(bg), false))
                    .or_insert_with(|| ink(Some(bg), dark, false));
                unsafe {
                    state.storage.addAttribute_value_range(
                        NSBackgroundColorAttributeName,
                        bg,
                        range,
                    );
                }
            }
        }
        state.storage.endEditing();
        let border = gray(if dark { 0x3d } else { 0xda });
        for block in &state.paint.borders {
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
        let layout = Layout::new(doc);
        let attributed = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(&layout.string),
        );
        let paint = layout.apply(mtm, &attributed, fit_width(size.width, width));
        storage.setAttributedString(&attributed);
        let text: Retained<ReaderText> = unsafe {
            objc2::msg_send![
                super(mtm.alloc::<ReaderText>().set_ivars(TextState {
                    storage,
                    headings: layout.headings,
                    anchors: layout.anchors,
                    paint,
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
    pub(crate) fn headings(&self) -> &[Heading] {
        &self.text.ivars().headings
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

impl Layout {
    fn new(doc: FlowDoc) -> Self {
        let mut layout = Self::default();
        layout.blocks(doc.blocks, &mut Vec::new());
        layout
    }

    fn blocks(&mut self, blocks: Vec<Block>, cells: &mut Vec<usize>) {
        for block in blocks {
            match block {
                Block::Paragraph(p) => self.paragraph(p, cells),
                Block::Table(t) => self.table(t, cells),
            }
        }
    }

    fn table(&mut self, table: Table, cells: &mut Vec<usize>) {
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
                self.paragraph(Paragraph::default(), cells);
            } else {
                self.blocks(cell.blocks, cells);
            }
            cells.pop();
        }
    }

    fn paragraph(&mut self, p: Paragraph, cells: &[usize]) {
        let start = self.units;
        for anchor in p.anchors {
            self.anchors.entry(anchor).or_insert(start);
        }
        let mut first = RunStyle::default();
        if let Some(r) = p.runs.first() {
            first = r.style.clone();
        }
        if let Some(marker) = &p.marker {
            let range = self.append(marker);
            self.runs.push((range, first.clone(), None, None));
        }
        let text_start = self.string.len();
        for r in p.runs {
            let (range, image) = match r.content {
                Inline::Text(text) => (self.append(&text), None),
                Inline::Image(image) => (self.append("\u{fffc}"), Some(image)),
            };
            if range.length > 0 {
                self.runs.push((range, r.style, r.link, image));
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
        self.runs.push((end, first, None, None));
        self.paragraphs.push(ParagraphRange {
            range: NSRange::new(start, self.units - start),
            style: p.style,
            marker: p.marker.is_some_and(|m| m.ends_with('\t')),
            cells: cells.to_vec(),
        });
    }

    fn append(&mut self, text: &str) -> NSRange {
        let start = self.units;
        self.units += text.encode_utf16().count();
        self.string.push_str(text);
        NSRange::new(start, self.units - start)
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
                if let Some(preferred) = preferred {
                    let (value, kind) = match preferred {
                        TableWidth::Points(p) => (
                            (p * SCALE).min(width),
                            NSTextBlockValueType::AbsoluteValueType,
                        ),
                        TableWidth::Fraction(f) => {
                            (f * 100.0, NSTextBlockValueType::PercentageValueType)
                        }
                    };
                    table.setValue_type_forDimension(value, kind, NSTextBlockDimension::Width);
                }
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
                let size = r.size * SCALE * if r.script != 0 { 0.73 } else { 1.0 };
                let font = fonts
                    .entry((
                        r.font.clone(),
                        size.to_bits(),
                        r.bold,
                        r.italic,
                        r.monospace,
                        r.small_caps,
                    ))
                    .or_insert_with(|| {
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
