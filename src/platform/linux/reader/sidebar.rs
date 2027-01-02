use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{CString, c_void},
    ptr,
    time::{Duration, Instant},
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
const FOOTER: i32 = 72;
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

/// "2 pages deleted" and Undo, which slide up from the bottom.
struct Footer {
    holder: *mut gtk::GtkWidget,
    space: *mut gtk::GtkWidget,
    label: *mut gtk::GtkWidget,
    spring: RefCell<Spring>,
    last: Cell<i64>,
    tick: Cell<u32>,
    timer: Cell<u32>,
    /// Where the page list stood, and how far the last step may have moved it.
    place: Cell<(f64, f64)>,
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
    /// The source page in each slot. Empty for a document without pages.
    indices: RefCell<Vec<usize>>,
    /// The outline still belongs to the file this one was saved from.
    stale: Cell<bool>,
    deletable: Cell<bool>,
    pub selected: RefCell<PagesSelection>,
    pub targeted: RefCell<BTreeSet<usize>>,
    menu: *mut gtk::GtkWidget,
    menu_items: *mut gio_sys::GMenu,
    /// After a deletion the next page shows no icon until the pointer moves.
    quiet: Cell<Option<Instant>>,
    pointer: Cell<(f64, f64)>,
    /// A page was clicked with Ctrl or Shift, which GTK takes for keyboard focus on release.
    held: Cell<bool>,
    footer: Footer,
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
            let footer = footer(panel);
            let menu_items = gio_sys::g_menu_new();
            let menu = gtk::gtk_popover_menu_new_from_model(menu_items.cast());
            css(menu, c"delete-menu");
            gtk::gtk_popover_set_has_arrow(menu.cast(), 0);
            gtk::gtk_popover_set_position(menu.cast(), gtk::GTK_POS_BOTTOM);
            gtk::gtk_widget_set_halign(menu, gtk::GTK_ALIGN_START);
            gtk::gtk_widget_set_parent(menu, panel);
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
                indices: RefCell::default(),
                stale: Cell::default(),
                deletable: Cell::default(),
                selected: RefCell::default(),
                targeted: RefCell::default(),
                menu,
                menu_items,
                quiet: Cell::default(),
                pointer: Cell::default(),
                held: Cell::default(),
                footer,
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
            connect!(
                self.footer.holder,
                c"get-child-position",
                footer_position,
                shell
            );
            let keys = gtk::gtk_event_controller_key_new();
            gtk::gtk_event_controller_set_propagation_phase(keys, gtk::GTK_PHASE_CAPTURE);
            connect!(keys, c"key-pressed", page_key, shell);
            gtk::gtk_widget_add_controller(self.page_view, keys);
            connect!(
                (*shell).window,
                c"notify::focus-visible",
                focus_shown,
                shell
            );
            connect!(self.menu, c"closed", menu_closed, shell);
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
            self.quiet.set(None);
            self.set_deletable(false);
            self.set_outline(Vec::new());
            self.set_pages((0..pages).collect());
            self.showing_outline.set(false);
            self.sync();
        }
    }

    /// Shows these source pages. The list only grows or shrinks at its end, so it stays put.
    pub unsafe fn set_pages(&self, indices: Vec<usize>) {
        unsafe {
            let (before, count) = (self.count(), indices.len());
            self.indices.replace(indices);
            self.selected.borrow_mut().set_count(count);
            let rows: Vec<_> = (before + 1..=count)
                .map(|n| CString::new(n.to_string()).unwrap())
                .collect();
            let added: Vec<_> = rows
                .iter()
                .map(|row| row.as_ptr())
                .chain([ptr::null()])
                .collect();
            gtk::gtk_string_list_splice(
                self.pages,
                before.min(count) as u32,
                before.saturating_sub(count) as u32,
                added.as_ptr(),
            );
            self.dress();
            self.redraw();
            self.place();
        }
    }

    /// Moves to the saved file, where the pages left have new numbers.
    pub unsafe fn reopen(&self, count: usize) {
        unsafe {
            let before = self.indices.replace((0..count).collect());
            let cache = self.cache.take();
            self.cache
                .borrow_mut()
                .extend(cache.into_iter().filter_map(|(key, image)| {
                    let page = before.binary_search(&key.page).ok()?;
                    Some((RenderKey { page, ..key }, image))
                }));
            self.stale.set(true);
            self.set_deletable(false);
            self.quiet();
        }
    }

    pub fn count(&self) -> usize {
        self.indices.borrow().len()
    }

    fn slot_of(&self, page: usize) -> Option<usize> {
        let indices = self.indices.borrow();
        if indices.is_empty() {
            Some(page)
        } else {
            indices.binary_search(&page).ok()
        }
    }

    pub unsafe fn set_deletable(&self, deletable: bool) {
        if self.deletable.replace(deletable) != deletable {
            unsafe { self.dress() }
        }
    }

    pub unsafe fn clear_selection(&self) {
        if !self.selected.borrow().selected.is_empty() {
            self.selected.borrow_mut().selected.clear();
            unsafe { self.dress() }
        }
    }

    fn delete_label(&self, slot: usize) -> Option<CString> {
        let count = self.count();
        let targets = self.selected.borrow().targets(slot).len();
        (self.deletable.get() && slot < count && targets < count).then(|| {
            CString::new(if targets == 1 {
                "Delete Page".into()
            } else {
                format!("Delete {targets} Pages")
            })
            .unwrap()
        })
    }

    /// Brings the rows on screen in line with the selection and what can be deleted.
    unsafe fn dress(&self) {
        unsafe {
            for (&slot, &row) in self.bound.borrow().iter() {
                let (number, trash) = row_parts(row);
                let (current, selected) = {
                    let pages = self.selected.borrow();
                    (pages.current == slot, pages.selected.contains(&slot))
                };
                mark(number, current);
                set_class(row, c"selected", selected);
                let name = self.delete_label(slot);
                set_class(row, c"deletable", name.is_some());
                gtk::gtk_widget_set_visible(trash, i32::from(name.is_some()));
                if let Some(name) = name {
                    super::super::label(trash, &name);
                }
                gtk::gtk_widget_queue_draw(row_canvas(row));
            }
        }
    }

    unsafe fn hover(&self, row: *mut gtk::GtkWidget, over: bool) {
        unsafe {
            set_class(row, c"over", over);
            gtk::gtk_widget_set_can_target(row_parts(row).1, i32::from(over));
        }
    }

    pub unsafe fn quiet(&self) {
        self.quiet.set(Some(Instant::now()));
        unsafe { self.leave_rows() }
    }

    unsafe fn leave_rows(&self) {
        for &row in self.bound.borrow().values() {
            unsafe { self.hover(row, false) }
        }
    }

    pub unsafe fn show_footer(&self, shell: &Shell, deleted: usize) {
        unsafe {
            let data = ptr::from_ref(shell).cast_mut().cast();
            let timer = self.footer.timer.replace(0);
            if timer != 0 {
                glib_sys::g_source_remove(timer);
            }
            if deleted > 0 {
                let text = if deleted == 1 {
                    c"1 page deleted".to_owned()
                } else {
                    CString::new(format!("{deleted} pages deleted")).unwrap()
                };
                gtk::gtk_label_set_text(self.footer.label.cast(), text.as_ptr());
                self.footer
                    .timer
                    .set(glib_sys::g_timeout_add(8000, Some(footer_expired), data));
            }
            self.footer.spring.borrow_mut().goal = if deleted > 0 { f64::from(FOOTER) } else { 0. };
            if self.footer.tick.get() == 0 && self.footer.spring.borrow().moving() {
                let list = gtk::gtk_scrolled_window_get_vadjustment(self.page_view.cast());
                self.footer
                    .place
                    .set((gtk::gtk_adjustment_get_value(list), 0.));
                self.footer.last.set(0);
                self.footer.tick.set(gtk::gtk_widget_add_tick_callback(
                    self.panel,
                    Some(footer_tick),
                    data,
                    None,
                ));
            }
        }
    }

    /// GTK moves a list a little when its height changes, so this puts it back.
    unsafe fn hold_pages(&self) {
        unsafe {
            let list = gtk::gtk_scrolled_window_get_vadjustment(self.page_view.cast());
            let (place, slip) = self.footer.place.get();
            let value = gtk::gtk_adjustment_get_value(list);
            if (value - place).abs() <= slip {
                gtk::gtk_adjustment_set_value(list, place);
            } else {
                self.footer.place.set((value, slip));
            }
        }
    }

    unsafe fn advance_footer(&self, seconds: f64) -> bool {
        unsafe {
            let before = self.footer.spring.borrow().at;
            let moving = self.footer.spring.borrow_mut().advance(seconds);
            let after = self.footer.spring.borrow().at;
            let height = after.round() as i32;
            let (place, _) = self.footer.place.get();
            self.footer.place.set((place, (after - before).abs() + 1.));
            gtk::gtk_widget_set_size_request(self.footer.space, -1, height);
            gtk::gtk_widget_set_visible(self.footer.holder, i32::from(height > 0));
            gtk::gtk_widget_queue_allocate(self.footer.holder);
            moving
        }
    }

    pub fn stop(&self) {
        unsafe {
            let timer = self.footer.timer.replace(0);
            if timer != 0 {
                glib_sys::g_source_remove(timer);
            }
        }
    }

    /// The menu is a child GTK does not manage, so it has to go before the panel does.
    pub unsafe fn close_menu(&self) {
        unsafe {
            if !gtk::gtk_widget_get_parent(self.menu).is_null() {
                gtk::gtk_widget_unparent(self.menu);
                gobject_sys::g_object_unref(self.menu_items.cast());
            }
        }
    }

    unsafe fn show_menu(&self, slot: usize, row: *mut gtk::GtkWidget, x: f64, y: f64) {
        unsafe {
            let Some(name) = self.delete_label(slot) else {
                return;
            };
            self.targeted.replace(self.selected.borrow().targets(slot));
            gio_sys::g_menu_remove_all(self.menu_items);
            gio_sys::g_menu_append(self.menu_items, name.as_ptr(), c"win.delete-pages".as_ptr());
            let (mut px, mut py) = (0., 0.);
            gtk::gtk_widget_translate_coordinates(row, self.panel, x, y, &mut px, &mut py);
            let at = gdk4_sys::GdkRectangle {
                x: px as i32,
                y: py as i32,
                width: 1,
                height: 1,
            };
            gtk::gtk_popover_set_pointing_to(self.menu.cast(), &at);
            gtk::gtk_popover_popup(self.menu.cast());
        }
    }

    /// Selects a page as a click does: Ctrl adds, Shift extends, and a plain click goes there.
    unsafe fn pick(&self, shell: &Shell, slot: usize, state: gdk4_sys::GdkModifierType) {
        unsafe {
            if slot >= self.count() {
                return;
            }
            let go = {
                let mut pages = self.selected.borrow_mut();
                if state & gdk4_sys::GDK_CONTROL_MASK != 0 {
                    pages.toggle(slot);
                    false
                } else {
                    let extend =
                        state & gdk4_sys::GDK_SHIFT_MASK != 0 && !pages.selected.is_empty();
                    pages.select(slot, extend);
                    !extend
                }
            };
            self.dress();
            if go {
                shell.reader.go_to(slot);
            }
        }
    }

    pub unsafe fn set_outline(&self, entries: Vec<OutlineEntry>) {
        unsafe { self.set_flow_outline(entries, false) }
    }

    pub unsafe fn set_flow_outline(&self, entries: Vec<OutlineEntry>, names: bool) {
        unsafe {
            self.stale.set(false);
            self.clear_headings();
            self.outline.replace((!entries.is_empty()).then(|| {
                if names {
                    Outline::names(entries)
                } else {
                    Outline::new(entries)
                }
            }));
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
            let Some(outline) = outline.as_ref().filter(|_| !self.stale.get()) else {
                return;
            };
            let rows = outline.rows(self.heading.get(), |page| self.slot_of(page));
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
        if self.stale.get() {
            return;
        }
        let current = self
            .outline
            .borrow()
            .as_ref()
            .and_then(|outline| outline.at_page(slot, |page| self.slot_of(page)));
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
                shell.reader.jump(slot);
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
        if std::mem::replace(&mut self.selected.borrow_mut().current, slot) == slot {
            return;
        }
        unsafe {
            self.dress();
            if self.open() {
                self.reveal_current();
            }
        }
    }

    pub unsafe fn redraw(&self) {
        for &row in self.bound.borrow().values() {
            unsafe { gtk::gtk_widget_queue_draw(row_canvas(row)) }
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
            let indices = self.indices.borrow();
            self.bound
                .borrow()
                .range(first..limit.saturating_add(1))
                .find_map(|(&slot, _)| {
                    let key = RenderKey {
                        page: *indices.get(slot)?,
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
        if let Some(slot) = self.slot_of(key.page)
            && let Some(&row) = self.bound.borrow().get(&slot)
        {
            unsafe { gtk::gtk_widget_queue_draw(row_canvas(row)) }
        }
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
    unsafe { set_class(widget, c"current", current) }
}

unsafe fn set_class(widget: *mut gtk::GtkWidget, class: &std::ffi::CStr, on: bool) {
    unsafe {
        if on {
            css(widget, class);
        } else {
            gtk::gtk_widget_remove_css_class(widget, class.as_ptr());
        }
    }
}

unsafe fn footer(panel: *mut gtk::GtkWidget) -> Footer {
    unsafe {
        let holder = gtk::gtk_overlay_new();
        let space = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        gtk::gtk_overlay_set_child(holder.cast(), space);
        gtk::gtk_widget_set_overflow(holder, gtk::GTK_OVERFLOW_HIDDEN);
        gtk::gtk_widget_set_visible(holder, 0);
        let lines = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        css(lines, c"deleted");
        let label = gtk::gtk_label_new(ptr::null());
        css(label, c"reader-message");
        let undo = gtk::gtk_button_new_with_label(c"Undo".as_ptr());
        css(undo, c"link");
        gtk::gtk_widget_set_focus_on_click(undo, 0);
        gtk::gtk_actionable_set_action_name(undo.cast(), c"win.undo".as_ptr());
        for line in [label, undo] {
            gtk::gtk_widget_set_halign(line, gtk::GTK_ALIGN_START);
            gtk::gtk_widget_set_size_request(line, -1, 20);
            gtk::gtk_box_append(lines.cast(), line);
        }
        gtk::gtk_overlay_add_overlay(holder.cast(), lines);
        gtk::gtk_box_append(panel.cast(), holder);
        Footer {
            holder,
            space,
            label,
            spring: RefCell::default(),
            last: Cell::default(),
            tick: Cell::default(),
            timer: Cell::default(),
            place: Cell::default(),
        }
    }
}

const SLOT: &std::ffi::CStr = c"griffo-slot";

/// The slot of the page row that holds this widget.
unsafe fn slot_at(mut widget: *mut gtk::GtkWidget) -> Option<usize> {
    unsafe {
        while !widget.is_null() {
            let slot = gobject_sys::g_object_get_data(widget.cast(), SLOT.as_ptr()) as usize;
            if slot > 0 {
                return Some(slot - 1);
            }
            widget = gtk::gtk_widget_get_parent(widget);
        }
        None
    }
}

unsafe fn row_canvas(row: *mut gtk::GtkWidget) -> *mut gtk::GtkWidget {
    unsafe { gtk::gtk_widget_get_first_child(gtk::gtk_widget_get_first_child(row)) }
}

/// The page number and the delete button under a thumbnail.
unsafe fn row_parts(row: *mut gtk::GtkWidget) -> (*mut gtk::GtkWidget, *mut gtk::GtkWidget) {
    unsafe {
        let line = gtk::gtk_widget_get_next_sibling(row_canvas(row));
        let trash = gtk::gtk_widget_get_last_child(line);
        (gtk::gtk_widget_get_prev_sibling(trash), trash)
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
            gtk::gtk_widget_set_margin_top(line, 11);
        }
        if let Some(number) = &row.number {
            let number = CString::new(number.as_str()).unwrap_or_default();
            let label = gtk::gtk_label_new(number.as_ptr());
            gtk::gtk_label_set_xalign(label.cast(), 0.);
            gtk::gtk_widget_set_valign(label, gtk::GTK_ALIGN_START);
            gtk::gtk_widget_set_size_request(label, columns[level], -1);
            gtk::gtk_box_append(line.cast(), label);
        }
        let part = if row.part && !row.title.starts_with("Part ") {
            "Part "
        } else {
            ""
        };
        let title = CString::new(format!("{part}{}", row.title.replace('\0', "�"))).unwrap();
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

unsafe extern "C" fn page_setup(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    data: *mut c_void,
) {
    unsafe {
        let row = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        css(row, c"page-row");
        gtk::gtk_widget_set_size_request(row, -1, ROW);
        let card = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        css(card, c"page-card");
        gtk::gtk_widget_set_halign(card, gtk::GTK_ALIGN_START);
        gtk::gtk_widget_set_margin_start(card, 36);
        gtk::gtk_widget_set_size_request(card, 168, 229);
        let canvas = gtk::gtk_drawing_area_new();
        gtk::gtk_drawing_area_set_content_width(canvas.cast(), 168);
        gtk::gtk_drawing_area_set_content_height(canvas.cast(), 204);
        gtk::gtk_drawing_area_set_draw_func(canvas.cast(), Some(draw_thumbnail), data, None);
        let line = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
        gtk::gtk_widget_set_halign(line, gtk::GTK_ALIGN_CENTER);
        gtk::gtk_widget_set_size_request(line, -1, 25);
        let number = gtk::gtk_label_new(ptr::null());
        css(number, c"page-number");
        let trash = gtk::gtk_button_new();
        css(trash, c"delete-page");
        gtk::gtk_button_set_child(trash.cast(), icons::new(icons::Icon::Trash, 20, 20));
        gtk::gtk_widget_set_focus_on_click(trash, 0);
        gtk::gtk_widget_set_focusable(trash, 0);
        gtk::gtk_widget_set_can_target(trash, 0);
        connect!(trash, c"clicked", trash_clicked, data);
        for (widget, top) in [(number, 5), (trash, 1)] {
            gtk::gtk_widget_set_valign(widget, gtk::GTK_ALIGN_START);
            gtk::gtk_widget_set_margin_top(widget, top);
            gtk::gtk_box_append(line.cast(), widget);
        }
        gtk::gtk_box_append(card.cast(), canvas);
        gtk::gtk_box_append(card.cast(), line);
        gtk::gtk_box_append(row.cast(), card);
        for (button, pressed) in [(1, page_pressed as *const ()), (3, page_menu as *const ())] {
            let click = gtk::gtk_gesture_click_new();
            gtk::gtk_gesture_single_set_button(click.cast(), button);
            gobject_sys::g_signal_connect_data(
                click.cast(),
                c"pressed".as_ptr(),
                Some(std::mem::transmute::<*const (), unsafe extern "C" fn()>(
                    pressed,
                )),
                data,
                None,
                0,
            );
            gtk::gtk_widget_add_controller(row, click.cast());
        }
        let motion = gtk::gtk_event_controller_motion_new();
        connect!(motion, c"enter", page_moved, data);
        connect!(motion, c"motion", page_moved, data);
        connect!(motion, c"leave", page_left, data);
        gtk::gtk_widget_add_controller(row, motion);
        gtk::gtk_list_item_set_child(item, row);
    }
}

unsafe extern "C" fn page_bind(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        let row = gtk::gtk_list_item_get_child(item);
        let slot = gtk::gtk_list_item_get_position(item) as usize;
        gobject_sys::g_object_set_data(row.cast(), SLOT.as_ptr(), (slot + 1) as *mut c_void);
        // Focus scrolls the row fully into view, which would pull the delete icon from under a click.
        gtk::gtk_widget_set_focus_on_click(gtk::gtk_widget_get_parent(row), 0);
        let s = gtk::gtk_string_object_get_string(gtk::gtk_list_item_get_item(item).cast());
        gtk::gtk_label_set_text(row_parts(row).0.cast(), s);
        sidebar.hover(row, false);
        sidebar.bound.borrow_mut().insert(slot, row);
        sidebar.dress();
        shell.reader.pump(shell);
    }
}

unsafe extern "C" fn page_unbind(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    data: *mut c_void,
) {
    unsafe {
        let row = gtk::gtk_list_item_get_child(item);
        if let Some(slot) = slot_at(row) {
            let sidebar = &(*data.cast::<Shell>()).reader.sidebar;
            sidebar.bound.borrow_mut().remove(&slot);
            gobject_sys::g_object_set_data(row.cast(), SLOT.as_ptr(), ptr::null_mut());
        }
    }
}

unsafe extern "C" fn page_activate(_: *mut gtk::GtkListView, slot: u32, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.sidebar.pick(shell, slot as usize, 0);
    }
}

unsafe extern "C" fn page_pressed(
    click: *mut gtk::GtkGestureClick,
    _: i32,
    x: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        let row = gtk::gtk_event_controller_get_widget(click.cast());
        // Claiming a press on the delete icon would take the click away from it.
        let under = gtk::gtk_widget_pick(row, x, y, gtk::GTK_PICK_DEFAULT);
        let trash = row_parts(row).1;
        if under == trash || (!under.is_null() && gtk::gtk_widget_is_ancestor(under, trash) != 0) {
            return;
        }
        gtk::gtk_gesture_set_state(click.cast(), gtk::GTK_EVENT_SEQUENCE_CLAIMED);
        let mut double = 400_i32;
        gobject_sys::g_object_get(
            shell.settings.cast(),
            c"gtk-double-click-time".as_ptr(),
            &mut double,
            ptr::null::<std::ffi::c_char>(),
        );
        let again = Duration::from_millis(double.max(0) as u64);
        if sidebar
            .quiet
            .get()
            .is_some_and(|since| since.elapsed() < again)
        {
            return;
        }
        gtk::gtk_widget_grab_focus(gtk::gtk_widget_get_parent(row));
        gtk::gtk_window_set_focus_visible(shell.window, 0);
        if let Some(slot) = slot_at(row) {
            let state = gtk::gtk_event_controller_get_current_event_state(click.cast());
            let held = gdk4_sys::GDK_CONTROL_MASK | gdk4_sys::GDK_SHIFT_MASK;
            sidebar.held.set(state & held != 0);
            sidebar.pick(shell, slot, state);
        }
    }
}

unsafe extern "C" fn page_menu(
    click: *mut gtk::GtkGestureClick,
    _: i32,
    x: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let row = gtk::gtk_event_controller_get_widget(click.cast());
        gtk::gtk_gesture_set_state(click.cast(), gtk::GTK_EVENT_SEQUENCE_CLAIMED);
        if let Some(slot) = slot_at(row) {
            shell.reader.sidebar.show_menu(slot, row, x, y);
        }
    }
}

unsafe extern "C" fn page_moved(
    motion: *mut gtk::GtkEventControllerMotion,
    x: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe {
        let sidebar = &(*data.cast::<Shell>()).reader.sidebar;
        let row = gtk::gtk_event_controller_get_widget(motion.cast());
        let (mut px, mut py) = (0., 0.);
        gtk::gtk_widget_translate_coordinates(row, sidebar.panel, x, y, &mut px, &mut py);
        let still = sidebar.pointer.replace((px, py)) == (px, py);
        if still && sidebar.quiet.get().is_some() {
            return;
        }
        sidebar.quiet.set(None);
        sidebar.hover(row, true);
    }
}

unsafe extern "C" fn page_left(motion: *mut gtk::GtkEventControllerMotion, data: *mut c_void) {
    unsafe {
        let sidebar = &(*data.cast::<Shell>()).reader.sidebar;
        // The icon stays while the page's menu is open.
        if gtk::gtk_widget_get_visible(sidebar.menu) == 0 {
            let row = gtk::gtk_event_controller_get_widget(motion.cast());
            sidebar.hover(row, false);
        }
    }
}

unsafe extern "C" fn menu_closed(_: *mut gtk::GtkPopover, data: *mut c_void) {
    unsafe { (*data.cast::<Shell>()).reader.sidebar.leave_rows() }
}

unsafe extern "C" fn trash_clicked(button: *mut gtk::GtkButton, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        if let Some(slot) = slot_at(button.cast()) {
            let pages = shell.reader.sidebar.selected.borrow().targets(slot);
            shell.reader.delete_pages(shell, &pages);
        }
    }
}

unsafe extern "C" fn focus_shown(
    window: *mut gtk::GtkWindow,
    _: *mut gobject_sys::GParamSpec,
    data: *mut c_void,
) {
    unsafe {
        if gtk::gtk_window_get_focus_visible(window) != 0
            && (*data.cast::<Shell>()).reader.sidebar.held.take()
        {
            gtk::gtk_window_set_focus_visible(window, 0);
        }
    }
}

unsafe extern "C" fn page_key(
    _: *mut gtk::GtkEventControllerKey,
    key: u32,
    _: u32,
    state: gdk4_sys::GdkModifierType,
    data: *mut c_void,
) -> i32 {
    unsafe {
        use gdk4_sys as gdk;
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        sidebar.held.set(false);
        if state & (gdk::GDK_CONTROL_MASK | gdk::GDK_ALT_MASK | gdk::GDK_SUPER_MASK) != 0 {
            return 0;
        }
        let current = sidebar.selected.borrow().current;
        match key as i32 {
            gdk::GDK_KEY_Up | gdk::GDK_KEY_Down => {
                let slot = if key as i32 == gdk::GDK_KEY_Up {
                    current.saturating_sub(1)
                } else {
                    (current + 1).min(sidebar.count().saturating_sub(1))
                };
                sidebar.pick(shell, slot, state);
                let view = gtk::gtk_scrolled_window_get_child(sidebar.page_view.cast());
                gtk::gtk_list_view_scroll_to(
                    view.cast(),
                    slot as u32,
                    gtk::GTK_LIST_SCROLL_FOCUS,
                    ptr::null_mut(),
                );
            }
            gdk::GDK_KEY_Delete | gdk::GDK_KEY_KP_Delete | gdk::GDK_KEY_BackSpace => {
                let pages = sidebar.selected.borrow().selected.clone();
                shell.reader.delete_pages(shell, &pages);
            }
            gdk::GDK_KEY_Escape => sidebar.clear_selection(),
            key if key == gdk::GDK_KEY_Menu
                || (key == gdk::GDK_KEY_F10 && state & gdk::GDK_SHIFT_MASK != 0) =>
            {
                let row = sidebar.bound.borrow().get(&current).copied();
                if let Some(row) = row {
                    sidebar.show_menu(current, row, 120., 104.);
                }
            }
            _ => return 0,
        }
        1
    }
}

unsafe extern "C" fn footer_position(
    holder: *mut gtk::GtkOverlay,
    _: *mut gtk::GtkWidget,
    allocation: *mut gtk::GtkAllocation,
    _: *mut c_void,
) -> i32 {
    unsafe {
        *allocation = gtk::GtkAllocation {
            x: 0,
            y: 0,
            width: gtk::gtk_widget_get_width(holder.cast()),
            height: FOOTER,
        };
        1
    }
}

unsafe extern "C" fn footer_tick(
    _: *mut gtk::GtkWidget,
    clock: *mut gdk4_sys::GdkFrameClock,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        let now = gdk4_sys::gdk_frame_clock_get_frame_time(clock);
        let seconds = match sidebar.footer.last.replace(now) {
            _ if shell.reduced() => f64::INFINITY,
            0 => 1. / 60.,
            last => (now - last) as f64 / 1_000_000.,
        };
        sidebar.hold_pages();
        let settled = !sidebar.footer.spring.borrow().moving();
        if !settled || sidebar.footer.place.get().1 > 1. {
            sidebar.advance_footer(seconds);
            return 1;
        }
        sidebar.footer.tick.set(0);
        0
    }
}

