use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::{CStr, CString, c_void},
    mem::MaybeUninit,
    ptr,
};

use gdk4_sys as gdk;
use gtk4_sys as gtk;
use pango_sys as pango;

use crate::{
    colors::{self, Marks, Rgb},
    document::{
        OutlineEntry, Theme,
        flow::{
            Alignment, Block, FlowDoc, Format, Inline, Math, Paragraph, Picture, RunStyle, Token,
        },
    },
    find::FlowFind,
};

use super::{Shell, code, connect, css, formula, marks, theme};

type TextRange = (usize, usize);

pub(super) struct Flow {
    pub scroll: *mut gtk::GtkWidget,
    pub view: *mut gtk::GtkTextView,
    buffer: *mut gtk::GtkTextBuffer,
    tags: RefCell<HashMap<Style, *mut gtk::GtkTextTag>>,
    headings: RefCell<Vec<OutlineEntry>>,
    parts: RefCell<VecDeque<Block>>,
    find: RefCell<Option<FlowFind<CString, TextRange>>>,
    found: *mut gtk::GtkTextTag,
    current: *mut gtk::GtkTextTag,
    monitor: *mut gtk::GtkWidget,
    paragraphs: RefCell<HashMap<[i32; 7], *mut gtk::GtkTextTag>>,
    idle: Cell<u32>,
    paper: Cell<f64>,
    width: Cell<i32>,
    code: Cell<bool>,
    code_continues: Cell<bool>,
    code_lines: RefCell<HashMap<i32, *mut gtk::GtkTextTag>>,
    formulas: RefCell<Vec<formula::Item>>,
    hidden: *mut gtk::GtkTextTag,
}

/// Document lengths are points, 72 to an inch. The window has 96 pixels to an inch.
const PX: f64 = 96. / 72.;

#[derive(PartialEq, Eq, Hash)]
struct Style {
    font: Option<std::sync::Arc<str>>,
    size: i32,
    flags: u8,
    script: i8,
    color: Option<u32>,
    background: Option<u32>,
    token: Option<Token>,
}

impl Style {
    fn new(run: &RunStyle) -> Self {
        Self {
            font: run.font.clone(),
            size: (run.size.clamp(3., 160.) * 100.).round() as i32,
            flags: u8::from(run.bold)
                | (u8::from(run.italic) << 1)
                | (u8::from(run.underline) << 2)
                | (u8::from(run.strike) << 3)
                | (u8::from(run.monospace) << 4)
                | (u8::from(run.small_caps) << 5)
                | (u8::from(run.muted) << 6)
                | (u8::from(run.semibold) << 7),
            script: run.script,
            color: run.color,
            background: run.background,
            token: run.token,
        }
    }
}

impl Flow {
    pub unsafe fn new(content: *mut gtk::GtkWidget, viewport: *mut gtk::GtkWidget) -> Self {
        unsafe {
            let scroll = gtk::gtk_scrolled_window_new();
            css(scroll, c"flow-scroll");
            gtk::gtk_widget_set_vexpand(scroll, 1);
            gtk::gtk_widget_set_visible(scroll, 0);
            gtk::gtk_scrolled_window_set_policy(
                scroll.cast(),
                gtk::GTK_POLICY_NEVER,
                gtk::GTK_POLICY_AUTOMATIC,
            );
            let view = gtk::gtk_text_view_new();
            css(view, c"flow-paper");
            super::super::label(view, c"Document text");
            gtk::gtk_text_view_set_editable(view.cast(), 0);
            gtk::gtk_text_view_set_cursor_visible(view.cast(), 0);
            gtk::gtk_text_view_set_wrap_mode(view.cast(), gtk::GTK_WRAP_WORD_CHAR);
            gtk::gtk_text_view_set_top_margin(view.cast(), 64);
            gtk::gtk_text_view_set_bottom_margin(view.cast(), 64);
            gtk::gtk_scrolled_window_set_child(scroll.cast(), view);
            gtk::gtk_box_append(content.cast(), scroll);
            let monitor = gtk::gtk_drawing_area_new();
            gtk::gtk_widget_set_can_target(monitor, 0);
            gtk::gtk_widget_set_opacity(monitor, 0.);
            gtk::gtk_overlay_add_overlay(viewport.cast(), monitor);
            let buffer = gtk::gtk_text_view_get_buffer(view.cast());
            let hidden = tag(buffer);
            gobject_sys::g_object_set(
                hidden.cast(),
                c"invisible".as_ptr(),
                1_i32,
                ptr::null::<i8>(),
            );
            Self {
                scroll,
                view: view.cast(),
                buffer,
                tags: RefCell::default(),
                headings: RefCell::default(),
                parts: RefCell::default(),
                find: RefCell::default(),
                found: tag(buffer),
                current: tag(buffer),
                idle: Cell::new(0),
                paper: Cell::new(576.),
                width: Cell::new(576),
                code: Cell::new(false),
                code_continues: Cell::new(false),
                code_lines: RefCell::default(),
                formulas: RefCell::default(),
                hidden,
                monitor,
                paragraphs: RefCell::default(),
            }
        }
    }

