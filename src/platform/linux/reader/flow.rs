use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::{CString, c_void},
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
            Alignment, Block, FlowDoc, Format, Image, Inline, Link, Math, Paragraph, RunStyle,
            Token,
        },
    },
    find::FlowFind,
};

use super::{Shell, code, connect, css, formula, links, marks, pictures, tables, theme};

type TextRange = (usize, usize);

pub(super) struct Flow {
    pub scroll: *mut gtk::GtkWidget,
    pub view: *mut gtk::GtkTextView,
    buffer: *mut gtk::GtkTextBuffer,
    tags: RefCell<HashMap<Style, *mut gtk::GtkTextTag>>,
    headings: RefCell<Vec<(Option<usize>, OutlineEntry)>>,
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
    tables: RefCell<Vec<tables::Item>>,
    hidden: *mut gtk::GtkTextTag,
    /// The space under the last line, which the next line adds above itself.
    owed: Cell<i32>,
    link: *mut gtk::GtkTextTag,
    links: RefCell<links::Links>,
    pending_link: RefCell<Option<std::sync::Arc<str>>>,
    press: Cell<Option<(f64, f64, usize)>>,
    pictures: RefCell<pictures::Pictures>,
    picture_idle: Cell<u32>,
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
            // Tables, pictures and formulas are sized from this width. NEVER would pass their
            // width back to the window as its minimum, and each resize would widen the next.
            gtk::gtk_scrolled_window_set_policy(
                scroll.cast(),
                gtk::GTK_POLICY_EXTERNAL,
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
            let link = tag(buffer);
            gobject_sys::g_object_set(
                link.cast(),
                c"underline".as_ptr(),
                pango::PANGO_UNDERLINE_SINGLE,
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
                tables: RefCell::default(),
                hidden,
                owed: Cell::default(),
                link,
                links: RefCell::default(),
                pending_link: RefCell::default(),
                press: Cell::new(None),
                pictures: RefCell::default(),
                picture_idle: Cell::new(0),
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
            connect!(
                gtk::gtk_scrolled_window_get_vadjustment(self.scroll.cast()),
                c"changed",
                scrolled,
                shell
            );
            let click = gtk::gtk_gesture_click_new();
            gtk::gtk_gesture_single_set_button(click.cast(), 1);
            gtk::gtk_event_controller_set_propagation_phase(click.cast(), gtk::GTK_PHASE_CAPTURE);
            connect!(click, c"pressed", pressed, shell);
            connect!(click, c"released", released, shell);
            gtk::gtk_widget_add_controller(self.view.cast(), click.cast());
            let hover = gtk::gtk_event_controller_motion_new();
            connect!(hover, c"motion", hover_link, shell);
            connect!(hover, c"leave", leave_link, shell);
            gtk::gtk_widget_add_controller(self.view.cast(), hover);
            gtk::gtk_scrolled_window_set_overlay_scrolling(self.scroll.cast(), 1);
            gtk::gtk_scrolled_window_set_propagate_natural_width(self.scroll.cast(), 0);
        }
    }

    pub fn stop(&self) {
        for source in [&self.idle, &self.picture_idle] {
            let id = source.replace(0);
            if id != 0 {
                unsafe { glib_sys::g_source_remove(id) };
            }
        }
    }

