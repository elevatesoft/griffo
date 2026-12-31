use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    ffi::{CString, c_void},
    ptr,
};

use cairo_sys as cairo;
use gtk4_sys as gtk;
use pango_sys as pango;

use crate::{
    document::{OutlineEntry, Raster, Theme},
    outline::Outline,
    reader::{motion::Spring, render::THUMB_CACHE, sidebar::PagesSelection, worker::RenderKey},
};

use super::{
    super::{icons, x11},
    Shell, connect, css,
    pdf::Image,
    theme,
};

const WIDTH: i32 = 240;
const ROW: i32 = 235;
const THUMB_WIDTH: f64 = 152.;
const THUMB_HEIGHT: f64 = 196.;

#[derive(Default)]
struct Slide {
    spring: Spring,
    last: i64,
    tick: u32,
    /// The window's width without the sidebar.
    page: i32,
    /// How far an X11 window moved left to keep its page still.
    moved: i32,
}

struct Heading {
    entry: usize,
    slot: Option<usize>,
    row: *mut gtk::GtkWidget,
}

pub(crate) struct Sidebar {
    /// Clips the panel while it slides in from the left edge.
    holder: *mut gtk::GtkWidget,
    space: *mut gtk::GtkWidget,
    panel: *mut gtk::GtkWidget,
    /// The part of the divider that crosses the strip.
    pub divider: *mut gtk::GtkWidget,
    pub button: *mut gtk::GtkWidget,
    pages: *mut gtk::GtkStringList,
    contents: *mut gtk::GtkListBox,
    tabs: *mut gtk::GtkWidget,
    page_tab: *mut gtk::GtkWidget,
    contents_tab: *mut gtk::GtkWidget,
    page_view: *mut gtk::GtkWidget,
    outline_view: *mut gtk::GtkWidget,
    page_factory: *mut gtk::GtkListItemFactory,
    outline: RefCell<Option<Outline>>,
    headings: RefCell<Vec<Heading>>,
    heading: Cell<Option<usize>>,
    slide: RefCell<Slide>,
    bound: RefCell<BTreeMap<usize, *mut gtk::GtkWidget>>,
    selected: RefCell<PagesSelection>,
    cache: RefCell<VecDeque<(RenderKey, Option<Image>)>>,
    showing_outline: Cell<bool>,
}

