mod code;
pub(super) mod editing;
mod errors;
mod findbar;
mod flow;
mod formula;
mod links;
mod pdf;
mod pictures;
mod sidebar;
mod tables;

use std::{
    cell::{Cell, RefCell},
    ffi::{CString, c_void},
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    ptr,
    sync::mpsc::{self, Receiver, Sender},
};

use gio_sys as gio;
use gtk4_sys as gtk;

use crate::{
    document::{SaveError, Theme},
    reader::{
        save::Saves,
        worker::{self, Background, Opened, Queue, Request, Response},
    },
};

use super::{Shell, connect, css};

pub(super) struct Reader {
    pub canvas: *mut gtk::GtkWidget,
    pub empty: *mut gtk::GtkWidget,
    pub status: *mut gtk::GtkLabel,
    pub scroll: *mut gtk::GtkAdjustment,
    pub bar: *mut gtk::GtkWidget,
    pub sidebar: sidebar::Sidebar,
    pub position: *mut gtk::GtkWidget,
    pub findbar: findbar::FindBar,
    flow: flow::Flow,
    error: errors::ErrorView,
    monitor: Cell<*mut gio::GFileMonitor>,
    drag: Cell<(f64, f64)>,
    pointer: Cell<(f64, f64)>,
    pinch: Cell<f64>,
    scroll_end: Cell<u32>,
    close_timer: Cell<u32>,
    close_question: Cell<*mut gtk::GtkWindow>,
    pub(super) close_hidden: Cell<bool>,
    pending_theme: Cell<Option<Theme>>,
    state: RefCell<State>,
    pipe: RefCell<UnixStream>,
    source: Cell<u32>,
    tx: Sender<Request>,
    rx: Receiver<Response>,
}

#[derive(Default)]
struct State {
    queue: Queue,
    pdf: Option<pdf::Pdf>,
    token: u64,
    query: u64,
    path: Option<PathBuf>,
    saves: Saves<editing::Leave>,
    editable: Option<Result<(), SaveError>>,
    /// The saved file is opening in place of the one on screen.
    reloading: bool,
}

impl Reader {
    pub unsafe fn new(
        scene: *mut gtk::GtkWidget,
        empty: *mut gtk::GtkWidget,
        status: *mut gtk::GtkLabel,
        open: *mut gtk::GtkWidget,
    ) -> Self {
        unsafe {
            let row = gtk::gtk_box_new(gtk::GTK_ORIENTATION_HORIZONTAL, 0);
            gtk::gtk_widget_set_vexpand(row, 1);
            gtk::gtk_box_append(scene.cast(), row);
            let sidebar = sidebar::Sidebar::new(row);
            let position = gtk::gtk_label_new(ptr::null());
            let findbar = findbar::FindBar::new();
            css(position, c"position");
            gtk::gtk_widget_set_opacity(position, 0.);
            let viewport = gtk::gtk_overlay_new();
            gtk::gtk_widget_set_hexpand(viewport, 1);
            gtk::gtk_widget_set_vexpand(viewport, 1);
            gtk::gtk_box_append(row.cast(), viewport);
            let content = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
            gtk::gtk_overlay_set_child(viewport.cast(), content);
            gtk::gtk_box_append(content.cast(), empty);
            let error = errors::ErrorView::new(empty, open, viewport);
            let canvas = gtk::gtk_drawing_area_new();
            // GTK drops the name of a drawing area that keeps its generic role.
            gobject_sys::g_object_set(
                canvas.cast(),
                c"accessible-role".as_ptr(),
                gtk::GTK_ACCESSIBLE_ROLE_GROUP,
                ptr::null::<std::ffi::c_char>(),
            );
            gtk::gtk_widget_set_hexpand(canvas, 1);
            gtk::gtk_widget_set_vexpand(canvas, 1);
            gtk::gtk_widget_set_focusable(canvas, 1);
            gtk::gtk_widget_set_visible(canvas, 0);
            super::label(canvas, c"Document pages");
            gtk::gtk_box_append(content.cast(), canvas);
            let flow = flow::Flow::new(content, viewport);
            let scroll = gtk::gtk_adjustment_new(0., 0., 0., 40., 200., 0.);
            let bar = gtk::gtk_scrollbar_new(gtk::GTK_ORIENTATION_VERTICAL, scroll);
            css(bar, c"page-scroll");
            gtk::gtk_widget_set_halign(bar, gtk::GTK_ALIGN_END);
            gtk::gtk_widget_set_visible(bar, 0);
            gtk::gtk_widget_set_opacity(bar, 0.);
            gtk::gtk_widget_set_can_target(bar, 0);
            gtk::gtk_overlay_add_overlay(viewport.cast(), bar);
            let (pipe, mut wake) = UnixStream::pair().expect("could not create reader wakeup");
            pipe.set_nonblocking(true)
                .expect("could not configure reader wakeup");
            wake.set_nonblocking(true)
                .expect("could not configure reader wakeup");
            let (reply, rx) = mpsc::channel();
            let tx = worker::start(move |response| {
                if reply.send(response).is_ok() {
                    let _ = wake.write(&[1]);
                }
            });
            Self {
                canvas,
                empty,
                status,
                scroll,
                bar,
                sidebar,
                position,
                findbar,
                flow,
                error,
                monitor: Cell::new(ptr::null_mut()),
                drag: Cell::default(),
                pointer: Cell::default(),
                pinch: Cell::new(1.),
                scroll_end: Cell::new(0),
                close_timer: Cell::new(0),
                close_question: Cell::new(ptr::null_mut()),
                close_hidden: Cell::new(false),
                pending_theme: Cell::new(None),
                state: RefCell::default(),
                pipe: RefCell::new(pipe),
                source: Cell::new(0),
                tx,
                rx,
            }
        }
    }

