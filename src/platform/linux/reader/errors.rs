use std::{
    ffi::{CStr, CString, c_void},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    ptr,
};

use cairo_sys as cairo;
use gio_sys as gio;
use gtk4_sys as gtk;

use crate::document::{OpenError, flow::Format};

use super::{Shell, connect, css};

pub(super) struct ErrorView {
    action: *mut gtk::GtkWidget,
    file: *mut gtk::GtkLabel,
    tear: *mut gtk::GtkWidget,
    open: *mut gtk::GtkWidget,
    other_app: std::cell::Cell<*mut gio::GAppInfo>,
}

impl ErrorView {
    pub unsafe fn new(
        body: *mut gtk::GtkWidget,
        open: *mut gtk::GtkWidget,
        viewport: *mut gtk::GtkWidget,
    ) -> Self {
        unsafe {
            let file = gtk::gtk_label_new(ptr::null());
            css(file, c"error-file");
            gtk::gtk_label_set_xalign(file.cast(), 0.);
            gtk::gtk_label_set_ellipsize(file.cast(), pango_sys::PANGO_ELLIPSIZE_MIDDLE);
            gtk::gtk_widget_set_visible(file, 0);
            gtk::gtk_box_insert_child_after(body.cast(), file, open);
            let action = gtk::gtk_button_new();
            css(action, c"open");
            gtk::gtk_widget_set_halign(action, gtk::GTK_ALIGN_START);
            gtk::gtk_widget_set_margin_top(action, 12);
            gtk::gtk_widget_set_visible(action, 0);
            gtk::gtk_widget_set_focus_on_click(action, 0);
            gtk::gtk_box_append(body.cast(), action);
            let tear = gtk::gtk_drawing_area_new();
            gtk::gtk_widget_set_can_target(tear, 0);
            gtk::gtk_widget_set_visible(tear, 0);
            gtk::gtk_overlay_add_overlay(viewport.cast(), tear);
            Self {
                action,
                file: file.cast(),
                tear,
                open,
                other_app: std::cell::Cell::new(ptr::null_mut()),
            }
        }
    }

    pub unsafe fn connect(&self, shell: *mut Shell) {
        unsafe {
            gtk::gtk_drawing_area_set_draw_func(
                self.tear.cast(),
                Some(draw_sheet),
                shell.cast(),
                None,
            )
        }
    }

    pub unsafe fn hide(&self) {
        unsafe {
            gobject_sys::g_clear_object(self.other_app.as_ptr().cast());
            gtk::gtk_widget_set_visible(self.action, 0);
            gtk::gtk_widget_set_visible(self.file.cast(), 0);
            gtk::gtk_widget_set_visible(self.tear, 0);
            gtk::gtk_widget_set_visible(self.open, 1);
        }
    }

    pub unsafe fn redraw(&self) {
        unsafe { gtk::gtk_widget_queue_draw(self.tear) }
    }

    pub unsafe fn show(&self, shell: &Shell, path: PathBuf, error: OpenError) {
        unsafe {
            let detail = CString::new(explain(&path, &error)).unwrap_or_default();
            let basename = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let filename = CString::new(basename.as_bytes()).unwrap_or_default();
            shell.reader.show_empty(&detail);
            shell.resize(480, 621);
            gtk::gtk_widget_set_visible(self.open, 0);
            gtk::gtk_label_set_text(self.file, filename.as_ptr());
            gtk::gtk_widget_set_visible(self.file.cast(), 1);
            let shape = match error {
                OpenError::Damaged => 1,
                OpenError::Unsupported | OpenError::TooLarge => 2,
                _ => 0,
            };
            let action = if shape == 2 {
                self.recovery(shell)
            } else if matches!(error, OpenError::Password | OpenError::WrongPassword) {
                Some((c"win.retry", c"Unlock PDF".to_owned()))
            } else {
                None
            };
            let (action, text) =
                action.unwrap_or_else(|| (c"win.show-folder", c"Show in Folder".to_owned()));
            gtk::gtk_button_set_label(self.action.cast(), text.as_ptr());
            gtk::gtk_actionable_set_action_name(self.action.cast(), action.as_ptr());
            gtk::gtk_widget_set_visible(self.action, 1);
            gobject_sys::g_object_set_data(
                self.tear.cast(),
                c"griffo-sheet".as_ptr(),
                shape as *mut c_void,
            );
            gtk::gtk_widget_set_visible(self.tear, i32::from(shape != 0));
            gtk::gtk_widget_queue_draw(self.tear);
            if matches!(error, OpenError::Password | OpenError::WrongPassword) {
                self.password(shell, path);
            } else if matches!(error, OpenError::Damaged | OpenError::Io(_)) {
                shell.reader.watch_error(shell);
            }
        }
    }