impl Sidebar {
    pub unsafe fn new(parent: *mut gtk::GtkWidget) -> Self {
        unsafe {
            let panel = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
            css(panel, c"reader-sidebar");
            let holder = gtk::gtk_overlay_new();
            let space = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
            gtk::gtk_overlay_set_child(holder.cast(), space);
            gtk::gtk_overlay_add_overlay(holder.cast(), panel);
            gtk::gtk_widget_set_overflow(holder, gtk::GTK_OVERFLOW_HIDDEN);
            gtk::gtk_widget_set_visible(holder, 0);
            gtk::gtk_box_append(parent.cast(), holder);
            let divider = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
            css(divider, c"divider");
            gtk::gtk_widget_set_can_target(divider, 0);
            gtk::gtk_widget_set_visible(divider, 0);
            let button = gtk::gtk_button_new();
            gtk::gtk_button_set_child(button.cast(), icons::new(icons::Icon::Sidebar, 24, 24));
            css(button, c"theme");
            super::super::label(button, c"Show sidebar");
            gtk::gtk_actionable_set_action_name(button.cast(), c"win.sidebar".as_ptr());
            gtk::gtk_widget_set_visible(button, 0);
            let tabs = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 16);
            css(tabs, c"reader-tabs");
            let page_tab = gtk::gtk_button_new_with_label(c"Pages".as_ptr());
            let contents_tab = gtk::gtk_button_new_with_label(c"Contents".as_ptr());
            gtk::gtk_box_append(tabs.cast(), page_tab);
            gtk::gtk_box_append(tabs.cast(), contents_tab);
            gtk::gtk_box_append(panel.cast(), tabs);
            let (pages, page_view, page_factory) = pages(panel);
            let contents = gtk::gtk_list_box_new();
            gtk::gtk_list_box_set_selection_mode(contents.cast(), gtk::GTK_SELECTION_NONE);
            gtk::gtk_list_box_set_activate_on_single_click(contents.cast(), 0);
            super::super::label(contents, c"Contents");
            let outline_view = scrolled(panel, contents);
            let contents = contents.cast();
            Self {
                holder,
                space,
                panel,
                divider,
                button,
                pages,
                contents,
                tabs,
                page_tab,
                contents_tab,
                page_view,
                outline_view,
                page_factory,
                outline: RefCell::default(),
                headings: RefCell::default(),
                heading: Cell::default(),
                slide: RefCell::default(),
                bound: RefCell::default(),
                selected: RefCell::default(),
                cache: RefCell::default(),
                showing_outline: Cell::new(false),
            }
        }
    }

    pub unsafe fn connect(&self, shell: *mut Shell) {
        unsafe {
            for tab in [self.page_tab, self.contents_tab] {
                gtk::gtk_widget_set_focus_on_click(tab, 0);
                connect!(tab, c"clicked", tab_clicked, shell);
                pressed(tab, tab_pressed, shell);
            }
            connect!(self.holder, c"get-child-position", panel_position, shell);
            connect!(self.page_factory, c"setup", page_setup, shell);
            connect!(self.page_factory, c"bind", page_bind, shell);
            connect!(self.page_factory, c"unbind", page_unbind, shell);
            connect!(
                gtk::gtk_scrolled_window_get_child(self.page_view.cast()),
                c"activate",
                page_activate,
                shell
            );
            connect!(self.contents, c"row-activated", heading_activate, shell);
            pressed(self.contents.cast(), heading_pressed, shell);
            connect!(
                gtk::gtk_scrolled_window_get_vadjustment(self.page_view.cast()),
                c"value-changed",
                scroll_changed,
                shell
            );
        }
    }

    pub unsafe fn reset(&self, pages: usize) {
        unsafe {
            self.cache.borrow_mut().clear();
            *self.selected.borrow_mut() = PagesSelection::default();
            self.selected.borrow_mut().set_count(pages);
            self.set_outline(Vec::new());
            let rows: Vec<_> = (1..=pages)
                .map(|n| CString::new(n.to_string()).unwrap())
                .collect();
            replace(self.pages, &rows);
            self.showing_outline.set(false);
            self.sync();
        }
    }

    pub unsafe fn set_outline(&self, entries: Vec<OutlineEntry>) {
        unsafe {
            self.clear_headings();
            self.outline
                .replace((!entries.is_empty()).then(|| Outline::new(entries)));
            self.heading.set(None);
            self.place();
            self.sync();
        }
    }

    unsafe fn clear_headings(&self) {
        for heading in self.headings.take() {
            unsafe { gtk::gtk_list_box_remove(self.contents, heading.row) }
        }
    }

    /// Shows the chapters, and the sections of the current one.
    unsafe fn place(&self) {
        unsafe {
            let outline = self.outline.borrow();
            let Some(outline) = outline.as_ref() else {
                return;
            };
            let rows = outline.rows(self.heading.get(), Some);
            let same = {
                let placed = self.headings.borrow();
                placed.len() == rows.len()
                    && placed
                        .iter()
                        .zip(&rows)
                        .all(|(old, new)| old.entry == new.entry)
            };
            if !same {
                let focused = gtk::gtk_widget_get_focus_child(self.contents.cast());
                let focused = self
                    .headings
                    .borrow()
                    .iter()
                    .find(|heading| !focused.is_null() && heading.row == focused)
                    .map(|heading| heading.entry);
                self.clear_headings();
                let mut columns = [24, 36, 36];
                for row in &rows {
                    if let Some(number) = &row.number {
                        let column = &mut columns[row.level.min(2)];
                        *column = (*column).max(number_width(self.contents.cast(), number) + 6);
                    }
                }
                let mut placed = Vec::with_capacity(rows.len());
                for (index, row) in rows.into_iter().enumerate() {
                    let widget = heading_row(&row, &columns, row.part && index > 0);
                    gtk::gtk_list_box_append(self.contents, widget);
                    if Some(row.entry) == focused {
                        gtk::gtk_widget_grab_focus(widget);
                    }
                    placed.push(Heading {
                        entry: row.entry,
                        slot: row.slot,
                        row: widget,
                    });
                }
                self.headings.replace(placed);
            }
            for heading in self.headings.borrow().iter() {
                let current = Some(heading.entry) == self.heading.get();
                mark(heading.row, current);
                gtk::gtk_accessible_update_state(
                    heading.row.cast(),
                    gtk::GTK_ACCESSIBLE_STATE_SELECTED,
                    i32::from(current),
                    -1_i32,
                );
            }
        }
    }

    /// Follows the document to the heading at or before `slot`.
    pub unsafe fn follow(&self, slot: usize) {
        let current = self
            .outline
            .borrow()
            .as_ref()
            .and_then(|outline| outline.at_page(slot, Some));
        if current != self.heading.get() {
            self.heading.set(current);
            unsafe { self.place() }
        }
    }

    unsafe fn choose(&self, shell: &Shell, row: *mut gtk::GtkWidget) {
        let chosen = self
            .headings
            .borrow()
            .iter()
            .find(|heading| heading.row == row)
            .map(|heading| (heading.entry, heading.slot));
        if let Some((entry, Some(slot))) = chosen {
            unsafe {
                shell.reader.jump(shell, slot);
                self.heading.set(Some(entry));
                self.place();
            }
        }
    }

    unsafe fn sync(&self) {
        unsafe {
            let pages = gio_sys::g_list_model_get_n_items(self.pages.cast()) != 0;
            let contents = self.outline.borrow().is_some();
            let outline = contents && (!pages || self.showing_outline.get());
            self.showing_outline.set(outline);
            gtk::gtk_widget_set_visible(self.button, i32::from(pages || contents));
            let tabs = pages && contents;
            gtk::gtk_widget_set_visible(self.tabs, i32::from(tabs));
            gtk::gtk_widget_set_visible(self.page_view, i32::from(pages && !outline));
            gtk::gtk_widget_set_visible(self.outline_view, i32::from(outline));
            if tabs {
                css(self.panel, c"tabbed");
            } else {
                gtk::gtk_widget_remove_css_class(self.panel, c"tabbed".as_ptr());
            }
            mark(self.page_tab, !outline);
            mark(self.contents_tab, outline);
        }
    }

    fn inset(&self) -> i32 {
        self.slide.borrow().spring.at.round() as i32
    }

    fn open(&self) -> bool {
        self.slide.borrow().spring.goal > 0.
    }

    unsafe fn arrange(&self) {
        unsafe {
            let inset = self.inset();
            gtk::gtk_widget_set_size_request(self.space, inset, -1);
            gtk::gtk_widget_set_visible(self.holder, i32::from(inset > 0));
            gtk::gtk_widget_set_visible(self.divider, i32::from(inset > 0));
            gtk::gtk_widget_queue_allocate(self.holder);
            let strip = gtk::gtk_widget_get_parent(self.divider);
            if !strip.is_null() {
                gtk::gtk_widget_queue_allocate(strip);
            }
        }
    }

    pub fn divider_x(&self) -> i32 {
        self.inset() - 1
    }

    pub unsafe fn toggle(&self, shell: &Shell) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.button) == 0 {
                return;
            }
            let open = !self.open();
            shell.finish_reveal();
            {
                let mut slide = self.slide.borrow_mut();
                if slide.tick == 0 {
                    let inset = slide.spring.at.round() as i32;
                    slide.page = gtk::gtk_widget_get_width(shell.scene) - inset;
                }
                slide.spring.goal = if open { f64::from(WIDTH) } else { 0. };
            }
            self.name_button(open);
            // An X11 window has to move as it grows, and the two only stay together in one step.
            let x11 = x11::is_x11(shell.window.cast());
            if x11 && shell.floating() {
                let shift = if open {
                    let moved = x11::shift_left(shell.window, WIDTH);
                    self.slide.borrow_mut().moved = moved;
                    -moved
                } else {
                    std::mem::take(&mut self.slide.borrow_mut().moved)
                };
                self.advance(shell, f64::INFINITY);
                x11::shift(shell.window, shift);
            } else if x11 || shell.reduced() {
                self.advance(shell, f64::INFINITY);
            } else if self.slide.borrow().tick == 0 {
                let tick = gtk::gtk_widget_add_tick_callback(
                    shell.scene,
                    Some(slide_tick),
                    ptr::from_ref(shell).cast_mut().cast(),
                    None,
                );
                let mut slide = self.slide.borrow_mut();
                slide.last = 0;
                slide.tick = tick;
            }
            if open {
                self.reveal_current();
            }
            shell.reader.pump(shell);
        }
    }

    unsafe fn name_button(&self, open: bool) {
        let name = if open {
            c"Hide sidebar"
        } else {
            c"Show sidebar"
        };
        unsafe { super::super::label(self.button, name) }
    }

    /// Another document starts without a sidebar, as on the Mac.
    pub unsafe fn close(&self, shell: &Shell) {
        unsafe {
            let moved = {
                let mut slide = self.slide.borrow_mut();
                slide.spring = Spring::default();
                std::mem::take(&mut slide.moved)
            };
            self.arrange();
            self.name_button(false);
            if shell.floating() {
                x11::shift(shell.window, moved);
            }
        }
    }

    unsafe fn advance(&self, shell: &Shell, seconds: f64) -> bool {
        unsafe {
            let before = self.inset();
            let moving = self.slide.borrow_mut().spring.advance(seconds);
            let after = self.inset();
            if shell.floating() && after != before {
                let width = self.slide.borrow().page + after;
                let height = gtk::gtk_widget_get_height(shell.scene);
                gtk::gtk_window_set_default_size(shell.window, width, height);
            }
            self.arrange();
            if !moving {
                shell.reader.pump(shell);
            }
            moving
        }
    }

    unsafe fn reveal_current(&self) {
        unsafe {
            if gio_sys::g_list_model_get_n_items(self.pages.cast()) != 0 {
                let view = gtk::gtk_scrolled_window_get_child(self.page_view.cast());
                gtk::gtk_list_view_scroll_to(
                    view.cast(),
                    self.selected.borrow().current as u32,
                    gtk::GTK_LIST_SCROLL_NONE,
                    ptr::null_mut(),
                );
            }
        }
    }

    pub unsafe fn current(&self, slot: usize) {
        unsafe { self.follow(slot) }
        let before = {
            let mut selected = self.selected.borrow_mut();
            if selected.current == slot && !selected.selected.is_empty() {
                return;
            }
            let before = std::mem::replace(&mut selected.current, slot);
            selected.select(slot, false);
            before
        };
        unsafe {
            self.draw_slot(before);
            self.draw_slot(slot);
            if self.open() {
                self.reveal_current();
            }
        }
    }

    unsafe fn draw_slot(&self, slot: usize) {
        if let Some(widget) = self.bound.borrow().get(&slot) {
            unsafe {
                mark(
                    gtk::gtk_widget_get_next_sibling(*widget),
                    self.selected.borrow().current == slot,
                );
                gtk::gtk_widget_queue_draw(*widget)
            }
        }
    }

    pub unsafe fn redraw(&self) {
        for &widget in self.bound.borrow().values() {
            unsafe { gtk::gtk_widget_queue_draw(widget) }
        }
    }

    pub unsafe fn next(&self, scale: f64, theme: Theme) -> Option<RenderKey> {
        unsafe {
            if !self.open() || self.showing_outline.get() {
                return None;
            }
            let adjustment = gtk::gtk_scrolled_window_get_vadjustment(self.page_view.cast());
            let y = gtk::gtk_adjustment_get_value(adjustment);
            let h = gtk::gtk_adjustment_get_page_size(adjustment);
            let pitch = f64::from(ROW);
            let first = (y / pitch).floor() as usize;
            let limit = ((y + h) / pitch).ceil() as usize;
            let cache = self.cache.borrow();
            self.bound
                .borrow()
                .range(first..limit.saturating_add(1))
                .find_map(|(&page, _)| {
                    let key = RenderKey {
                        page,
                        width: (THUMB_WIDTH * scale).ceil() as u32,
                        theme,
                    };
                    (!cache.iter().any(|(cached, _)| *cached == key)).then_some(key)
                })
        }
    }

    pub fn receive(&self, key: RenderKey, result: Option<Raster>) {
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= THUMB_CACHE {
            cache.pop_front();
        }
        cache.push_back((key, result.and_then(Image::new)));
        unsafe { self.draw_slot(key.page) }
    }
}