    pub unsafe fn connect(&self, shell: *mut Shell) {
        unsafe {
            self.source.set(glib_sys::g_unix_fd_add(
                self.pipe.borrow().as_raw_fd(),
                glib_sys::G_IO_IN,
                Some(ready),
                shell.cast(),
            ));
            self.sidebar.connect(shell);
            self.findbar.connect(shell);
            self.flow.connect(shell);
            self.error.connect(shell);
            gtk::gtk_drawing_area_set_draw_func(self.canvas.cast(), Some(draw), shell.cast(), None);
            connect!(self.canvas, c"resize", resized, shell);
            connect!(self.scroll, c"value-changed", scrolled, shell);
            let wheel =
                gtk::gtk_event_controller_scroll_new(gtk::GTK_EVENT_CONTROLLER_SCROLL_BOTH_AXES);
            connect!(wheel, c"scroll", wheel_scrolled, shell);
            gtk::gtk_widget_add_controller(self.canvas, wheel);
            let motion = gtk::gtk_event_controller_motion_new();
            connect!(motion, c"enter", pointer_moved, shell);
            connect!(motion, c"motion", pointer_moved, shell);
            gtk::gtk_widget_add_controller(self.canvas, motion);
            let pinch = gtk::gtk_gesture_zoom_new();
            connect!(pinch, c"begin", pinch_started, shell);
            connect!(pinch, c"scale-changed", pinched, shell);
            gtk::gtk_widget_add_controller(self.canvas, pinch.cast());
            let key = gtk::gtk_event_controller_key_new();
            connect!(key, c"key-pressed", page_key, shell);
            gtk::gtk_widget_add_controller(self.canvas, key);
            let drag = gtk::gtk_gesture_drag_new();
            gtk::gtk_gesture_single_set_button(drag.cast(), 1);
            connect!(drag, c"drag-begin", select_start, shell);
            connect!(drag, c"drag-update", select_drag, shell);
            gtk::gtk_widget_add_controller(self.canvas, drag.cast());
            let drop = gtk::gtk_drop_target_new(
                gdk4_sys::gdk_file_list_get_type(),
                gdk4_sys::GDK_ACTION_COPY,
            );
            // Ahead of the text view, which would take the file and ignore it.
            gtk::gtk_event_controller_set_propagation_phase(drop.cast(), gtk::GTK_PHASE_CAPTURE);
            connect!(drop, c"drop", files_dropped, shell);
            gtk::gtk_widget_add_controller((*shell).scene, drop.cast());
        }
    }

    pub fn disconnect(&self) {
        unsafe { self.end_close_wait() };
        self.flow.stop();
        self.sidebar.stop();
        self.stop_monitor();
        let source = self.source.replace(0);
        if source != 0 {
            unsafe { glib_sys::g_source_remove(source) };
        }
        let scroll_end = self.scroll_end.replace(0);
        if scroll_end != 0 {
            unsafe { glib_sys::g_source_remove(scroll_end) };
        }
    }

    fn stop_monitor(&self) {
        let monitor = self.monitor.replace(ptr::null_mut());
        if !monitor.is_null() {
            unsafe {
                gio::g_file_monitor_cancel(monitor);
                gobject_sys::g_object_unref(monitor.cast());
            }
        }
    }

