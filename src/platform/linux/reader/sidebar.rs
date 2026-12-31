use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    ffi::{CString, c_void},
    ptr,
};

use cairo_sys as cairo;
use gtk4_sys as gtk;

use crate::{
    document::{OutlineEntry, Raster, Theme},
    reader::{render::THUMB_CACHE, sidebar::PagesSelection, worker::RenderKey},
};

use super::{Shell, connect, css, pdf::Image, theme};

const WIDTH: i32 = 240;
const ROW: i32 = 235;
const THUMB_WIDTH: f64 = 152.;
const THUMB_HEIGHT: f64 = 196.;

pub(crate) struct Sidebar {
    pub panel: *mut gtk::GtkWidget,
    pub button: *mut gtk::GtkWidget,
    pages: *mut gtk::GtkStringList,
    contents: *mut gtk::GtkStringList,
    tabs: *mut gtk::GtkWidget,
    page_tab: *mut gtk::GtkWidget,
    contents_tab: *mut gtk::GtkWidget,
    page_view: *mut gtk::GtkWidget,
    outline_view: *mut gtk::GtkWidget,
    page_factory: *mut gtk::GtkListItemFactory,
    outline_factory: *mut gtk::GtkListItemFactory,
    outline: RefCell<Vec<OutlineEntry>>,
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
            gtk::gtk_widget_set_size_request(panel, WIDTH, -1);
            gtk::gtk_widget_set_visible(panel, 0);
            gtk::gtk_box_append(parent.cast(), panel);
            let button = gtk::gtk_button_new_from_icon_name(c"sidebar-show-symbolic".as_ptr());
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
            let (pages, page_view, page_factory) = list(panel, c"Pages");
            let (contents, outline_view, outline_factory) = list(panel, c"Contents");
            Self {
                panel,
                button,
                pages,
                contents,
                tabs,
                page_tab,
                contents_tab,
                page_view,
                outline_view,
                page_factory,
                outline_factory,
                outline: RefCell::default(),
                bound: RefCell::default(),
                selected: RefCell::default(),
                cache: RefCell::default(),
                showing_outline: Cell::new(false),
            }
        }
    }

    pub unsafe fn connect(&self, shell: *mut Shell) {
        unsafe {
            connect!(self.page_tab, c"clicked", tab, shell);
            connect!(self.contents_tab, c"clicked", tab, shell);
            connect!(self.page_factory, c"setup", page_setup, shell);
            connect!(self.page_factory, c"bind", page_bind, shell);
            connect!(self.page_factory, c"unbind", page_unbind, shell);
            connect!(self.outline_factory, c"setup", outline_setup, shell);
            connect!(self.outline_factory, c"bind", outline_bind, shell);
            for scroll in [self.page_view, self.outline_view] {
                connect!(
                    gtk::gtk_scrolled_window_get_child(scroll.cast()),
                    c"activate",
                    activate,
                    shell
                );
            }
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

    pub unsafe fn set_outline(&self, outline: Vec<OutlineEntry>) {
        let labels: Vec<_> = outline
            .iter()
            .map(|entry| CString::new(entry.title.replace('\0', "�")).unwrap())
            .collect();
        self.outline.replace(outline);
        unsafe {
            replace(self.contents, &labels);
            self.sync();
        }
    }

    unsafe fn sync(&self) {
        unsafe {
            let pages = gio_sys::g_list_model_get_n_items(self.pages.cast()) != 0;
            let contents = !self.outline.borrow().is_empty();
            let open = gtk::gtk_widget_get_visible(self.panel) != 0 && (pages || contents);
            let outline = contents && (!pages || self.showing_outline.get());
            self.showing_outline.set(outline);
            gtk::gtk_widget_set_visible(self.button, i32::from(pages || contents));
            gtk::gtk_widget_set_visible(self.panel, i32::from(open));
            gtk::gtk_widget_set_visible(self.tabs, i32::from(pages && contents));
            gtk::gtk_widget_set_visible(self.page_view, i32::from(pages && !outline));
            gtk::gtk_widget_set_visible(self.outline_view, i32::from(outline));
            for (button, current) in [(self.page_tab, !outline), (self.contents_tab, outline)] {
                if current {
                    css(button, c"current");
                } else {
                    gtk::gtk_widget_remove_css_class(button, c"current".as_ptr());
                }
            }
        }
    }

    pub unsafe fn toggle(&self, shell: &Shell) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.button) == 0 {
                return;
            }
            let open = gtk::gtk_widget_get_visible(self.panel) == 0;
            let width = gtk::gtk_widget_get_width(shell.scene);
            let height = gtk::gtk_widget_get_height(shell.scene);
            if gtk::gtk_window_is_maximized(shell.window) == 0
                && gtk::gtk_window_is_fullscreen(shell.window) == 0
            {
                gtk::gtk_window_set_default_size(
                    shell.window,
                    (width + if open { WIDTH } else { -WIDTH }).max(360),
                    height,
                );
            }
            gtk::gtk_widget_set_visible(self.panel, i32::from(open));
            gtk::gtk_button_set_icon_name(
                self.button.cast(),
                if open {
                    c"sidebar-hide-symbolic"
                } else {
                    c"sidebar-show-symbolic"
                }
                .as_ptr(),
            );
            super::super::label(
                self.button,
                if open {
                    c"Hide sidebar"
                } else {
                    c"Show sidebar"
                },
            );
            self.sync();
            shell.reader.pump(shell);
        }
    }

    pub unsafe fn current(&self, slot: usize) {
        let mut selected = self.selected.borrow_mut();
        if selected.current != slot || selected.selected.is_empty() {
            unsafe {
                self.draw_slot(selected.current);
                selected.select(slot, false);
                self.draw_slot(slot);
            }
        }
    }

    unsafe fn draw_slot(&self, slot: usize) {
        if let Some(widget) = self.bound.borrow().get(&slot) {
            unsafe { gtk::gtk_widget_queue_draw(*widget) }
        }
    }

    pub unsafe fn redraw(&self) {
        for &widget in self.bound.borrow().values() {
            unsafe { gtk::gtk_widget_queue_draw(widget) }
        }
    }

    pub unsafe fn next(&self, scale: f64, theme: Theme) -> Option<RenderKey> {
        unsafe {
            if gtk::gtk_widget_get_visible(self.panel) == 0 || self.showing_outline.get() {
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

unsafe fn list(
    parent: *mut gtk::GtkWidget,
    name: &std::ffi::CStr,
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
        super::super::label(view, name);
        let scroll = gtk::gtk_scrolled_window_new();
        css(scroll, c"reader-side-scroll");
        gtk::gtk_scrolled_window_set_policy(
            scroll.cast(),
            gtk::GTK_POLICY_NEVER,
            gtk::GTK_POLICY_AUTOMATIC,
        );
        gtk::gtk_scrolled_window_set_child(scroll.cast(), view);
        gtk::gtk_widget_set_vexpand(scroll, 1);
        gtk::gtk_box_append(parent.cast(), scroll);
        (model, scroll, factory)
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
        gtk::gtk_widget_queue_draw(canvas);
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

unsafe extern "C" fn outline_setup(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    _: *mut c_void,
) {
    unsafe {
        let label = gtk::gtk_label_new(ptr::null());
        css(label, c"outline-heading");
        gtk::gtk_label_set_xalign(label.cast(), 0.);
        gtk::gtk_label_set_wrap(label.cast(), 1);
        gtk::gtk_list_item_set_child(item, label);
    }
}

unsafe extern "C" fn outline_bind(
    _: *mut gtk::GtkSignalListItemFactory,
    item: *mut gtk::GtkListItem,
    data: *mut c_void,
) {
    unsafe {
        let label = gtk::gtk_list_item_get_child(item);
        let shell = &*data.cast::<Shell>();
        let outline = shell.reader.sidebar.outline.borrow();
        let Some(entry) = outline.get(gtk::gtk_list_item_get_position(item) as usize) else {
            return;
        };
        let title = gtk::gtk_string_object_get_string(gtk::gtk_list_item_get_item(item).cast());
        gtk::gtk_label_set_text(label.cast(), title);
        gtk::gtk_widget_set_margin_start(label, 20 + entry.depth.min(5) as i32 * 12);
        gtk::gtk_list_item_set_activatable(item, i32::from(entry.page.is_some()));
    }
}

unsafe extern "C" fn activate(list: *mut gtk::GtkListView, row: u32, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let sidebar = &shell.reader.sidebar;
        let slot = if list.cast() == gtk::gtk_scrolled_window_get_child(sidebar.outline_view.cast())
        {
            sidebar
                .outline
                .borrow()
                .get(row as usize)
                .and_then(|entry| entry.page)
        } else {
            Some(row as usize)
        };
        if let Some(slot) = slot {
            shell.reader.jump(shell, slot);
        }
    }
}

unsafe extern "C" fn scroll_changed(_: *mut gtk::GtkAdjustment, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell.reader.pump(shell);
    }
}

unsafe extern "C" fn tab(button: *mut gtk::GtkButton, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        shell
            .reader
            .sidebar
            .showing_outline
            .set(button.cast() == shell.reader.sidebar.contents_tab);
        shell.reader.sidebar.sync();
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
        let x = (f64::from(width) - THUMB_WIDTH) / 2.;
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