unsafe fn scrolled(parent: *mut gtk::GtkWidget, child: *mut gtk::GtkWidget) -> *mut gtk::GtkWidget {
    unsafe {
        let scroll = gtk::gtk_scrolled_window_new();
        css(scroll, c"reader-side-scroll");
        gtk::gtk_scrolled_window_set_policy(
            scroll.cast(),
            gtk::GTK_POLICY_NEVER,
            gtk::GTK_POLICY_AUTOMATIC,
        );
        gtk::gtk_scrolled_window_set_child(scroll.cast(), child);
        gtk::gtk_widget_set_vexpand(scroll, 1);
        gtk::gtk_box_append(parent.cast(), scroll);
        scroll
    }
}

unsafe fn pages(
    parent: *mut gtk::GtkWidget,
) -> (
    *mut gtk::GtkStringList,
    *mut gtk::GtkWidget,
    *mut gtk::GtkListItemFactory,
) {
    unsafe {
        let model = gtk::gtk_string_list_new(ptr::null());
        let selection = gtk::gtk_no_selection_new(model.cast());
        let factory = gtk::gtk_signal_list_item_factory_new();
        let view = gtk::gtk_list_view_new(selection.cast(), factory);
        gtk::gtk_list_view_set_single_click_activate(view.cast(), 1);
        super::super::label(view, c"Pages");
        (model, scrolled(parent, view), factory)
    }
}