    pub unsafe fn clear(&self) {
        unsafe {
            self.stop();
            gtk::gtk_widget_set_visible(self.scroll, 0);
            self.parts.borrow_mut().clear();
            self.headings.borrow_mut().clear();
            self.owed.set(0);
            self.find.replace(None);
            let formulas = self.formulas.take();
            self.tables.borrow_mut().clear();
            self.links.replace(links::Links::default());
            self.pending_link.replace(None);
            self.press.set(None);
            self.pictures.replace(pictures::Pictures::default());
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
                for item in self.tables.borrow().iter() {
                    item.resize(column);
                }
                self.pictures.borrow().resize(column);
            }
        }
    }

    pub(super) unsafe fn picture(
        &self,
        at: usize,
        image: Image,
        cap: Option<f64>,
    ) -> *mut gtk::GtkWidget {
        unsafe {
            self.pictures
                .borrow_mut()
                .add(at, image, self.width.get(), cap)
        }
    }

    unsafe fn picture_viewport(&self, shell: &Shell) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.scroll) == 0 {
                return;
            }
            let mut rect = MaybeUninit::<gdk::GdkRectangle>::uninit();
            gtk::gtk_text_view_get_visible_rect(self.view, rect.as_mut_ptr());
            let rect = rect.assume_init();
            if rect.height <= 1 {
                return;
            }
            // Whole lines, because heights can be out of date here after a resize, and GTK aborts
            // when it looks for a character below the text of a line with hidden text.
            let offset = |y, end| {
                let mut iter = self.iter(0);
                gtk::gtk_text_view_get_line_at_y(self.view, &mut iter, y, ptr::null_mut());
                if end && gtk::gtk_text_iter_ends_line(&iter) == 0 {
                    gtk::gtk_text_iter_forward_to_line_end(&mut iter);
                }
                gtk::gtk_text_iter_get_offset(&iter) as usize
            };
            let from = offset((rect.y - rect.height).max(0), false);
            let to = offset(rect.y.saturating_add(rect.height.saturating_mul(2)), true);
            let center = offset(rect.y.saturating_add(rect.height / 2), false);
            if self
                .pictures
                .borrow_mut()
                .viewport(from, to.max(from), center)
                && self.picture_idle.get() == 0
            {
                self.picture_idle.set(glib_sys::g_idle_add(
                    Some(decode_picture),
                    ptr::from_ref(shell).cast_mut().cast(),
                ));
            }
        }
    }

    unsafe fn offset_at(&self, x: f64, y: f64) -> Option<usize> {
        unsafe {
            let (mut bx, mut by) = (0, 0);
            gtk::gtk_text_view_window_to_buffer_coords(
                self.view,
                gtk::GTK_TEXT_WINDOW_WIDGET,
                x.floor() as i32,
                y.floor() as i32,
                &mut bx,
                &mut by,
            );
            let mut iter = self.iter(0);
            (gtk::gtk_text_view_get_iter_at_position(self.view, &mut iter, ptr::null_mut(), bx, by)
                != 0)
                .then(|| gtk::gtk_text_iter_get_offset(&iter) as usize)
        }
    }

    pub(super) unsafe fn open_link(&self, shell: &Shell, link: Link) {
        unsafe {
            self.pending_link.replace(None);
            match link {
                Link::Anchor(target) => {
                    let offset = self.links.borrow().destination(&target);
                    if let Some(offset) = offset {
                        self.jump(offset);
                    } else {
                        self.pending_link.replace(Some(target));
                    }
                }
                Link::External(target) => links::launch(shell, &target),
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

    pub(super) fn navigation(&self, paragraph: &Paragraph, start: usize) {
        {
            let mut links = self.links.borrow_mut();
            for anchor in &paragraph.anchors {
                links.anchor(anchor.clone(), start);
            }
        }
        if let Some(entries) = &paragraph.contents {
            self.headings
                .borrow_mut()
                .extend(entries.iter().map(|entry| {
                    (
                        Some(entry.order),
                        OutlineEntry {
                            title: entry.title.clone(),
                            page: Some(start),
                            depth: usize::from(entry.level.saturating_sub(1)),
                        },
                    )
                }));
        } else if let Some(level) = paragraph.heading {
            let title: String = paragraph
                .runs
                .iter()
                .flat_map(|run| match &run.content {
                    Inline::Text(text) => text.chars(),
                    Inline::Math(math) => math.source.chars(),
                    Inline::Image(image) => image.alt.as_deref().unwrap_or_default().chars(),
                })
                .take(512)
                .collect();
            let title = title.trim();
            if !title.is_empty() {
                self.headings.borrow_mut().push((
                    None,
                    OutlineEntry {
                        title: title.into(),
                        page: Some(start),
                        depth: usize::from(level.saturating_sub(1)),
                    },
                ));
            }
        }
    }

    unsafe fn paragraph(&self, paragraph: Paragraph, theme: Theme) {
        unsafe {
            let start = self.end();
            self.navigation(&paragraph, start);
            let listing = self.code.get() || paragraph.runs.iter().any(|r| r.style.token.is_some());
            let mut source = listing.then(|| code::source(&paragraph.runs));
            if let Some(source) = &source {
                self.headings
                    .borrow_mut()
                    .extend(paragraph.names.into_iter().map(|name| {
                        (
                            None,
                            OutlineEntry {
                                page: Some(start + code::character_offset(source, name.offset)),
                                depth: usize::from(name.level),
                                title: name.title,
                            },
                        )
                    }));
            }
            if let Some(marker) = paragraph.marker {
                self.insert(marker.trim_end());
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
                                self.attach(from, item.widget);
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
                        let picture = self.picture(from, image, None);
                        self.attach(from, picture);
                    }
                }
                let to = self.end();
                if from < to {
                    if let Some(link) = run.link
                        && match &link {
                            Link::Anchor(_) => true,
                            Link::External(target) => links::allowed(target),
                        }
                    {
                        run_style.underline = true;
                        self.links.borrow_mut().range(from, to, link);
                        self.apply(self.link, (from, to));
                    }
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
            let before = self.owed.take() + (style.before * PX).clamp(0., 160.) as i32;
            let mut after = (style.after * PX).clamp(0., 160.) as i32;
            // GTK aborts when it looks for a character in the space below a line with hidden text.
            if self
                .formulas
                .borrow()
                .last()
                .is_some_and(|item| item.from >= start)
            {
                self.owed.set(std::mem::take(&mut after));
            }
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
                || before > 0
                || after > 0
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
                    before,
                    after,
                    (style.left * PX).clamp(0., 240.) as i32,
                    (style.right * PX).clamp(0., 240.) as i32,
                    (style.first * PX).clamp(-160., 160.) as i32,
                    (line.clamp(0.25, 8.) * 1000.) as i32,
                ];
                self.apply_layout(key, (start, self.end()));
            }
        }
    }

    unsafe fn apply_layout(&self, key: [i32; 7], range: TextRange) {
        unsafe {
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
                self.apply(value, range);
            }
        }
    }

    unsafe fn attach(&self, offset: usize, widget: *mut gtk::GtkWidget) {
        unsafe {
            let mut iter = self.iter(offset);
            let anchor = gtk::gtk_text_buffer_create_child_anchor(self.buffer, &mut iter);
            gtk::gtk_text_view_add_child_at_anchor(self.view, widget, anchor);
        }
    }

    unsafe fn block(&self, shell: &Shell, block: Block, theme: Theme) {
        unsafe {
            match block {
                Block::Paragraph(p) => self.paragraph(p, theme),
                Block::Table(table) => {
                    let from = self.end();
                    let (item, source) =
                        tables::Item::new(table, self, shell, from, self.width.get(), theme);
                    self.attach(from, item.widget);
                    self.insert(&source);
                    self.apply(self.hidden, (from + 1, self.end()));
                    self.tables.borrow_mut().push(item);
                    self.insert("\n");
                    let owed = self.owed.take();
                    if owed > 0 {
                        let key = [gtk::GTK_JUSTIFY_LEFT, owed, 0, 0, 0, 0, 1000];
                        self.apply_layout(key, (from, self.end()));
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
            rgba(
                self.link,
                c"foreground-rgba",
                colors::code(Token::Name, theme),
            );
        }
        unsafe { self.attachment_colors(theme, marks) }
    }

    pub(super) unsafe fn attachment_colors(&self, theme: Theme, marks: Marks) {
        unsafe {
            let find = self.find.borrow();
            let matched = |from, to| {
                find.as_ref().map_or((false, false), |find| {
                    let next = find.hits.partition_point(|&(_, end)| end <= from);
                    let hit = find.hits.get(next).is_some_and(|&(start, _)| start < to);
                    let current = find
                        .hits
                        .get(find.current)
                        .is_some_and(|&(start, end)| start < to && from < end);
                    (hit, current)
                })
            };
            for item in self.formulas.borrow().iter() {
                let (found, current) = matched(item.from, item.to);
                let highlight = if current {
                    Some((marks.accent, colors::paper(theme)))
                } else if found {
                    Some((marks.select, marks.select_ink))
                } else {
                    None
                };
                item.colors(theme, highlight);
            }
            for item in self.tables.borrow().iter() {
                let (found, current) = matched(item.from, item.to);
                item.highlight(found, current);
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
            let mut from = gtk::gtk_text_iter_get_offset(a.as_ptr()) as usize;
            let mut to = gtk::gtk_text_iter_get_offset(b.as_ptr()) as usize;
            let start = self.attachment_at(from);
            let end = self.attachment_at(to - 1);
            let has_hidden = start.is_some() || end.is_some() || {
                let formulas = self.formulas.borrow();
                let tables = self.tables.borrow();
                formulas
                    .get(formulas.partition_point(|item| item.to <= from))
                    .is_some_and(|item| item.from < to)
                    || tables
                        .get(tables.partition_point(|item| item.to <= from))
                        .is_some_and(|item| item.from < to)
            };
            if !has_hidden {
                return false;
            }
            if let Some((start, _)) = start {
                from = start;
            }
            if let Some((_, end)) = end {
                to = end;
            }
            let text =
                gtk::gtk_text_buffer_get_text(self.buffer, &self.iter(from), &self.iter(to), 1);
            if !text.is_null() {
                gdk::gdk_clipboard_set_text(gtk::gtk_widget_get_clipboard(self.view.cast()), text);
                glib_sys::g_free(text.cast());
                return true;
            }
            false
        }
    }

    fn attachment_at(&self, offset: usize) -> Option<TextRange> {
        let formulas = self.formulas.borrow();
        let tables = self.tables.borrow();
        formulas
            .get(formulas.partition_point(|item| item.to <= offset))
            .filter(|item| item.from <= offset)
            .map(|item| (item.from, item.to))
            .or_else(|| {
                tables
                    .get(tables.partition_point(|item| item.to <= offset))
                    .filter(|item| item.from <= offset)
                    .map(|item| (item.from, item.to))
            })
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
            gtk::gtk_text_tag_set_priority(self.link, max);
            gtk::gtk_text_tag_set_priority(self.found, max);
            gtk::gtk_text_tag_set_priority(self.current, max);
            for &hit in &find.hits {
                self.apply(self.found, hit);
            }
            if let Some(&hit) = find.hits.get(find.current) {
                self.apply(self.current, hit);
                if reveal {
                    self.reveal(self.attachment_at(hit.0).map_or(hit.0, |range| range.0));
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
                    self.reveal(self.attachment_at(hit.0).map_or(hit.0, |range| range.0));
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

/// Counts depth by nesting. Names in code carry their indentation, and headings can start below
/// level 1, but the sidebar only opens entries under one at depth 0.
fn nested(mut entries: Vec<OutlineEntry>) -> Vec<OutlineEntry> {
    let mut open = Vec::new();
    for entry in &mut entries {
        while open.last().is_some_and(|&depth| depth >= entry.depth) {
            open.pop();
        }
        open.push(std::mem::replace(&mut entry.depth, open.len()));
    }
    entries
}

unsafe extern "C" fn append_blocks(data: *mut c_void) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let flow = &shell.reader.flow;
        let theme = theme(shell);
        for _ in 0..32 {
            let block = flow.parts.borrow_mut().pop_front();
            let Some(block) = block else { break };
            flow.block(shell, block, theme);
        }
        let pending = flow
            .pending_link
            .borrow()
            .as_deref()
            .and_then(|target| flow.links.borrow().destination(target));
        if let Some(offset) = pending {
            flow.pending_link.replace(None);
            flow.jump(offset);
        }
        flow.picture_viewport(shell);
        if !flow.parts.borrow().is_empty() {
            return 1;
        }
        let mut headings = flow.headings.borrow().clone();
        if headings.iter().any(|(order, _)| order.is_some()) {
            headings.sort_by_key(|(order, _)| order.unwrap_or(usize::MAX));
        }
        shell.reader.sidebar.set_flow_outline(
            nested(headings.into_iter().map(|(_, entry)| entry).collect()),
            flow.code.get(),
        );
        shell.reader.sidebar.follow(flow.top_offset());
        let table = gtk::gtk_text_buffer_get_tag_table(flow.buffer);
        gtk::gtk_text_tag_set_priority(flow.link, gtk::gtk_text_tag_table_get_size(table) - 1);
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
        shell.reader.flow.picture_viewport(shell);
    }
}

unsafe extern "C" fn resized(_: *mut gtk::GtkDrawingArea, _: i32, _: i32, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.flow.resize();
        shell.reader.flow.picture_viewport(shell);
    }
}

unsafe extern "C" fn copy(view: *mut gtk::GtkTextView, data: *mut c_void) {
    unsafe {
        if (*data.cast::<Shell>()).reader.flow.copy() {
            gobject_sys::g_signal_stop_emission_by_name(view.cast(), c"copy-clipboard".as_ptr());
        }
    }
}

unsafe extern "C" fn decode_picture(data: *mut c_void) -> i32 {
    unsafe {
        let flow = &(*data.cast::<Shell>()).reader.flow;
        if flow.pictures.borrow_mut().decode_one() {
            1
        } else {
            flow.picture_idle.set(0);
            0
        }
    }
}

unsafe extern "C" fn pressed(
    _: *mut gtk::GtkGestureClick,
    n: i32,
    x: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe {
        let flow = &(*data.cast::<Shell>()).reader.flow;
        flow.press.set(if n == 1 {
            flow.offset_at(x, y)
                .filter(|&at| flow.links.borrow().at(at).is_some())
                .map(|at| (x, y, at))
        } else {
            None
        });
    }
}

unsafe extern "C" fn released(
    _: *mut gtk::GtkGestureClick,
    _: i32,
    x: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let flow = &shell.reader.flow;
        if let Some((px, py, at)) = flow.press.take()
            && (x - px).abs() < 4.
            && (y - py).abs() < 4.
            && flow.offset_at(x, y) == Some(at)
        {
            let link = flow.links.borrow().at(at);
            if let Some(link) = link {
                flow.open_link(shell, link);
            }
        }
    }
}

unsafe extern "C" fn hover_link(
    _: *mut gtk::GtkEventControllerMotion,
    x: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe {
        let flow = &(*data.cast::<Shell>()).reader.flow;
        let name = if flow
            .offset_at(x, y)
            .is_some_and(|at| flow.links.borrow().at(at).is_some())
        {
            c"pointer".as_ptr()
        } else {
            ptr::null()
        };
        gtk::gtk_widget_set_cursor_from_name(flow.view.cast(), name);
    }
}

unsafe extern "C" fn leave_link(_: *mut gtk::GtkEventControllerMotion, data: *mut c_void) {
    unsafe {
        gtk::gtk_widget_set_cursor_from_name(
            (*data.cast::<Shell>()).reader.flow.view.cast(),
            ptr::null(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_start_at_depth_zero() {
        // A module, a type and its method indented by tabs, then a second module.
        let entries = [1, 5, 9, 5, 1].map(|depth| OutlineEntry {
            title: String::new(),
            page: Some(0),
            depth,
        });
        let depths: Vec<_> = nested(entries.into())
            .iter()
            .map(|entry| entry.depth)
            .collect();
        assert_eq!(depths, [0, 1, 2, 1, 0]);
    }
}
