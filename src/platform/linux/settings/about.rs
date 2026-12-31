use std::{
    cell::Cell,
    fs,
    path::{Component, Path, PathBuf},
    ptr,
    rc::Rc,
};

use gtk4_sys as gtk;

use super::{Page, Panel, button, c_string, clicked, css, put, text};

pub(super) unsafe fn overview(panel: &Panel) -> *mut gtk::GtkWidget {
    unsafe {
        let body = gtk::gtk_fixed_new();
        let data = if panel.shell().dark.get() {
            include_bytes!("../../../../linux/griffo-about-dark.svg")
        } else {
            include_bytes!("../../../../linux/griffo-about-light.svg")
        };
        let bytes = glib_sys::g_bytes_new_static(data.as_ptr().cast(), data.len());
        let texture = gdk4_sys::gdk_texture_new_from_bytes(bytes, ptr::null_mut());
        glib_sys::g_bytes_unref(bytes);
        let picture = gtk::gtk_picture_new_for_paintable(texture.cast());
        if !texture.is_null() {
            gobject_sys::g_object_unref(texture.cast());
        }
        gtk::gtk_picture_set_can_shrink(picture.cast(), 1);
        put(body, picture, 24, 24, 96, 96);
        let name = text("Griffo");
        css(name, c"strong");
        put(body, name, 152, 42, 316, 20);
        let version = text(concat!("Version ", env!("CARGO_PKG_VERSION")));
        css(version, c"secondary");
        put(body, version, 152, 62, 316, 20);
        let copyright = text("MIT License, © 2026 Elevatesoft");
        css(copyright, c"secondary");
        put(body, copyright, 152, 82, 316, 20);
        for (title, value, uri, y) in [
            (
                "GitHub",
                "elevatesoft/griffo",
                c"https://github.com/elevatesoft/griffo",
                146,
            ),
            (
                "Problems",
                "Report a problem",
                c"https://github.com/elevatesoft/griffo/issues/new",
                186,
            ),
        ] {
            put(body, text(title), 24, y, 124, 20);
            let link = gtk::gtk_link_button_new_with_label(uri.as_ptr(), c_string(value).as_ptr());
            css(link, c"quiet-button");
            css(link, c"about-link");
            gtk::gtk_widget_set_focus_on_click(link, 0);
            put(body, link, 148, y, -1, 20);
        }
        put(body, text("Licenses"), 24, 226, 124, 20);
        let link = button("Griffo and open-source libraries");
        css(link, c"about-link");
        put(body, link, 148, 226, -1, 20);
        let data = std::ptr::from_ref(panel);
        clicked(link, move || {
            (*data).page.set(Page::Licenses);
            (*data).render();
        });
        body
    }
}

struct Notice<'a> {
    name: &'a str,
    version: &'a str,
    license: &'a str,
    file: &'a str,
}

fn notice(line: &str) -> Option<Notice<'_>> {
    let mut parts = line.split('\t');
    let (name, version, license, file) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let mut path = Path::new(file).components();
    if name.is_empty()
        || license.is_empty()
        || parts.next().is_some()
        || !matches!(path.next(), Some(Component::Normal(_)))
        || path.next().is_some()
        || !file.ends_with(".txt")
    {
        return None;
    }
    Some(Notice {
        name,
        version,
        license,
        file,
    })
}

fn notice_path() -> Option<PathBuf> {
    std::env::var_os("GRIFFO_LINUX_LICENSES_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            let binary = std::env::current_exe().ok()?;
            Some(binary.parent()?.parent()?.join("share/griffo/licenses"))
        })
}

pub(super) unsafe fn licenses() -> *mut gtk::GtkWidget {
    unsafe {
        let scroll = gtk::gtk_scrolled_window_new();
        css(scroll, c"thin-scroll");
        css(scroll, c"licenses");
        gtk::gtk_scrolled_window_set_policy(
            scroll.cast(),
            gtk::GTK_POLICY_NEVER,
            gtk::GTK_POLICY_AUTOMATIC,
        );
        gtk::gtk_scrolled_window_set_overlay_scrolling(scroll.cast(), 0);
        let list = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 0);
        gtk::gtk_widget_set_margin_top(list, 8);
        gtk::gtk_widget_set_margin_bottom(list, 8);
        gtk::gtk_widget_set_margin_start(list, 16);
        gtk::gtk_widget_set_margin_end(list, 2);
        gtk::gtk_scrolled_window_set_child(scroll.cast(), list);
        let generated = notice_path().and_then(|dir| {
            fs::read_to_string(dir.join("index.tsv"))
                .ok()
                .map(|index| (dir, index))
        });
        let open = Rc::new(Cell::new(None));
        if let Some((dir, index)) = generated {
            for entry in index.lines().filter_map(notice) {
                let path = dir.join(entry.file);
                add_notice(
                    list,
                    entry.name,
                    entry.version,
                    entry.license,
                    open.clone(),
                    move || fs::read_to_string(&path).ok(),
                );
            }
        } else {
            add_notice(
                list,
                "Griffo",
                env!("CARGO_PKG_VERSION"),
                "MIT",
                open,
                || Some(include_str!("../../../../LICENSE").to_owned()),
            );
            let message = text("Library notices are available in the staged Linux build.");
            gtk::gtk_widget_set_margin_start(message, 8);
            gtk::gtk_widget_set_margin_top(message, 8);
            gtk::gtk_box_append(list.cast(), message);
        }
        scroll
    }
}