    pub unsafe fn connect(&self, shell: *mut Shell) {
        unsafe {
            connect!(
                gtk::gtk_scrolled_window_get_vadjustment(self.scroll.cast()),
                c"value-changed",
                scrolled,
                shell
            );
            connect!(self.monitor, c"resize", resized, shell);
            connect!(self.view, c"copy-clipboard", copy, shell);
            gtk::gtk_scrolled_window_set_overlay_scrolling(self.scroll.cast(), 1);
            gtk::gtk_scrolled_window_set_propagate_natural_width(self.scroll.cast(), 0);
        }
    }

    pub fn stop(&self) {
        if self.idle.get() != 0 {
            unsafe { glib_sys::g_source_remove(self.idle.replace(0)) };
        }
    }

    pub unsafe fn clear(&self) {
        unsafe {
            self.stop();
            gtk::gtk_widget_set_visible(self.scroll, 0);
            self.parts.borrow_mut().clear();
            self.headings.borrow_mut().clear();
            self.find.replace(None);
            let formulas = self.formulas.take();
            self.code_continues.set(false);
            gtk::gtk_text_buffer_set_text(self.buffer, c"".as_ptr(), 0);
            let table = gtk::gtk_text_buffer_get_tag_table(self.buffer);
            for item in formulas {
                gtk::gtk_text_tag_table_remove(table, item.rise);
            }
            for tag in self.tags.borrow_mut().drain().map(|(_, tag)| tag) {
                gtk::gtk_text_tag_table_remove(table, tag);
            }
            for tag in self.paragraphs.borrow_mut().drain().map(|(_, tag)| tag) {
                gtk::gtk_text_tag_table_remove(table, tag);
            }
            for tag in self.code_lines.borrow_mut().drain().map(|(_, tag)| tag) {
                gtk::gtk_text_tag_table_remove(table, tag);
            }
        }
    }

    pub unsafe fn append(&self, shell: &Shell, doc: FlowDoc) {
        unsafe {
            self.parts.borrow_mut().extend(doc.blocks);
            if gtk::gtk_widget_get_visible(self.scroll) == 0 {
                let markdown = matches!(
                    shell
                        .reader
                        .state
                        .borrow()
                        .path
                        .as_deref()
                        .and_then(Format::for_path),
                    Some(Format::Markdown)
                );
                self.code.set(doc.code);
                for (enabled, class) in [(doc.code, c"code-paper"), (markdown, c"markdown-paper")] {
                    if enabled {
                        css(self.view.cast(), class);
                    } else {
                        gtk::gtk_widget_remove_css_class(self.view.cast(), class.as_ptr());
                    }
                }
                gtk::gtk_text_view_set_top_margin(self.view, if doc.code { 20 } else { 64 });
                self.paper
                    .set(doc.width.map_or(576., |width| width * PX).clamp(360., 900.));
                gtk::gtk_widget_set_visible(self.scroll, 1);
                self.resize();
                self.show_position(shell);
            }
            if self.idle.get() == 0 {
                self.idle.set(glib_sys::g_idle_add(
                    Some(append_blocks),
                    ptr::from_ref(shell).cast_mut().cast(),
                ));
            }
        }
    }