    unsafe fn watch_error(&self, shell: &Shell) {
        self.stop_monitor();
        if shell.picked.get().is_null() {
            return;
        }
        unsafe {
            let monitor = gio::g_file_monitor_file(
                shell.picked.get(),
                gio::G_FILE_MONITOR_WATCH_MOVES,
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if !monitor.is_null() {
                self.monitor.set(monitor);
                connect!(
                    monitor,
                    c"changed",
                    errors::file_changed,
                    ptr::from_ref(shell).cast_mut()
                );
            }
        }
    }

    pub unsafe fn open_associated(&self, shell: &Shell) {
        unsafe { self.error.launch(shell) }
    }

    pub unsafe fn retry(&self, shell: &Shell) {
        unsafe {
            self.stop_monitor();
            if !shell.picked.get().is_null() {
                super::opening::open_files(shell, [shell.picked.get()]);
            }
        }
    }

    pub unsafe fn open(&self, shell: &Shell, path: PathBuf, password: Option<String>) {
        if self.state.borrow_mut().queue.queue_open(path, password) {
            unsafe { self.pump(shell) }
        }
    }

    unsafe fn pump(&self, shell: &Shell) {
        unsafe {
            let mut state = self.state.borrow_mut();
            if state.queue.working {
                return;
            }
            if let Some(request) = state.queue.take_open() {
                state.token = state.token.wrapping_add(1);
                state.queue.working = true;
                if !state.reloading {
                    drop(state);
                    self.clear(shell);
                    if let Request::Open(path, _) = &request {
                        self.show_path(shell, path);
                    }
                }
                let _ = self.tx.send(request);
                return;
            }
            let token = state.token;
            if let Some(request) = state.saves.begin(token) {
                state.queue.working = true;
                let _ = self.tx.send(request);
                return;
            }
            let State {
                queue, pdf, token, ..
            } = &mut *state;
            let top = gtk::gtk_adjustment_get_value(self.scroll);
            let height = gtk::gtk_adjustment_get_page_size(self.scroll);
            let target = self.pending_theme.get();
            let theme = target.unwrap_or_else(|| theme(shell));
            let scale = shell.client_area().map_or(1., |area| area.scale);
            let request = queue.background(*token, |work| {
                let pdf = pdf.as_mut()?;
                match work {
                    Background::RequiredMargins | Background::Margins => pdf
                        .measure(top, height, matches!(work, Background::RequiredMargins))
                        .map(|page| Request::MeasureMargins(*token, page)),
                    Background::Canvas => pdf.text_needed().map(Request::Text).or_else(|| {
                        pdf.next(top, height, scale, theme, target.is_some())
                            .map(Request::Render)
                    }),
                    Background::Thumbnail => self.sidebar.next(scale, theme).map(Request::Render),
                    Background::Find => {
                        let find = pdf.find.as_ref()?;
                        find.next_page()
                            .map(|page| Request::SearchPage(find.token, page, find.query.clone()))
                    }
                }
            });
            if let Some(request) = request {
                queue.working = true;
                let _ = self.tx.send(request);
            }
        }
    }

    unsafe fn clear(&self, shell: &Shell) {
        unsafe {
            {
                let mut state = self.state.borrow_mut();
                state.pdf = None;
                state.path = None;
                state.saves = Saves::default();
                state.editable = None;
            }
            self.finish_theme(shell);
            self.stop_monitor();
            self.error.hide();
            self.sidebar.close(shell);
            self.sidebar.reset(0);
            self.sidebar.show_footer(shell, 0);
            self.set_position(None);
            self.findbar.hide(shell);
            self.flow.clear();
            document_find(shell, false);
            self.show_empty(c"Opening…");
            self.sync_edits(shell);
        }
    }

    pub fn requested_dark(&self, shell: &Shell) -> bool {
        self.pending_theme.get().unwrap_or_else(|| theme(shell)) == Theme::Dark
    }

    pub unsafe fn prepare_theme(&self, shell: &Shell, target: Option<Theme>) -> bool {
        self.pending_theme.set(None);
        let Some(target) = target else { return false };
        if unsafe { self.theme_needs_pages(shell, target) } == Some(true) {
            self.pending_theme.set(Some(target));
            unsafe { self.pump(shell) };
            true
        } else {
            false
        }
    }

    unsafe fn theme_needs_pages(&self, shell: &Shell, target: Theme) -> Option<bool> {
        unsafe {
            let state = self.state.borrow();
            let pdf = state.pdf.as_ref()?;
            let top = gtk::gtk_adjustment_get_value(self.scroll);
            let height = gtk::gtk_adjustment_get_page_size(self.scroll);
            let scale = shell.client_area().map_or(1., |area| area.scale);
            pdf.can_stage(top, height, scale, theme(shell))
                .then(|| pdf.next(top, height, scale, target, true).is_some())
        }
    }

    unsafe fn finish_theme(&self, shell: &Shell) {
        unsafe {
            if let Some(target) = self.pending_theme.get() {
                let stage = self.theme_needs_pages(shell, target);
                if stage != Some(true) {
                    self.pending_theme.set(None);
                    shell.apply_theme(target == Theme::Dark, stage == Some(false));
                }
            }
        }
    }

    pub unsafe fn prefs_changed(&self, shell: &Shell) {
        unsafe {
            let mode = margin_mode(shell);
            let top = gtk::gtk_adjustment_get_value(self.scroll);
            let height = gtk::gtk_adjustment_get_page_size(self.scroll);
            if let Some(pdf) = &mut self.state.borrow_mut().pdf {
                pdf.change_margins(mode, top, height);
            }
            self.refresh(shell);
        }
    }

    pub unsafe fn focus(&self) {
        unsafe {
            gtk::gtk_widget_grab_focus(if gtk::gtk_widget_get_visible(self.flow.scroll) != 0 {
                self.flow.view.cast()
            } else {
                self.canvas
            });
        }
    }

    unsafe fn update_find(&self, reveal: bool) {
        unsafe {
            let state = self.state.borrow();
            if let Some(pdf) = &state.pdf {
                let status = pdf
                    .find
                    .as_ref()
                    .map(|find| find.status(&pdf.indices))
                    .unwrap_or_default();
                let top = reveal.then(|| pdf.find_y()).flatten();
                drop(state);
                self.findbar.status(&status);
                if let Some(y) = top {
                    let current = gtk::gtk_adjustment_get_value(self.scroll);
                    let height = gtk::gtk_adjustment_get_page_size(self.scroll);
                    if y < current || y > current + height - 36. {
                        gtk::gtk_adjustment_set_value(self.scroll, y - height / 3.);
                    }
                }
                gtk::gtk_widget_queue_draw(self.canvas);
            }
        }
    }

    unsafe fn find_changed(&self, shell: &Shell, text: &str) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.flow.scroll) != 0 {
                let status = self.flow.find(text, true);
                let theme = theme(shell);
                self.flow.attachment_colors(theme, marks(shell, theme));
                self.findbar.status(&status);
                return;
            }
            let mut state = self.state.borrow_mut();
            state.query = state.query.wrapping_add(1);
            let token = state.query;
            if let Some(pdf) = &mut state.pdf {
                let top = gtk::gtk_adjustment_get_value(self.scroll);
                let from = pdf.layout.anchor(top).map_or(0, |(slot, _)| slot);
                pdf.find = (!text.trim().is_empty())
                    .then(|| crate::find::Find::new(token, text.into(), &pdf.indices, from));
            }
            drop(state);
            self.update_find(false);
            self.pump(shell);
        }
    }

    /// Looks for the same words again after the pages changed.
    unsafe fn find_again(&self, shell: &Shell) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.findbar.entry) != 0 {
                let text = gtk::gtk_editable_get_text(self.findbar.entry.cast());
                let text = std::ffi::CStr::from_ptr(text).to_string_lossy();
                self.find_changed(shell, &text);
            }
        }
    }

    /// Zooms about a point on the canvas, or about its middle.
    pub unsafe fn zoom(&self, shell: &Shell, factor: Option<f64>, at: Option<(f64, f64)>) {
        unsafe {
            let (width, page) = (
                f64::from(gtk::gtk_widget_get_width(self.canvas)),
                f64::from(gtk::gtk_widget_get_height(self.canvas)),
            );
            if width <= 0. || page <= 0. {
                return;
            }
            let at = at.unwrap_or((width / 2., page / 2.));
            let top = gtk::gtk_adjustment_get_value(self.scroll);
            let moved = self.state.borrow_mut().pdf.as_mut().and_then(|pdf| {
                let top = pdf.change_zoom(factor, at, top)?;
                Some((top, pdf.layout.height))
            });
            if let Some((top, total)) = moved {
                self.move_to(top, total, page);
                self.sync_edits(shell);
                self.refresh(shell);
            }
        }
    }

    unsafe fn move_to(&self, top: f64, total: f64, page: f64) {
        unsafe {
            gtk::gtk_adjustment_configure(
                self.scroll,
                top,
                0.,
                total.max(page),
                40.,
                (page * 0.9).max(1.),
                page,
            );
            gtk::gtk_widget_set_visible(self.bar, i32::from(total > page));
            gtk::gtk_widget_queue_draw(self.canvas);
        }
    }

    pub unsafe fn step_find(&self, shell: &Shell, forward: bool) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.flow.scroll) != 0 {
                let status = self.flow.step(forward);
                let theme = theme(shell);
                self.flow.attachment_colors(theme, marks(shell, theme));
                self.findbar.status(&status);
                return;
            }
            if let Some(pdf) = &mut self.state.borrow_mut().pdf {
                if let Some(find) = &mut pdf.find {
                    find.step(forward, &pdf.indices);
                }
            }
            self.update_find(true);
        }
    }

    unsafe fn set_position(&self, position: Option<(usize, usize)>) {
        unsafe {
            let text = position.map(|(current, total)| {
                CString::new(format!("{} of {total}", current + 1)).unwrap()
            });
            gtk::gtk_label_set_text(
                self.position.cast(),
                text.as_ref().map_or(c"".as_ptr(), |text| text.as_ptr()),
            );
            if let Some((current, _)) = position {
                self.sidebar.current(current);
            }
        }
    }

    unsafe fn update_position(&self) {
        unsafe {
            let state = self.state.borrow();
            let top = gtk::gtk_adjustment_get_value(self.scroll);
            let position = state.pdf.as_ref().and_then(|pdf| {
                pdf.layout
                    .anchor(top)
                    .map(|(slot, _)| (slot, pdf.layout.len()))
            });
            drop(state);
            self.set_position(position);
        }
    }

    pub unsafe fn jump(&self, slot: usize) {
        unsafe {
            if gtk::gtk_widget_get_visible(self.flow.scroll) != 0 {
                self.flow.jump(slot);
                self.focus();
                return;
            }
            self.go_to(slot);
            gtk::gtk_widget_grab_focus(self.canvas);
        }
    }

    unsafe fn go_to(&self, slot: usize) {
        unsafe {
            let top = self
                .state
                .borrow()
                .pdf
                .as_ref()
                .and_then(|pdf| (slot < pdf.layout.len()).then(|| pdf.layout.frame(slot).y));
            if let Some(top) = top {
                gtk::gtk_adjustment_set_value(self.scroll, top);
            }
        }
    }

    unsafe fn show_path(&self, shell: &Shell, path: &Path) {
        use std::os::unix::ffi::OsStrExt;
        self.state.borrow_mut().path = Some(path.to_owned());
        unsafe {
            let basename = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let display = CString::new(basename.as_bytes()).unwrap_or_default();
            gtk::gtk_label_set_text(shell.title, display.as_ptr());
            gtk::gtk_window_set_title(shell.window, display.as_ptr());
            if let Ok(name) = CString::new(path.as_os_str().as_bytes()) {
                let file = gio::g_file_new_for_path(name.as_ptr());
                let old = shell.picked.replace(file);
                if !old.is_null() {
                    gobject_sys::g_object_unref(old.cast());
                }
                let action =
                    gio::g_action_map_lookup_action(shell.window.cast(), c"show-folder".as_ptr());
                gio::g_simple_action_set_enabled(action.cast(), 1);
            }
        }
    }

    unsafe fn show_empty(&self, message: &std::ffi::CStr) {
        unsafe {
            gtk::gtk_widget_set_visible(self.canvas, 0);
            gtk::gtk_widget_set_visible(self.bar, 0);
            gtk::gtk_label_set_text(self.status, message.as_ptr());
            gtk::gtk_widget_set_visible(self.empty, 1);
        }
    }

    unsafe fn receive(&self, shell: &Shell, response: Response) {
        unsafe {
            if let Response::FlowPreview(_, doc) = response {
                if !self.state.borrow().queue.pending() {
                    self.show_flow(shell, doc);
                }
                return;
            }
            let mut state = self.state.borrow_mut();
            state.queue.working = false;
            let pending = state.queue.pending();
            match response {
                Response::Opened(path, result) => {
                    state.queue.opened();
                    let reloading = std::mem::take(&mut state.reloading);
                    if pending {
                        return;
                    }
                    if reloading {
                        let same = matches!((&result, &state.pdf), (Ok(Opened::Pdf(pages)), Some(pdf))
                            if pages.len() == pdf.pages.len());
                        drop(state);
                        if same && let Ok(Opened::Pdf(pages)) = result {
                            self.reopened(shell, &path, pages);
                            return;
                        }
                        let leave = self.state.borrow_mut().saves.after_save.take();
                        self.clear(shell);
                        self.show_path(shell, &path);
                        if let Some(leave) = leave {
                            self.leave(shell, leave);
                            return;
                        }
                        state = self.state.borrow_mut();
                    }
                    match result {
                        Ok(Opened::Pdf(pages)) => {
                            let count = pages.len();
                            state.pdf = Some(pdf::Pdf::new(pages, margin_mode(shell)));
                            state.queue.check_wanted = true;
                            state.queue.outline_wanted = true;
                            drop(state);
                            self.sidebar.reset(count);
                            self.set_position(Some((0, count)));
                            document_find(shell, true);
                            gtk::gtk_widget_set_visible(self.empty, 0);
                            gtk::gtk_widget_set_visible(self.canvas, 1);
                            gtk::gtk_widget_grab_focus(self.canvas);
                            shell.resize(680, 880);
                            gtk::gtk_adjustment_set_value(self.scroll, 0.);
                            self.sync_edits(shell);
                            self.layout(
                                shell,
                                gtk::gtk_widget_get_width(self.canvas),
                                gtk::gtk_widget_get_height(self.canvas),
                            );
                        }
                        Ok(Opened::Flow(doc)) => {
                            drop(state);
                            self.show_flow(shell, doc);
                        }
                        Err(error) => {
                            drop(state);
                            self.flow.clear();
                            document_find(shell, false);
                            self.error.show(shell, path, error);
                        }
                    }
                }
                Response::Rendered(key, result) if !pending => {
                    let unreadable = result.is_err()
                        && state
                            .pdf
                            .as_mut()
                            .is_some_and(|pdf| pdf.unreadable.insert(key.page));
                    if state.queue.thumbnail {
                        self.sidebar.receive(key, result.ok());
                    } else if let Some(pdf) = &mut state.pdf {
                        let top = gtk::gtk_adjustment_get_value(self.scroll);
                        let height = gtk::gtk_adjustment_get_page_size(self.scroll);
                        let scale = shell.client_area().map_or(1., |area| area.scale);
                        let target = self.pending_theme.get();
                        let current = theme(shell);
                        pdf.receive(
                            key,
                            result,
                            top,
                            height,
                            scale,
                            target.unwrap_or(current),
                            target.map(|_| current),
                        );
                        let changed = pdf.validate_visible(top, height, scale, theme(shell));
                        drop(state);
                        if changed {
                            self.refresh(shell);
                        } else {
                            gtk::gtk_widget_queue_draw(self.canvas);
                        }
                    }
                    if unreadable {
                        self.sync_edits(shell);
                    }
                }
                Response::Editability(token, result) if token == state.token => {
                    state.editable = Some(result);
                    drop(state);
                    self.sync_edits(shell);
                }
                Response::SavedCopy(token, result) | Response::SavedInPlace(token, result)
                    if token == state.token =>
                {
                    drop(state);
                    self.saved(shell, result);
                }
                Response::Outline(token, outline) if !pending && token == state.token => {
                    drop(state);
                    self.sidebar.set_outline(outline);
                }
                Response::SearchPage(token, page, hits) if !pending => {
                    let reveal = state
                        .pdf
                        .as_mut()
                        .and_then(|pdf| pdf.find.as_mut())
                        .is_some_and(|find| find.receive(token, page, hits));
                    drop(state);
                    self.update_find(reveal);
                }
                Response::Text(page, glyphs) if !pending => {
                    if let Some(pdf) = &mut state.pdf {
                        pdf.glyphs = Some((page, glyphs));
                        gtk::gtk_widget_queue_draw(self.canvas);
                    }
                }
                Response::MeasuredMargins(token, page, bounds)
                    if !pending && token == state.token =>
                {
                    let changed = state
                        .pdf
                        .as_mut()
                        .is_some_and(|pdf| pdf.measured(page, bounds, self.scroll_end.get() != 0));
                    drop(state);
                    if changed {
                        self.refresh(shell);
                    }
                }
                _ => {}
            }
        }
    }

    /// Puts the saved file in place of the one on screen, at the same place and zoom.
    unsafe fn reopened(&self, shell: &Shell, path: &Path, pages: Vec<crate::document::Page>) {
        unsafe {
            let (top, page) = (
                gtk::gtk_adjustment_get_value(self.scroll),
                gtk::gtk_adjustment_get_page_size(self.scroll),
            );
            let count = pages.len();
            let (top, total, leave) = {
                let mut state = self.state.borrow_mut();
                let mut pdf = pdf::Pdf::new(pages, margin_mode(shell));
                let top = state.pdf.take().map_or(0., |before| pdf.adopt(before, top));
                let total = pdf.layout.height;
                state.pdf = Some(pdf);
                state.editable = None;
                state.queue.check_wanted = true;
                state.queue.outline_wanted = true;
                (top, total, state.saves.after_save.take())
            };
            self.show_path(shell, path);
            self.sidebar.reopen(count);
            self.move_to(top, total, page);
            self.sync_edits(shell);
            self.refresh(shell);
            self.find_again(shell);
            if let Some(leave) = leave {
                self.leave(shell, leave);
            }
        }
    }

    unsafe fn show_flow(&self, shell: &Shell, doc: crate::document::flow::FlowDoc) {
        unsafe {
            let visible = gtk::gtk_widget_get_visible(self.flow.scroll) != 0;
            gtk::gtk_widget_set_visible(self.empty, 0);
            self.flow.append(shell, doc);
            if !visible {
                shell.resize(760, 880);
                document_find(shell, true);
                self.focus();
            }
        }
    }

    pub unsafe fn layout(&self, shell: &Shell, width: i32, height: i32) {
        unsafe {
            if shell.client_area().is_none() || width <= 0 || height <= 0 {
                return;
            }
            let top = gtk::gtk_adjustment_get_value(self.scroll);
            let page = f64::from(height);
            let mut state = self.state.borrow_mut();
            let Some(pdf) = &mut state.pdf else { return };
            let scale = shell.client_area().map_or(1., |area| area.scale);
            let (mut top, mut total) = pdf.resize(f64::from(width), top);
            if pdf.validate_visible(top, page, scale, theme(shell)) {
                (top, total) = pdf.resize(f64::from(width), top);
            }
            drop(state);
            self.move_to(top, total, page);
            self.update_position();
            self.pump(shell);
        }
    }

    pub unsafe fn refresh(&self, shell: &Shell) {
        unsafe {
            self.sidebar.redraw();
            self.error.redraw();
            let theme = theme(shell);
            self.flow.colors(theme, marks(shell, theme));
            self.layout(
                shell,
                gtk::gtk_widget_get_width(self.canvas),
                gtk::gtk_widget_get_height(self.canvas),
            );
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn theme(shell: &Shell) -> Theme {
    if shell.dark.get() {
        Theme::Dark
    } else {
        Theme::Light
    }
}

fn margin_mode(shell: &Shell) -> crate::reader::margins::Mode {
    use crate::reader::margins::Mode;
    match shell.prefs.borrow().margins {
        1 => Mode::Vertical,
        2 => Mode::All,
        _ => Mode::Original,
    }
}

fn marks(shell: &Shell, theme: Theme) -> crate::colors::Marks {
    let prefs = shell.prefs.borrow();
    crate::colors::Prefs {
        accent: prefs.accent,
        select: prefs.select,
        ..Default::default()
    }
    .marks(theme)
}

unsafe fn document_find(shell: &Shell, available: bool) {
    unsafe {
        for name in [c"find", c"find-next", c"find-previous", c"find-close"] {
            let action = gio::g_action_map_lookup_action(shell.window.cast(), name.as_ptr());
            gio::g_simple_action_set_enabled(action.cast(), i32::from(available));
        }
    }
}

unsafe extern "C" fn files_dropped(
    _: *mut gtk::GtkDropTarget,
    value: *const gobject_sys::GValue,
    _: f64,
    _: f64,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let list = gobject_sys::g_value_get_boxed(value).cast::<gdk4_sys::GdkFileList>();
        if list.is_null() {
            return 0;
        }
        let first = gdk4_sys::gdk_file_list_get_files(list);
        if first.is_null() {
            return 0;
        }
        let mut next = first;
        super::opening::open_files(
            &*data.cast::<Shell>(),
            std::iter::from_fn(move || {
                let entry = next.as_ref()?;
                next = entry.next;
                Some(entry.data.cast())
            }),
        );
        glib_sys::g_slist_free(first);
        1
    }
}

unsafe extern "C" fn ready(_: i32, _: glib_sys::GIOCondition, data: *mut c_void) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let reader = &shell.reader;
        let mut buffer = [0_u8; 256];
        while matches!(reader.pipe.borrow_mut().read(&mut buffer), Ok(n) if n > 0) {}
        while let Ok(response) = reader.rx.try_recv() {
            reader.receive(shell, response);
        }
        reader.finish_theme(shell);
        reader.pump(shell);
        1
    }
}