    unsafe fn recovery(&self, shell: &Shell) -> Option<(&'static CStr, CString)> {
        unsafe {
            if shell.picked.get().is_null() {
                return None;
            }
            let app = gio::g_file_query_default_handler(
                shell.picked.get(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if app.is_null() {
                return None;
            }
            let id = gio::g_app_info_get_id(app);
            if !id.is_null() && CStr::from_ptr(id) == c"com.elevatesoft.Griffo.desktop" {
                gobject_sys::g_object_unref(app.cast());
                return None;
            }
            let name = gio::g_app_info_get_display_name(app);
            if name.is_null() {
                gobject_sys::g_object_unref(app.cast());
                return None;
            }
            self.other_app.set(app);
            let text = CString::new(format!(
                "Open in {}",
                CStr::from_ptr(name).to_string_lossy()
            ))
            .ok()?;
            Some((c"win.open-associated", text))
        }
    }

    pub unsafe fn launch(&self, shell: &Shell) {
        unsafe {
            if self.other_app.get().is_null() || shell.picked.get().is_null() {
                return;
            }
            let mut file = glib_sys::GList {
                data: shell.picked.get().cast(),
                next: ptr::null_mut(),
                prev: ptr::null_mut(),
            };
            if gio::g_app_info_launch(
                self.other_app.get(),
                &mut file,
                ptr::null_mut(),
                ptr::null_mut(),
            ) == 0
            {
                gtk::gtk_label_set_text(
                    shell.message,
                    c"The associated app couldn’t open this file.".as_ptr(),
                );
            }
        }
    }

    unsafe fn password(&self, shell: &Shell, path: PathBuf) {
        unsafe {
            let dialog = gtk::gtk_dialog_new();
            let window = dialog.cast::<gtk::GtkWindow>();
            gtk::gtk_window_set_title(window, c"Unlock PDF".as_ptr());
            gtk::gtk_window_set_transient_for(window, shell.window);
            gtk::gtk_window_set_modal(window, 1);
            gtk::gtk_window_set_destroy_with_parent(window, 1);
            let entry = gtk::gtk_password_entry_new();
            super::super::label(entry, c"PDF password");
            gtk::gtk_password_entry_set_show_peek_icon(entry.cast(), 1);
            let valid = gtk::gtk_dialog_add_button(
                dialog.cast(),
                c"Open".as_ptr(),
                gtk::GTK_RESPONSE_ACCEPT,
            );
            gtk::gtk_dialog_add_button(dialog.cast(), c"Cancel".as_ptr(), gtk::GTK_RESPONSE_CANCEL);
            gtk::gtk_window_set_default_widget(window, valid);
            let box_ = gtk::gtk_dialog_get_content_area(dialog.cast());
            for side in [
                gtk::gtk_widget_set_margin_start,
                gtk::gtk_widget_set_margin_end,
                gtk::gtk_widget_set_margin_top,
                gtk::gtk_widget_set_margin_bottom,
            ] {
                side(box_.cast(), 16);
            }
            gtk::gtk_box_append(box_, entry);
            let data = Box::into_raw(Box::new(Password {
                path,
                entry,
                shell: ptr::from_ref(shell),
            }));
            gobject_sys::g_object_set_data_full(
                window.cast(),
                c"griffo-password".as_ptr(),
                data.cast(),
                Some(drop_password),
            );
            connect!(dialog, c"response", password_done, data);
            connect!(entry, c"activate", password_enter, dialog);
            gtk::gtk_window_present(window);
            gtk::gtk_widget_grab_focus(entry);
        }
    }
}

impl Drop for ErrorView {
    fn drop(&mut self) {
        unsafe { gobject_sys::g_clear_object(self.other_app.as_ptr().cast()) }
    }
}

struct Password {
    path: PathBuf,
    entry: *mut gtk::GtkWidget,
    shell: *const Shell,
}

unsafe extern "C" fn password_enter(_: *mut gtk::GtkPasswordEntry, data: *mut c_void) {
    unsafe { gtk::gtk_dialog_response(data.cast(), gtk::GTK_RESPONSE_ACCEPT) }
}

unsafe extern "C" fn password_done(dialog: *mut gtk::GtkDialog, response: i32, data: *mut c_void) {
    unsafe {
        if response == gtk::GTK_RESPONSE_ACCEPT {
            let prompt = &*data.cast::<Password>();
            let shell = &*prompt.shell;
            let value =
                CStr::from_ptr(gtk::gtk_editable_get_text(prompt.entry.cast())).to_string_lossy();
            shell
                .reader
                .open(shell, prompt.path.clone(), Some(value.into_owned()));
        }
        gtk::gtk_window_destroy(dialog.cast());
    }
}

unsafe extern "C" fn drop_password(data: *mut c_void) {
    unsafe { drop(Box::from_raw(data.cast::<Password>())) }
}

fn explain(path: &Path, error: &OpenError) -> String {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let pdf = extension.as_deref() == Some("pdf");
    let kind = match Format::for_path(path) {
        Some(Format::Docx) => "DOCX file",
        Some(Format::Rtf) => "RTF file",
        Some(Format::Markdown) => "Markdown file",
        Some(Format::Text) => "text file",
        Some(Format::Code(_)) => "source file",
        Some(Format::Html) => "HTML file",
        Some(Format::Epub) => "EPUB book",
        Some(Format::Odt) => "ODT file",
        None if pdf => "PDF",
        None => "file",
    };
    match error {
        OpenError::Damaged if pdf && pdf_ends_early(path) => "This PDF can’t be read. The end of the file is missing, which usually means a download stopped early.".into(),
        OpenError::Damaged => {
            format!("This {kind} can’t be read. The file is damaged or incomplete.")
        }
        OpenError::Unsupported if pdf => "This PDF uses features Griffo can’t open.".into(),
        OpenError::Unsupported => match extension.as_deref() {
            Some("key") => "Griffo can’t open Keynote files.".into(),
            Some("odp" | "ppt" | "pptx") => "Griffo can’t open presentations.".into(),
            Some(ext) if ext.len() < 32 && !ext.chars().any(char::is_control) => {
                format!("Griffo can’t open .{ext} files.")
            }
            _ => "Griffo can’t open this kind of file.".into(),
        },
        OpenError::TooLarge => format!("This {kind} is larger than Griffo can open."),
        OpenError::Io(error) if error.kind() == std::io::ErrorKind::NotFound => {
            "This file is no longer here.".into()
        }
        OpenError::Io(_) => format!("This {kind} couldn’t be read."),
        error => error.to_string(),
    }
}

fn pdf_ends_early(path: &Path) -> bool {
    let read = || {
        let mut file = File::open(path)?;
        let mut signature = [0; 1024];
        let n = file.read(&mut signature)?;
        if !signature[..n].windows(5).any(|word| word == b"%PDF-") {
            return Ok(false);
        }
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(2048)))?;
        let mut tail = Vec::new();
        file.take(2048).read_to_end(&mut tail)?;
        std::io::Result::Ok(!tail.windows(5).any(|word| word == b"%%EOF"))
    };
    read().unwrap_or(false)
}