unsafe fn mark(widget: *mut gtk::GtkWidget, current: bool) {
    unsafe {
        if current {
            css(widget, c"current");
        } else {
            gtk::gtk_widget_remove_css_class(widget, c"current".as_ptr());
        }
    }
}

unsafe fn pressed(
    widget: *mut gtk::GtkWidget,
    handler: unsafe extern "C" fn(*mut gtk::GtkGestureClick, i32, f64, f64, *mut c_void),
    shell: *mut Shell,
) {
    unsafe {
        let click = gtk::gtk_gesture_click_new();
        gtk::gtk_event_controller_set_propagation_phase(click.cast(), gtk::GTK_PHASE_CAPTURE);
        connect!(click, c"pressed", handler, shell);
        gtk::gtk_widget_add_controller(widget, click.cast());
    }
}

unsafe fn number_width(widget: *mut gtk::GtkWidget, number: &str) -> i32 {
    unsafe {
        let layout = gtk::gtk_widget_create_pango_layout(widget, ptr::null());
        // Outline numbers hold only digits and dots.
        let markup = CString::new(format!("<span weight='600'>{number}</span>")).unwrap();
        pango::pango_layout_set_markup(layout, markup.as_ptr(), -1);
        let mut width = 0;
        pango::pango_layout_get_pixel_size(layout, &mut width, ptr::null_mut());
        gobject_sys::g_object_unref(layout.cast());
        width
    }
}