unsafe extern "C" fn footer_expired(data: *mut c_void) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.sidebar.footer.timer.set(0);
        shell.reader.sidebar.show_footer(shell, 0);
        0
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
    _: i32,
    _: i32,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        let Some(slot) = slot_at(canvas.cast()) else {
            return;
        };
        let Some(&page) = sidebar.indices.borrow().get(slot) else {
            return;
        };
        let theme = theme(shell);
        let dark = theme == Theme::Dark;
        let (current, selected) = {
            let pages = sidebar.selected.borrow();
            (pages.current == slot, pages.selected.contains(&slot))
        };
        let x = 8.;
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
        // The selection shows through the paper, and the ink stays.
        if selected {
            let back = if dark { 79. / 255. } else { 212. / 255. };
            cairo::cairo_set_source_rgb(cr, back, back, back);
            cairo::cairo_paint(cr);
            cairo::cairo_set_operator(
                cr,
                if dark {
                    cairo::OPERATOR_LIGHTEN
                } else {
                    cairo::OPERATOR_MULTIPLY
                },
            );
        }
        if let Some((_, Some(image))) = sidebar
            .cache
            .borrow()
            .iter()
            .rev()
            .find(|(key, _)| key.page == page && key.theme == theme)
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
        cairo::cairo_set_operator(cr, cairo::OPERATOR_OVER);
        cairo::cairo_set_source_rgb(cr, gray, gray, gray);
        cairo::cairo_set_line_width(cr, border * 2.);
        cairo::cairo_rectangle(cr, x, 8., THUMB_WIDTH, THUMB_HEIGHT);
        cairo::cairo_stroke(cr);
    }
}