#[cfg(test)]
#[test]
fn only_a_pdf_header_can_lead_to_the_missing_end_message() {
    let root = std::env::temp_dir().join(format!("griffo-signature-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("download.pdf");
    let mut results = Vec::new();
    for contents in [
        &b"<!DOCTYPE html><p>A web page, not a PDF.</p>"[..],
        &b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\n"[..],
        &b"%PDF-1.7\nstartxref\n0\n%%EOF\n"[..],
    ] {
        std::fs::write(&path, contents).unwrap();
        results.push(pdf_ends_early(&path));
    }
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(results, [false, true, false]);
}

/// The torn edge of the damaged file design, every 4 px across 480, in half pixels.
const TORN_TOP: i32 = 680;
const TORN_FLAP: [u8; 121] = [
    156, 154, 152, 152, 151, 149, 147, 145, 141, 139, 138, 137, 134, 132, 132, 131, 128, 125, 122,
    119, 116, 113, 111, 109, 105, 103, 104, 104, 103, 103, 104, 103, 102, 101, 100, 99, 95, 93, 92,
    92, 92, 91, 89, 91, 91, 92, 92, 92, 91, 92, 91, 91, 89, 87, 86, 85, 83, 85, 88, 88, 88, 89, 92,
    93, 94, 94, 94, 96, 97, 99, 102, 103, 103, 105, 107, 110, 109, 107, 104, 103, 104, 104, 103,
    101, 98, 96, 95, 92, 89, 86, 84, 82, 78, 75, 73, 70, 68, 66, 64, 61, 57, 53, 50, 46, 43, 41,
    42, 40, 37, 35, 35, 36, 37, 37, 35, 33, 31, 31, 29, 26, 25,
];
const TORN_EDGE: [u8; 121] = [
    173, 174, 172, 171, 169, 168, 167, 165, 161, 155, 153, 151, 150, 148, 145, 143, 142, 139, 138,
    134, 130, 128, 127, 129, 125, 122, 123, 123, 122, 123, 124, 119, 116, 115, 113, 111, 104, 98,
    94, 94, 93, 92, 90, 91, 92, 93, 93, 93, 92, 93, 93, 96, 97, 98, 98, 96, 97, 98, 99, 101, 99,
    100, 102, 103, 104, 101, 103, 103, 103, 107, 113, 115, 117, 120, 122, 125, 126, 126, 126, 124,
    126, 128, 128, 125, 122, 119, 116, 111, 106, 104, 99, 93, 87, 84, 82, 76, 74, 72, 68, 65, 63,
    60, 55, 52, 50, 49, 50, 50, 48, 45, 42, 44, 46, 45, 41, 37, 33, 32, 30, 27, 26,
];

unsafe extern "C" fn draw_sheet(
    surface: *mut gtk::GtkDrawingArea,
    cr: *mut cairo::cairo_t,
    width: i32,
    height: i32,
    data: *mut c_void,
) {
    unsafe {
        let shell = &*data.cast::<Shell>();
        let shape =
            gobject_sys::g_object_get_data(surface.cast(), c"griffo-sheet".as_ptr()) as usize;
        let dark = shell.dark.get();
        let paper = if dark { 79. / 255. } else { 207. / 255. };
        let flap = if dark { 51. / 255. } else { 235. / 255. };
        let w = f64::from(width);
        let h = f64::from(height);
        let y = |y| (f64::from(y) - 92.) * h / 1242.;
        if shape == 1 {
            for (edge, gray) in [(&TORN_FLAP, flap), (&TORN_EDGE, paper)] {
                cairo::cairo_set_source_rgb(cr, gray, gray, gray);
                cairo::cairo_move_to(cr, 0., h);
                for (index, height) in edge.iter().enumerate() {
                    cairo::cairo_line_to(
                        cr,
                        w * index as f64 / 120.,
                        y(TORN_TOP + i32::from(*height)),
                    );
                }
                cairo::cairo_line_to(cr, w, h);
                cairo::cairo_close_path(cr);
                cairo::cairo_fill(cr);
            }
        } else if shape == 2 {
            cairo::cairo_set_source_rgb(cr, paper, paper, paper);
            cairo::cairo_rectangle(cr, 0., y(773), w, h - y(773));
            cairo::cairo_fill(cr);
            cairo::cairo_set_source_rgb(cr, flap, flap, flap);
            cairo::cairo_move_to(cr, 0., y(521));
            cairo::cairo_line_to(cr, w, y(493));
            cairo::cairo_line_to(cr, w, y(773));
            cairo::cairo_line_to(cr, 0., y(773));
            cairo::cairo_close_path(cr);
            cairo::cairo_fill(cr);
        }
    }
}

pub(super) unsafe extern "C" fn file_changed(
    _: *mut gio::GFileMonitor,
    _: *mut gio::GFile,
    _: *mut gio::GFile,
    event: gio::GFileMonitorEvent,
    data: *mut c_void,
) {
    unsafe {
        if matches!(
            event,
            gio::G_FILE_MONITOR_EVENT_CHANGES_DONE_HINT
                | gio::G_FILE_MONITOR_EVENT_MOVED_IN
                | gio::G_FILE_MONITOR_EVENT_RENAMED
        ) {
            let shell = &*data.cast::<Shell>();
            shell.reader.retry(shell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_and_damaged_are_not_conflated() {
        assert_eq!(
            explain(Path::new("sample.key"), &OpenError::Unsupported),
            "Griffo can’t open Keynote files."
        );
        assert_eq!(
            explain(Path::new("sample.docx"), &OpenError::Damaged),
            "This DOCX file can’t be read. The file is damaged or incomplete."
        );
    }
}