    unsafe fn show_position(&self, shell: &Shell) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.scroll) != 0 {
                let text = CString::new(format!("{}%", self.position())).unwrap();
                gtk::gtk_label_set_text(shell.reader.position.cast(), text.as_ptr());
                shell.reader.sidebar.follow(self.top_offset());
            }
        }
    }

    /// The first character in view, with room for a heading just below the edge.
    unsafe fn top_offset(&self) -> usize {
        unsafe {
            let mut area = MaybeUninit::uninit();
            gtk::gtk_text_view_get_visible_rect(self.view, area.as_mut_ptr());
            let area = area.assume_init();
            let mut iter = self.iter(0);
            gtk::gtk_text_view_get_line_at_y(self.view, &mut iter, area.y + 32, ptr::null_mut());
            gtk::gtk_text_iter_forward_to_line_end(&mut iter);
            gtk::gtk_text_iter_get_offset(&iter) as usize
        }
    }

    pub unsafe fn position(&self) -> u32 {
        unsafe {
            let adjust = gtk::gtk_scrolled_window_get_vadjustment(self.scroll.cast());
            let max =
                gtk::gtk_adjustment_get_upper(adjust) - gtk::gtk_adjustment_get_page_size(adjust);
            if max > 0. {
                (100. * gtk::gtk_adjustment_get_value(adjust) / max).round() as u32
            } else {
                0
            }
        }
    }

    pub unsafe fn resize(&self) {
        unsafe {
            let width = f64::from(gtk::gtk_widget_get_width(self.scroll));
            if width <= 0. {
                return;
            }
            let inset = if self.code.get() {
                44
            } else {
                ((width - self.paper.get()) / 2.).max(24.).round() as i32
            };
            if gtk::gtk_text_view_get_left_margin(self.view) != inset {
                let start = self.visible_start();
                gtk::gtk_text_view_set_left_margin(self.view, inset);
                gtk::gtk_text_view_set_right_margin(self.view, inset);
                if start > 0 {
                    self.reveal(start);
                }
            }
            let column = (width as i32 - 2 * inset).max(1);
            if self.width.replace(column) != column {
                for item in self.formulas.borrow().iter() {
                    item.resize(column);
                }
            }
        }
    }

    unsafe fn visible_start(&self) -> usize {
        unsafe {
            let mut rect = MaybeUninit::<gdk::GdkRectangle>::uninit();
            gtk::gtk_text_view_get_visible_rect(self.view, rect.as_mut_ptr());
            let rect = rect.assume_init();
            let mut iter = MaybeUninit::<gtk::GtkTextIter>::uninit();
            gtk::gtk_text_view_get_line_at_y(self.view, iter.as_mut_ptr(), rect.y, ptr::null_mut());
            gtk::gtk_text_iter_get_offset(iter.as_ptr()) as usize
        }
    }

    pub unsafe fn reveal(&self, offset: usize) {
        unsafe {
            let mut iter = self.iter(offset);
            gtk::gtk_text_view_scroll_to_iter(self.view, &mut iter, 0.02, 1, 0., 0.15);
        }
    }

    /// Puts a heading at the top. A mark waits for text GTK has not measured yet.
    pub unsafe fn jump(&self, offset: usize) {
        unsafe {
            let iter = self.iter(offset);
            let name = c"jump".as_ptr();
            let mut mark = gtk::gtk_text_buffer_get_mark(self.buffer, name);
            if mark.is_null() {
                mark = gtk::gtk_text_buffer_create_mark(self.buffer, name, &iter, 1);
            } else {
                gtk::gtk_text_buffer_move_mark(self.buffer, mark, &iter);
            }
            gtk::gtk_text_view_scroll_to_mark(self.view, mark, 0., 1, 0., 0.);
        }
    }

    unsafe fn code_layout(&self, (start, end): TextRange, source: &str, continues: bool) {
        unsafe {
            let mut at = start;
            let mut partial = self.code_continues.replace(continues);
            for line in source.split_inclusive('\n') {
                let next = at + line.chars().count();
                if !partial {
                    let hang = crate::document::flow::hanging_columns(line).min(24) as i32;
                    let mut lines = self.code_lines.borrow_mut();
                    let line_tag = *lines.entry(hang).or_insert_with(|| {
                        let (column, height) = code::metrics(self.view);
                        let step = column * crate::document::flow::TAB as i32;
                        let tabs = pango::pango_tab_array_new(2, 0);
                        pango::pango_tab_array_set_tab(tabs, 0, pango::PANGO_TAB_LEFT, step);
                        pango::pango_tab_array_set_tab(tabs, 1, pango::PANGO_TAB_LEFT, step * 2);
                        let line = tag(self.buffer);
                        gobject_sys::g_object_set(
                            line.cast(),
                            c"indent".as_ptr(),
                            -(column * hang / pango::PANGO_SCALE),
                            c"tabs".as_ptr(),
                            tabs,
                            c"line-height".as_ptr(),
                            height,
                            ptr::null::<i8>(),
                        );
                        pango::pango_tab_array_free(tabs);
                        line
                    });
                    self.apply(line_tag, (at, next.min(end)));
                }
                partial = false;
                at = next;
            }
        }
    }

    unsafe fn paragraph(&self, paragraph: Paragraph, theme: Theme) {
        unsafe {
            let start = self.end();
            let listing = self.code.get() || paragraph.runs.iter().any(|r| r.style.token.is_some());
            let mut source = listing.then(|| code::source(&paragraph.runs));
            if let Some(source) = &source {
                self.headings
                    .borrow_mut()
                    .extend(paragraph.names.into_iter().map(|name| OutlineEntry {
                        page: Some(start + code::character_offset(source, name.offset)),
                        depth: usize::from(name.level),
                        title: name.title,
                    }));
            }
            if let Some(level) = paragraph.heading {
                let title = paragraph
                    .runs
                    .iter()
                    .filter_map(|run| match &run.content {
                        Inline::Text(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<String>();
                let title = title.trim();
                if !title.is_empty() {
                    self.headings.borrow_mut().push(OutlineEntry {
                        title: title.into(),
                        page: Some(start),
                        depth: usize::from(level.saturating_sub(1)),
                    });
                }
            }
            if let Some(marker) = paragraph.marker {
                self.insert(&marker);
                self.insert(" ");
            }
            let size = paragraph
                .runs
                .iter()
                .map(|run| run.style.size)
                .fold(1., f64::max);
            for run in paragraph.runs {
                let from = gtk::gtk_text_buffer_get_char_count(self.buffer) as usize;
                let mut run_style = run.style;
                let mut style_from = from;
                match run.content {
                    Inline::Text(text) => self.insert(&text),
                    Inline::Math(math) => {
                        let inset = ((paragraph.style.left + paragraph.style.right) * PX) as i32;
                        match formula::Item::new(math, from, self.width.get(), inset, theme) {
                            Ok(mut item) => {
                                let mut iter = self.iter(from);
                                let anchor = gtk::gtk_text_buffer_create_child_anchor(
                                    self.buffer,
                                    &mut iter,
                                );
                                gtk::gtk_text_view_add_child_at_anchor(
                                    self.view,
                                    item.widget,
                                    anchor,
                                );
                                item.set_rise(tag(self.buffer));
                                self.apply(item.rise, (from, from + 1));
                                style_from += 1;
                                self.insert(item.source());
                                self.apply(self.hidden, (from + 1, self.end()));
                                self.formulas.borrow_mut().push(item);
                            }
                            Err(math) => {
                                self.insert(&math.source);
                                run_style = Math::source_style(&run_style, math.display);
                            }
                        }
                    }
                    Inline::Image(image) => {
                        let texture = match image.data {
                            Picture::Memory(data) => {
                                let bytes = glib_sys::g_bytes_new(data.as_ptr().cast(), data.len());
                                let texture =
                                    gdk::gdk_texture_new_from_bytes(bytes, ptr::null_mut());
                                glib_sys::g_bytes_unref(bytes);
                                texture
                            }
                            Picture::Archived(..) => ptr::null_mut(),
                        };
                        if texture.is_null() {
                            if let Some(alt) = image.alt.as_deref() {
                                self.insert(alt);
                            }
                        } else {
                            let mut iter = self.iter(from);
                            let anchor =
                                gtk::gtk_text_buffer_create_child_anchor(self.buffer, &mut iter);
                            let picture = gtk::gtk_picture_new_for_paintable(texture.cast());
                            gtk::gtk_picture_set_can_shrink(picture.cast(), 1);
                            let factor =
                                (self.paper.get() / (image.width * PX).max(1.)).min(1.) * PX;
                            gtk::gtk_widget_set_size_request(
                                picture,
                                (image.width * factor).clamp(1., 900.) as i32,
                                (image.height * factor).clamp(1., 1600.) as i32,
                            );
                            if let Some(alt) = image
                                .alt
                                .as_ref()
                                .and_then(|s| CString::new(s.as_str()).ok())
                            {
                                gtk::gtk_picture_set_alternative_text(picture.cast(), alt.as_ptr());
                            }
                            gtk::gtk_text_view_add_child_at_anchor(self.view, picture, anchor);
                            gobject_sys::g_object_unref(texture.cast());
                        }
                    }
                }
                let to = gtk::gtk_text_buffer_get_char_count(self.buffer) as usize;
                if from < to {
                    self.apply_style(&run_style, theme, (style_from, to));
                }
            }
            let continues = self.code.get() && paragraph.continues;
            if !continues {
                let from = self.end();
                self.insert("\n");
                if let Some(source) = &mut source {
                    self.apply_style(
                        &RunStyle {
                            size: 9.75,
                            monospace: true,
                            token: Some(Token::Text),
                            ..RunStyle::default()
                        },
                        theme,
                        (from, from + 1),
                    );
                    source.push('\n');
                }
            }
            if self.code.get() {
                if let Some(source) = source {
                    self.code_layout((start, self.end()), &source, continues);
                }
                return;
            }
            if let Some(source) = &source {
                self.code_layout((start, self.end()), source, false);
            }
            let style = paragraph.style;
            // GTK takes line height as a share of the font's own, near 1.15 of its size.
            let line = match (style.line_height, style.line_multiple) {
                (Some(height), _) => {
                    let share = height / (size * 1.15);
                    if style.exact_line_height {
                        share
                    } else {
                        share.max(1.)
                    }
                }
                (None, multiple) => multiple.unwrap_or(1.),
            };
            if style.align != Alignment::Left
                || style.before > 0.
                || style.after > 0.
                || style.left != 0.
                || style.right != 0.
                || style.first != 0.
                || line != 1.
            {
                let align = match style.align {
                    Alignment::Left => gtk::GTK_JUSTIFY_LEFT,
                    Alignment::Center => gtk::GTK_JUSTIFY_CENTER,
                    Alignment::Right => gtk::GTK_JUSTIFY_RIGHT,
                    Alignment::Justified => gtk::GTK_JUSTIFY_FILL,
                };
                let key = [
                    align,
                    (style.before * PX).clamp(0., 160.) as i32,
                    (style.after * PX).clamp(0., 160.) as i32,
                    (style.left * PX).clamp(0., 240.) as i32,
                    (style.right * PX).clamp(0., 240.) as i32,
                    (style.first * PX).clamp(-160., 160.) as i32,
                    (line.clamp(0.25, 8.) * 1000.) as i32,
                ];
                let mut tags = self.paragraphs.borrow_mut();
                if tags.len() < 512 || tags.contains_key(&key) {
                    let value = *tags.entry(key).or_insert_with_key(
                        |[align, before, after, left, right, first, line]| {
                            let tag = tag(self.buffer);
                            gobject_sys::g_object_set(
                                tag.cast(),
                                c"justification".as_ptr(),
                                *align,
                                c"pixels-above-lines".as_ptr(),
                                *before,
                                c"pixels-below-lines".as_ptr(),
                                *after,
                                c"accumulative-margin".as_ptr(),
                                1_i32,
                                c"left-margin".as_ptr(),
                                *left,
                                c"right-margin".as_ptr(),
                                *right,
                                c"line-height".as_ptr(),
                                f64::from(*line) / 1000.,
                                ptr::null::<std::ffi::c_char>(),
                            );
                            if *first != 0 {
                                gobject_sys::g_object_set(
                                    tag.cast(),
                                    c"indent".as_ptr(),
                                    *first,
                                    ptr::null::<i8>(),
                                );
                            }
                            tag
                        },
                    );
                    self.apply(
                        value,
                        (
                            start,
                            gtk::gtk_text_buffer_get_char_count(self.buffer) as usize,
                        ),
                    );
                }
            }
        }
    }

    unsafe fn block(&self, block: Block, theme: Theme) {
        unsafe {
            match block {
                Block::Paragraph(p) => self.paragraph(p, theme),
                Block::Table(table) => {
                    let mut row = 0;
                    for cell in table.cells {
                        if cell.row != row {
                            row = cell.row;
                            self.insert("\n");
                        }
                        for block in cell.blocks {
                            self.block(block, theme);
                        }
                    }
                }
            }
        }
    }

    unsafe fn apply_style(&self, run: &RunStyle, theme: Theme, range: TextRange) {
        unsafe {
            let style = Style::new(run);
            let mut tags = self.tags.borrow_mut();
            if tags.len() < 512 || tags.contains_key(&style) {
                let value = *tags
                    .entry(style)
                    .or_insert_with_key(|style| self.style_tag(style, theme));
                self.apply(value, range);
            }
        }
    }

    unsafe fn style_tag(&self, style: &Style, theme: Theme) -> *mut gtk::GtkTextTag {
        unsafe {
            let tag = tag(self.buffer);
            let family = if style.token.is_some() {
                Some(code::family(self.view).to_owned())
            } else if style.flags & 16 != 0 {
                Some(c"monospace".to_owned())
            } else {
                style
                    .font
                    .as_ref()
                    .and_then(|font| CString::new(font.as_ref()).ok())
            };
            if let Some(family) = family {
                gobject_sys::g_object_set(
                    tag.cast(),
                    c"family".as_ptr(),
                    family.as_ptr(),
                    ptr::null::<std::ffi::c_char>(),
                );
            }
            gobject_sys::g_object_set(
                tag.cast(),
                c"size-points".as_ptr(),
                f64::from(style.size) / 100.,
                c"weight".as_ptr(),
                if style.flags & 1 != 0 {
                    700_i32
                } else if style.flags & 128 != 0 {
                    600
                } else {
                    400
                },
                c"style".as_ptr(),
                if style.flags & 2 != 0 {
                    pango::PANGO_STYLE_ITALIC
                } else {
                    pango::PANGO_STYLE_NORMAL
                },
                c"underline".as_ptr(),
                if style.flags & 4 != 0 {
                    pango::PANGO_UNDERLINE_SINGLE
                } else {
                    pango::PANGO_UNDERLINE_NONE
                },
                c"strikethrough".as_ptr(),
                i32::from(style.flags & 8 != 0),
                c"variant".as_ptr(),
                if style.flags & 32 != 0 {
                    pango::PANGO_VARIANT_SMALL_CAPS
                } else {
                    pango::PANGO_VARIANT_NORMAL
                },
                c"rise".as_ptr(),
                i32::from(style.script).clamp(-1, 1) * pango::PANGO_SCALE * 3,
                ptr::null::<std::ffi::c_char>(),
            );
            if style.token.is_some() {
                gobject_sys::g_object_set(
                    tag.cast(),
                    c"font-features".as_ptr(),
                    c"calt=1".as_ptr(),
                    ptr::null::<i8>(),
                );
            }
            self.style_color(tag, style, theme);
            tag
        }
    }

    unsafe fn style_color(&self, tag: *mut gtk::GtkTextTag, style: &Style, theme: Theme) {
        unsafe {
            if let Some(token) = style.token {
                rgba(tag, c"foreground-rgba", colors::code(token, theme));
            } else if style.flags & 64 != 0 {
                rgba(tag, c"foreground-rgba", colors::secondary(theme));
            }
            for (value, property, foreground) in [
                (style.color, c"foreground-rgba", true),
                (style.background, c"background-rgba", false),
            ] {
                if let Some(value) = value {
                    let [_, r, g, b] = value.to_be_bytes();
                    let mut color = Rgb(r, g, b);
                    if theme == Theme::Dark {
                        color = if foreground && color.contrast(colors::paper(theme)) < 4.5 {
                            color.mix(colors::ink(theme), 0.85)
                        } else if !foreground {
                            color.mix(colors::paper(theme), 0.65)
                        } else {
                            color
                        };
                    }
                    rgba(tag, property, color);
                }
            }
        }
    }

    pub unsafe fn colors(&self, theme: Theme, marks: Marks) {
        unsafe {
            for (style, &tag) in self.tags.borrow().iter() {
                self.style_color(tag, style, theme);
            }
            rgba(self.found, c"background-rgba", marks.select);
            rgba(self.found, c"foreground-rgba", marks.select_ink);
            rgba(self.current, c"background-rgba", marks.accent);
            rgba(self.current, c"foreground-rgba", colors::paper(theme));
        }
        unsafe { self.formula_colors(theme, marks) }
    }

    pub(super) unsafe fn formula_colors(&self, theme: Theme, marks: Marks) {
        unsafe {
            let find = self.find.borrow();
            for item in self.formulas.borrow().iter() {
                let highlight = find.as_ref().and_then(|find| {
                    let hits = &find.hits;
                    let next = hits.partition_point(|&(_, end)| end <= item.from);
                    if hits
                        .get(find.current)
                        .is_some_and(|&(start, end)| start < item.to && item.from < end)
                    {
                        Some((marks.accent, colors::paper(theme)))
                    } else if hits.get(next).is_some_and(|&(start, _)| start < item.to) {
                        Some((marks.select, marks.select_ink))
                    } else {
                        None
                    }
                });
                item.colors(theme, highlight);
            }
        }
    }

    unsafe fn copy(&self) -> bool {
        unsafe {
            let mut a = MaybeUninit::uninit();
            let mut b = MaybeUninit::uninit();
            if gtk::gtk_text_buffer_get_selection_bounds(
                self.buffer,
                a.as_mut_ptr(),
                b.as_mut_ptr(),
            ) == 0
            {
                return false;
            }
            let from = gtk::gtk_text_iter_get_offset(a.as_ptr()) as usize;
            let to = gtk::gtk_text_iter_get_offset(b.as_ptr()) as usize;
            let items = self.formulas.borrow();
            let first = items.partition_point(|item| item.to <= from);
            if items.get(first).is_none_or(|item| item.from >= to) {
                return false;
            }
            let mut text = String::new();
            let mut at = from;
            for item in items[first..].iter().take_while(|item| item.from < to) {
                self.copy_text(&mut text, at, item.from);
                text.push_str(item.source());
                at = item.to;
            }
            self.copy_text(&mut text, at, to);
            if let Ok(text) = CString::new(text) {
                gdk::gdk_clipboard_set_text(
                    gtk::gtk_widget_get_clipboard(self.view.cast()),
                    text.as_ptr(),
                );
                return true;
            }
            false
        }
    }

    unsafe fn copy_text(&self, text: &mut String, from: usize, to: usize) {
        if from < to {
            unsafe {
                let part =
                    gtk::gtk_text_buffer_get_text(self.buffer, &self.iter(from), &self.iter(to), 0);
                if !part.is_null() {
                    text.push_str(&CStr::from_ptr(part).to_string_lossy());
                    glib_sys::g_free(part.cast());
                }
            }
        }
    }

    fn formula_start(&self, offset: usize) -> usize {
        let items = self.formulas.borrow();
        items
            .get(items.partition_point(|item| item.to <= offset))
            .filter(|item| item.from < offset)
            .map_or(offset, |item| item.from)
    }

    unsafe fn end(&self) -> usize {
        unsafe { gtk::gtk_text_buffer_get_char_count(self.buffer) as usize }
    }

    unsafe fn iter(&self, offset: usize) -> gtk::GtkTextIter {
        unsafe {
            let mut iter = MaybeUninit::uninit();
            gtk::gtk_text_buffer_get_iter_at_offset(self.buffer, iter.as_mut_ptr(), offset as i32);
            iter.assume_init()
        }
    }

    unsafe fn apply(&self, tag: *mut gtk::GtkTextTag, (start, end): TextRange) {
        unsafe {
            gtk::gtk_text_buffer_apply_tag(self.buffer, tag, &self.iter(start), &self.iter(end))
        }
    }

    unsafe fn insert(&self, text: &str) {
        unsafe {
            let clean;
            let text = if text.contains('\0') {
                clean = text.replace('\0', "�");
                clean.as_str()
            } else {
                text
            };
            let mut iter = self.iter(gtk::gtk_text_buffer_get_char_count(self.buffer) as usize);
            gtk::gtk_text_buffer_insert(
                self.buffer,
                &mut iter,
                text.as_ptr().cast(),
                text.len() as i32,
            );
        }
    }

    pub unsafe fn find(&self, text: &str, reveal: bool) -> String {
        unsafe {
            let end = gtk::gtk_text_buffer_get_char_count(self.buffer) as usize;
            for tag in [self.found, self.current] {
                gtk::gtk_text_buffer_remove_tag(self.buffer, tag, &self.iter(0), &self.iter(end));
            }
            self.find.replace(None);
            if text.trim().is_empty() {
                return String::new();
            }
            let mut find = FlowFind::new(CString::new(text).unwrap_or_default());
            find.extend(
                |(_, end)| end,
                |query, offset| {
                    let mut a = MaybeUninit::<gtk::GtkTextIter>::uninit();
                    let mut b = MaybeUninit::<gtk::GtkTextIter>::uninit();
                    let found = gtk::gtk_text_iter_forward_search(
                        &self.iter(offset),
                        query.as_ptr(),
                        gtk::GTK_TEXT_SEARCH_CASE_INSENSITIVE | gtk::GTK_TEXT_SEARCH_TEXT_ONLY,
                        a.as_mut_ptr(),
                        b.as_mut_ptr(),
                        ptr::null(),
                    ) != 0;
                    found.then(|| {
                        (
                            gtk::gtk_text_iter_get_offset(a.as_ptr()) as usize,
                            gtk::gtk_text_iter_get_offset(b.as_ptr()) as usize,
                        )
                    })
                },
            );
            find.start_at(self.visible_start(), |(_, end)| end);
            self.apply_find(&find, reveal);
            let status = find.status();
            self.find.replace(Some(find));
            status
        }
    }

    unsafe fn apply_find(&self, find: &FlowFind<CString, TextRange>, reveal: bool) {
        unsafe {
            let table = gtk::gtk_text_buffer_get_tag_table(self.buffer);
            let max = gtk::gtk_text_tag_table_get_size(table) - 1;
            gtk::gtk_text_tag_set_priority(self.found, max);
            gtk::gtk_text_tag_set_priority(self.current, max);
            for &hit in &find.hits {
                self.apply(self.found, hit);
            }
            if let Some(&hit) = find.hits.get(find.current) {
                self.apply(self.current, hit);
                if reveal {
                    self.reveal(self.formula_start(hit.0));
                }
            }
        }
    }

    pub unsafe fn step(&self, forward: bool) -> String {
        unsafe {
            let mut find = self.find.borrow_mut();
            if let Some(find) = find.as_mut() {
                if let Some(&(a, b)) = find.hits.get(find.current) {
                    gtk::gtk_text_buffer_remove_tag(
                        self.buffer,
                        self.current,
                        &self.iter(a),
                        &self.iter(b),
                    );
                }
                if let Some(hit) = find.step(forward) {
                    self.apply(self.current, hit);
                    self.reveal(self.formula_start(hit.0));
                }
                find.status()
            } else {
                String::new()
            }
        }
    }
}

unsafe fn tag(buffer: *mut gtk::GtkTextBuffer) -> *mut gtk::GtkTextTag {
    unsafe {
        let tag = gtk::gtk_text_tag_new(ptr::null());
        gtk::gtk_text_tag_table_add(gtk::gtk_text_buffer_get_tag_table(buffer), tag);
        gobject_sys::g_object_unref(tag.cast());
        tag
    }
}

unsafe fn rgba(tag: *mut gtk::GtkTextTag, property: &std::ffi::CStr, Rgb(r, g, b): Rgb) {
    unsafe {
        let color = gdk::GdkRGBA {
            red: f32::from(r) / 255.,
            green: f32::from(g) / 255.,
            blue: f32::from(b) / 255.,
            alpha: 1.,
        };
        gobject_sys::g_object_set(
            tag.cast(),
            property.as_ptr(),
            &color,
            ptr::null::<std::ffi::c_char>(),
        );
    }
}

unsafe extern "C" fn append_blocks(data: *mut c_void) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let flow = &shell.reader.flow;
        let theme = theme(shell);
        for _ in 0..32 {
            let block = flow.parts.borrow_mut().pop_front();
            let Some(block) = block else { break };
            flow.block(block, theme);
        }
        if !flow.parts.borrow().is_empty() {
            return 1;
        }
        let headings = flow.headings.borrow().clone();
        shell
            .reader
            .sidebar
            .set_flow_outline(headings, flow.code.get());
        shell.reader.sidebar.follow(flow.top_offset());
        let query = flow.find.borrow().as_ref().map(|find| find.query.clone());
        if let Some(query) = query {
            let status = flow.find(&query.to_string_lossy(), false);
            shell.reader.findbar.status(&status);
        }
        flow.colors(theme, marks(shell, theme));
        flow.idle.set(0);
        0
    }
}

unsafe extern "C" fn scrolled(_: *mut gtk::GtkAdjustment, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.flow.show_position(shell);
    }
}

unsafe extern "C" fn resized(_: *mut gtk::GtkDrawingArea, _: i32, _: i32, data: *mut c_void) {
    unsafe { (*data.cast::<Shell>()).reader.flow.resize() }
}

unsafe extern "C" fn copy(view: *mut gtk::GtkTextView, data: *mut c_void) {
    unsafe {
        if (*data.cast::<Shell>()).reader.flow.copy() {
            gobject_sys::g_signal_stop_emission_by_name(view.cast(), c"copy-clipboard".as_ptr());
        }
    }
}