unsafe extern "C" fn resized(
    _: *mut gtk::GtkDrawingArea,
    width: i32,
    height: i32,
    data: *mut c_void,
) {
    let shell = unsafe { &*data.cast::<Shell>() };
    unsafe { shell.reader.layout(shell, width, height) };
}

unsafe extern "C" fn draw(
    _: *mut gtk::GtkDrawingArea,
    cr: *mut cairo_sys::cairo_t,
    width: i32,
    height: i32,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let reader = &shell.reader;
        if let Some(pdf) = &reader.state.borrow().pdf {
            let top = gtk::gtk_adjustment_get_value(reader.scroll);
            let scale = shell.client_area().map_or(1., |area| area.scale);
            let theme = theme(shell);
            pdf.draw(
                cr,
                f64::from(width),
                f64::from(height),
                top,
                scale,
                theme,
                marks(shell, theme),
            );
        }
    }
}

unsafe extern "C" fn scrolled(_: *mut gtk::GtkAdjustment, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let source = shell.reader.scroll_end.replace(0);
        if source != 0 {
            glib_sys::g_source_remove(source);
        }
        shell
            .reader
            .scroll_end
            .set(glib_sys::g_timeout_add(140, Some(scroll_finished), data));
        gtk::gtk_widget_queue_draw(shell.reader.canvas);
        shell.reader.update_position();
        shell.reader.pump(shell);
    }
}