unsafe fn heading_row(
    row: &crate::outline::Row,
    columns: &[i32; 3],
    gap: bool,
) -> *mut gtk::GtkWidget {
    unsafe {
        let level = row.level.min(2);
        let line = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
        css(line, c"outline-heading");
        gtk::gtk_widget_set_margin_start(line, 20 + columns[..level].iter().sum::<i32>());
        if gap {
            gtk::gtk_widget_set_margin_top(line, 13);
        }
        if let Some(number) = &row.number {
            let number = CString::new(number.as_str()).unwrap_or_default();
            let label = gtk::gtk_label_new(number.as_ptr());
            gtk::gtk_label_set_xalign(label.cast(), 0.);
            gtk::gtk_widget_set_valign(label, gtk::GTK_ALIGN_START);
            gtk::gtk_widget_set_size_request(label, columns[level], -1);
            gtk::gtk_box_append(line.cast(), label);
        }
        let title = CString::new(row.title.replace('\0', "�")).unwrap();
        let label = gtk::gtk_label_new(title.as_ptr());
        gtk::gtk_label_set_xalign(label.cast(), 0.);
        gtk::gtk_label_set_wrap(label.cast(), 1);
        gtk::gtk_label_set_wrap_mode(label.cast(), pango::PANGO_WRAP_WORD_CHAR);
        gtk::gtk_widget_set_hexpand(label, 1);
        gtk::gtk_box_append(line.cast(), label);
        let item = gtk::gtk_list_box_row_new();
        gtk::gtk_list_box_row_set_child(item.cast(), line);
        gtk::gtk_list_box_row_set_activatable(item.cast(), i32::from(row.slot.is_some()));
        super::super::label(item, &title);
        item
    }
}