unsafe fn add_notice(
    list: *mut gtk::GtkWidget,
    name: &str,
    version: &str,
    license: &str,
    open: Rc<Cell<Option<[*mut gtk::GtkWidget; 2]>>>,
    read: impl Fn() -> Option<String> + 'static,
) {
    unsafe {
        let row = gtk::gtk_button_new();
        css(row, c"quiet-button");
        css(row, c"license-row");
        gtk::gtk_widget_set_focus_on_click(row, 0);
        let layout = gtk::gtk_fixed_new();
        let name = text(name);
        let license = text(license);
        css(license, c"secondary");
        gtk::gtk_label_set_ellipsize(name.cast(), pango_sys::PANGO_ELLIPSIZE_END);
        gtk::gtk_label_set_ellipsize(license.cast(), pango_sys::PANGO_ELLIPSIZE_END);
        put(layout, name, 8, 4, 284, 20);
        put(layout, license, 300, 4, 152, 20);
        gtk::gtk_widget_set_size_request(layout, 460, 28);
        gtk::gtk_button_set_child(row.cast(), layout);
        if !version.is_empty() {
            gtk::gtk_widget_set_tooltip_text(row, c_string(version).as_ptr());
        }
        gtk::gtk_box_append(list.cast(), row);
        clicked(row, move || {
            if let Some([opened, details]) = open.take() {
                hold_row(list, row, details);
                gtk::gtk_box_remove(list.cast(), details);
                gtk::gtk_widget_remove_css_class(opened, c"open".as_ptr());
                if opened == row {
                    return;
                }
            }
            let details = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 12);
            gtk::gtk_widget_set_margin_top(details, 8);
            gtk::gtk_widget_set_margin_bottom(details, 12);
            gtk::gtk_widget_set_margin_start(details, 8);
            gtk::gtk_widget_set_margin_end(details, 16);
            let notice =
                read().unwrap_or_else(|| "This license notice could not be read.".to_owned());
            for paragraph in notice.trim().split("\n\n") {
                let paragraph = text(paragraph);
                gtk::gtk_label_set_wrap(paragraph.cast(), 1);
                gtk::gtk_label_set_wrap_mode(paragraph.cast(), pango_sys::PANGO_WRAP_WORD_CHAR);
                gtk::gtk_label_set_selectable(paragraph.cast(), 1);
                gtk::gtk_box_append(details.cast(), paragraph);
            }
            gtk::gtk_box_insert_child_after(list.cast(), details, row);
            open.set(Some([row, details]));
            css(row, c"open");
        });
    }
}

/// Closing a notice above `row` must not carry the row away from the pointer.
unsafe fn hold_row(
    list: *mut gtk::GtkWidget,
    row: *mut gtk::GtkWidget,
    details: *mut gtk::GtkWidget,
) {
    unsafe {
        let (mut x, mut y) = (0.0, 0.0);
        gtk::gtk_widget_translate_coordinates(details, row, 0.0, 0.0, &mut x, &mut y);
        if y < 0.0 {
            let scroll = gtk::gtk_widget_get_ancestor(list, gtk::gtk_scrolled_window_get_type());
            let adjustment = gtk::gtk_scrolled_window_get_vadjustment(scroll.cast());
            let gone = gtk::gtk_widget_get_height(details)
                + gtk::gtk_widget_get_margin_top(details)
                + gtk::gtk_widget_get_margin_bottom(details);
            let value = gtk::gtk_adjustment_get_value(adjustment) - f64::from(gone);
            gtk::gtk_adjustment_set_value(adjustment, value.max(0.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::notice;

    #[test]
    fn executable_only_loads_plain_notice_filenames() {
        assert_eq!(
            notice("Griffo\t1.0.0\tMIT\tgriffo-1.0.0.txt").unwrap().file,
            "griffo-1.0.0.txt"
        );
        assert!(notice("bad\t1\tMIT\t../../private.txt").is_none());
    }
}