unsafe extern "C" fn scroll_finished(data: *mut c_void) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let reader = &shell.reader;
        reader.scroll_end.set(0);
        let changed = reader
            .state
            .borrow_mut()
            .pdf
            .as_mut()
            .is_some_and(pdf::Pdf::finish_scroll);
        if changed {
            reader.refresh(shell);
        }
        0
    }
}

unsafe extern "C" fn wheel_scrolled(
    controller: *mut gtk::GtkEventControllerScroll,
    dx: f64,
    dy: f64,
    data: *mut c_void,
) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let reader = &shell.reader;
        let wheel = gtk::gtk_event_controller_scroll_get_unit(controller)
            == gdk4_sys::GDK_SCROLL_UNIT_WHEEL;
        let step = if wheel { 40. } else { 1. };
        let keys = gtk::gtk_event_controller_get_current_event_state(controller.cast());
        if keys & gdk4_sys::GDK_CONTROL_MASK != 0 {
            let factor = 1.25_f64.powf(-dy * step / 40.);
            reader.zoom(shell, Some(factor), Some(reader.pointer.get()));
            return 1;
        }
        let (dx, dy) = if keys & gdk4_sys::GDK_SHIFT_MASK != 0 {
            (dx + dy, 0.)
        } else {
            (dx, dy)
        };
        if dx != 0.
            && let Some(pdf) = &mut reader.state.borrow_mut().pdf
        {
            pdf.pan_by(dx * step);
            gtk::gtk_widget_queue_draw(reader.canvas);
        }
        let top = gtk::gtk_adjustment_get_value(reader.scroll);
        gtk::gtk_adjustment_set_value(reader.scroll, top + dy * step);
        1
    }
}