unsafe fn replace(model: *mut gtk::GtkStringList, rows: &[CString]) {
    unsafe {
        let data: Vec<_> = rows
            .iter()
            .map(|s| s.as_ptr())
            .chain([ptr::null()])
            .collect();
        gtk::gtk_string_list_splice(
            model,
            0,
            gio_sys::g_list_model_get_n_items(model.cast()),
            data.as_ptr(),
        );
    }
}

unsafe extern "C" fn page_setup(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    data: *mut c_void,
) {
    unsafe {
        let column = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        gtk::gtk_widget_set_size_request(column, -1, ROW);
        let canvas = gtk::gtk_drawing_area_new();
        gtk::gtk_widget_set_hexpand(canvas, 1);
        gtk::gtk_drawing_area_set_content_height(canvas.cast(), 204);
        gtk::gtk_drawing_area_set_draw_func(canvas.cast(), Some(draw_thumbnail), data, None);
        let label = gtk::gtk_label_new(ptr::null());
        css(label, c"page-number");
        gtk::gtk_box_append(column.cast(), canvas);
        gtk::gtk_box_append(column.cast(), label);
        gtk::gtk_list_item_set_child(item, column);
    }
}

unsafe extern "C" fn page_bind(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let row = gtk::gtk_list_item_get_child(item);
        let canvas = gtk::gtk_widget_get_first_child(row);
        let slot = gtk::gtk_list_item_get_position(item) as usize;
        gobject_sys::g_object_set_data(
            canvas.cast(),
            c"griffo-thumb".as_ptr(),
            (slot + 1) as *mut c_void,
        );
        let s = gtk::gtk_string_object_get_string(gtk::gtk_list_item_get_item(item).cast());
        gtk::gtk_label_set_text(gtk::gtk_widget_get_last_child(row).cast(), s);
        shell.reader.sidebar.bound.borrow_mut().insert(slot, canvas);
        shell.reader.sidebar.draw_slot(slot);
        shell.reader.pump(shell);
    }
}

unsafe extern "C" fn page_unbind(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    data: *mut c_void,
) {
    unsafe {
        let canvas = gtk::gtk_widget_get_first_child(gtk::gtk_list_item_get_child(item));
        let slot = gobject_sys::g_object_get_data(canvas.cast(), c"griffo-thumb".as_ptr()) as usize;
        if slot > 0 {
            (*data.cast::<Shell>())
                .reader
                .sidebar
                .bound
                .borrow_mut()
                .remove(&(slot - 1));
            gobject_sys::g_object_set_data(
                canvas.cast(),
                c"griffo-thumb".as_ptr(),
                ptr::null_mut(),
            );
        }
    }
}

unsafe extern "C" fn page_activate(_: *mut gtk::GtkListView, row: u32, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.jump(shell, row as usize);
    }
}

unsafe extern "C" fn heading_activate(
    _: *mut gtk::GtkListBox,
    row: *mut gtk::GtkListBoxRow,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.sidebar.choose(shell, row.cast());
    }
}

unsafe extern "C" fn heading_pressed(
    _: *mut gtk::GtkGestureClick,
    _: i32,
    _: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        gtk::gtk_window_set_focus_visible(shell.window, 0);
        let row = gtk::gtk_list_box_get_row_at_y(sidebar.contents, y as i32);
        if !row.is_null() {
            sidebar.choose(shell, row.cast());
        }
    }
}

unsafe extern "C" fn panel_position(
    holder: *mut gtk::GtkOverlay,
    _: *mut gtk::GtkWidget,
    allocation: *mut gtk::GtkAllocation,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        *allocation = gtk::GtkAllocation {
            x: shell.reader.sidebar.inset() - WIDTH,
            y: 0,
            width: WIDTH,
            height: gtk::gtk_widget_get_height(holder.cast()),
        };
        1
    }
}

unsafe extern "C" fn slide_tick(
    _: *mut gtk::GtkWidget,
    clock: *mut gdk4_sys::GdkFrameClock,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        let now = gdk4_sys::gdk_frame_clock_get_frame_time(clock);
        let last = std::mem::replace(&mut sidebar.slide.borrow_mut().last, now);
        let seconds = if shell.reduced() {
            f64::INFINITY
        } else if last == 0 {
            1. / 60.
        } else {
            (now - last) as f64 / 1_000_000.
        };
        if sidebar.advance(shell, seconds) {
            return 1;
        }
        sidebar.slide.borrow_mut().tick = 0;
        0
    }
}

unsafe extern "C" fn scroll_changed(_: *mut gtk::GtkAdjustment, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.pump(shell);
    }
}

unsafe extern "C" fn tab_pressed(
    click: *mut gtk::GtkGestureClick,
    _: i32,
    _: f64,
    _: f64,
    data: *mut c_void,
) {
    unsafe {
        tab_clicked(
            gtk::gtk_event_controller_get_widget(click.cast()).cast(),
            data,
        )
    }
}

unsafe extern "C" fn tab_clicked(button: *mut gtk::GtkButton, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        sidebar
            .showing_outline
            .set(button.cast() == sidebar.contents_tab);
        sidebar.sync();
        shell.reader.pump(shell);
    }
}

unsafe extern "C" fn draw_thumbnail(
    canvas: *mut gtk::GtkDrawingArea,
    cr: *mut cairo::cairo_t,
    width: i32,
    _: i32,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        let n = gobject_sys::g_object_get_data(canvas.cast(), c"griffo-thumb".as_ptr()) as usize;
        let Some(slot) = n.checked_sub(1) else { return };
        let theme = theme(shell);
        let dark = theme == Theme::Dark;
        let current = sidebar.selected.borrow().current == slot;
        // The divider takes the sidebar's last pixel.
        let x = (f64::from(width) + 1. - THUMB_WIDTH) / 2.;
        let gray = if current {
            if dark { 230. / 255. } else { 0. }
        } else if dark {
            86. / 255.
        } else {
            200. / 255.
        };
        let border = if current { 2. } else { 1. };
        cairo::cairo_rectangle(cr, x, 8., THUMB_WIDTH, THUMB_HEIGHT);
        cairo::cairo_clip(cr);
        if let Some((_, Some(image))) = sidebar
            .cache
            .borrow()
            .iter()
            .rev()
            .find(|(key, _)| key.page == slot && key.theme == theme)
        {
            image.draw(
                cr,
                image.thumbnail(
                    x + border,
                    8. + border,
                    THUMB_WIDTH - border * 2.,
                    THUMB_HEIGHT - border * 2.,
                ),
            );
        }
        cairo::cairo_set_source_rgb(cr, gray, gray, gray);
        cairo::cairo_set_line_width(cr, border * 2.);
        cairo::cairo_rectangle(cr, x, 8., THUMB_WIDTH, THUMB_HEIGHT);
        cairo::cairo_stroke(cr);
    }
}