unsafe extern "C" fn pointer_moved(
    _: *mut gtk::GtkEventControllerMotion,
    x: f64,
    y: f64,
    data: *mut c_void,
) {
    unsafe { (*data.cast::<Shell>()).reader.pointer.set((x, y)) }
}

unsafe extern "C" fn pinch_started(
    _: *mut gtk::GtkGesture,
    _: *mut gdk4_sys::GdkEventSequence,
    data: *mut c_void,
) {
    unsafe { (*data.cast::<Shell>()).reader.pinch.set(1.) }
}

unsafe extern "C" fn pinched(pinch: *mut gtk::GtkGestureZoom, scale: f64, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let reader = &shell.reader;
        if scale > 0. {
            let factor = scale / reader.pinch.replace(scale);
            let (mut x, mut y) = reader.pointer.get();
            gtk::gtk_gesture_get_bounding_box_center(pinch.cast(), &mut x, &mut y);
            reader.zoom(shell, Some(factor), Some((x, y)));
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
        if state & gdk::GDK_CONTROL_MASK != 0 && key as i32 == gdk::GDK_KEY_c {
            if let Some(text) = shell
                .reader
                .state
                .borrow()
                .pdf
                .as_ref()
                .and_then(pdf::Pdf::copy)
            {
                if let Ok(text) = CString::new(text) {
                    let clipboard = gtk::gtk_widget_get_clipboard(shell.reader.canvas);
                    gdk::gdk_clipboard_set_text(clipboard, text.as_ptr());
                    return 1;
                }
            }
        }
        if state & (gdk::GDK_ALT_MASK | gdk::GDK_CONTROL_MASK | gdk::GDK_SUPER_MASK) != 0 {
            return 0;
        }
        let scroll = (*data.cast::<Shell>()).reader.scroll;
        let top = gtk::gtk_adjustment_get_value(scroll);
        let step = gtk::gtk_adjustment_get_step_increment(scroll);
        let page = gtk::gtk_adjustment_get_page_increment(scroll);
        let value = match key as i32 {
            gdk::GDK_KEY_Up => top - step,
            gdk::GDK_KEY_Down => top + step,
            gdk::GDK_KEY_Page_Up => top - page,
            gdk::GDK_KEY_Page_Down => top + page,
            gdk::GDK_KEY_space if state & gdk::GDK_SHIFT_MASK != 0 => top - page,
            gdk::GDK_KEY_space => top + page,
            gdk::GDK_KEY_Home => 0.,
            gdk::GDK_KEY_End => gtk::gtk_adjustment_get_upper(scroll),
            _ => return 0,
        };
        gtk::gtk_adjustment_set_value(scroll, value);
        1
    }
}

unsafe extern "C" fn select_start(_: *mut gtk::GtkGestureDrag, x: f64, y: f64, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let reader = &shell.reader;
        gtk::gtk_widget_grab_focus(reader.canvas);
        reader.drag.set((x, y));
        if let Some(pdf) = &mut reader.state.borrow_mut().pdf {
            pdf.select_start(x, y + gtk::gtk_adjustment_get_value(reader.scroll));
        }
        gtk::gtk_widget_queue_draw(reader.canvas);
        reader.pump(shell);
    }
}

unsafe extern "C" fn select_drag(_: *mut gtk::GtkGestureDrag, dx: f64, dy: f64, data: *mut c_void) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let reader = &shell.reader;
        let (x, y) = reader.drag.get();
        if let Some(pdf) = &mut reader.state.borrow_mut().pdf {
            pdf.select_end(
                x + dx,
                y + dy + gtk::gtk_adjustment_get_value(reader.scroll),
            );
        }
        gtk::gtk_widget_queue_draw(reader.canvas);
    }
}
