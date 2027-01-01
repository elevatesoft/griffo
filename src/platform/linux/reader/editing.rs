use std::{
    collections::BTreeSet,
    ffi::{CStr, CString, c_void},
    io,
    path::{Path, PathBuf},
    ptr,
};

use gio_sys as gio;
use gtk4_sys as gtk;

use crate::{
    document::{Page, SaveError, copy_unedited, replace_existing},
    reader::save::{Finished, reason, refusal},
};

use super::{super::ask, Reader, Shell};

pub(in crate::platform::linux) const NOT_SAVED: &CStr = c"The PDF wasn’t saved";
const GONE: &str =
    "This file was moved or deleted after Griffo opened it. Use Save As to keep your changes.";

/// What waits for unsaved changes to be saved or dropped.
pub(in crate::platform::linux) enum Leave {
    Close,
    Open(PathBuf),
}

impl Reader {
    pub(super) fn busy(&self) -> bool {
        let state = self.state.borrow();
        state.saves.busy() || state.reloading
    }

    /// Shows what can be done now: commands, the delete icons, "Edited" and its dot.
    pub(super) unsafe fn sync_edits(&self, shell: &Shell) {
        unsafe {
            let busy = self.busy();
            let (saving, edited, zoom, deletable) = {
                let state = self.state.borrow();
                let pdf = state.pdf.as_ref();
                (
                    state.saves.busy(),
                    state.saves.edits.edited(),
                    pdf.map(super::pdf::Pdf::zoom),
                    matches!(state.editable, Some(Ok(())))
                        && pdf.is_some_and(|pdf| pdf.unreadable.is_empty()),
                )
            };
            let pdf = zoom.is_some();
            for (name, on) in [
                (c"save", edited && !busy),
                (c"save-as", pdf && !busy),
                (c"undo", edited && !busy),
                (c"delete-pages", deletable && !busy),
                (c"zoom-in", pdf),
                (c"zoom-out", pdf),
                (c"zoom-reset", pdf),
            ] {
                let action = gio::g_action_map_lookup_action(shell.window.cast(), name.as_ptr());
                gio::g_simple_action_set_enabled(action.cast(), i32::from(on));
            }
            self.sidebar.set_deletable(deletable && !busy);
            let percent = CString::new(format!("{:.0}%", zoom.unwrap_or(1.) * 100.)).unwrap();
            shell.show_zoom(pdf, &percent);
            shell.show_edited(
                if saving {
                    c" — Saving…"
                } else if edited {
                    c" — Edited"
                } else {
                    c""
                },
                edited,
            );
        }
    }

    pub unsafe fn delete_pages(&self, shell: &Shell, selected: &BTreeSet<usize>) {
        const REFUSED: &CStr = c"Pages can’t be deleted from this file";
        if selected.is_empty() || self.busy() {
            return;
        }
        let mut state = self.state.borrow_mut();
        let Some(pdf) = &state.pdf else {
            return;
        };
        let refused = if !pdf.unreadable.is_empty() {
            Some("Part of it can’t be read, and saving could lose that part.".into())
        } else if let Some(Err(error)) = &state.editable {
            Some(reason(error))
        } else {
            None
        };
        let pages = pdf.pages.clone();
        let kept = if refused.is_none() && state.editable.is_some() {
            state.saves.edits.delete(pages, selected)
        } else {
            None
        };
        drop(state);
        unsafe {
            if let Some(text) = refused {
                alert(shell, REFUSED, &text);
            } else if let Some(kept) = kept {
                self.set_pages(shell, kept, selected.len());
            } else {
                gtk::gtk_widget_error_bell(shell.window.cast());
            }
        }
    }

    pub unsafe fn undo_deletion(&self, shell: &Shell) {
        if self.busy() {
            return;
        }
        let pages = self.state.borrow_mut().saves.edits.undo();
        if let Some(pages) = pages {
            unsafe { self.set_pages(shell, pages, 0) }
        }
    }

    unsafe fn set_pages(&self, shell: &Shell, pages: Vec<Page>, deleted: usize) {
        unsafe {
            let top = gtk::gtk_adjustment_get_value(self.scroll);
            let (top, total, indices) = {
                let mut state = self.state.borrow_mut();
                let Some(pdf) = &mut state.pdf else {
                    return;
                };
                let top = pdf.set_pages(pages, top);
                (top, pdf.layout.height, pdf.indices.clone())
            };
            self.sidebar.set_pages(indices);
            self.sidebar.quiet();
            self.sidebar.show_footer(shell, deleted);
            let page = gtk::gtk_adjustment_get_page_size(self.scroll);
            self.move_to(top, total, page);
            self.sync_edits(shell);
            self.refresh(shell);
            self.find_again(shell);
        }
    }

    pub unsafe fn save(&self, shell: &Shell) {
        if self.busy() {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            let (Some(path), Some(pdf)) = (state.path.clone(), &state.pdf) else {
                return;
            };
            if !state.saves.edits.edited() {
                return;
            }
            let keep = pdf.indices.clone();
            state.saves.queue(path, false, keep);
        }
        unsafe {
            self.sync_edits(shell);
            self.pump(shell);
        }
    }

    /// The open PDF and its token, when it can be saved under another name.
    pub unsafe fn saveable(&self) -> Option<(PathBuf, u64)> {
        if self.busy() {
            return None;
        }
        let state = self.state.borrow();
        state.pdf.as_ref()?;
        Some((state.path.clone()?, state.token))
    }

    pub unsafe fn save_copy(&self, shell: &Shell, target: PathBuf, token: u64) {
        unsafe {
            let Some((path, current)) = self.saveable() else {
                return;
            };
            if current != token {
                return;
            }
            let (target, existing) = match target.canonicalize() {
                Ok(target) => (target, true),
                Err(_) => (target, false),
            };
            let edited = self.state.borrow().saves.edits.edited();
            if path.canonicalize().is_ok_and(|path| path == target) {
                self.save(shell);
                return;
            }
            let staged = existing.then(|| {
                let name = target.file_name().unwrap_or_default().to_string_lossy();
                target.with_file_name(format!(".{name}.{}.griffo", std::process::id()))
            });
            let written = staged.clone().unwrap_or_else(|| target.clone());
            {
                let mut state = self.state.borrow_mut();
                let keep = state.pdf.as_ref().map(|pdf| pdf.indices.clone());
                state.saves.replacing = staged.map(|staged| (staged, target.clone()));
                if edited {
                    state
                        .saves
                        .queue(written.clone(), true, keep.unwrap_or_default());
                } else {
                    state.saves.begin_unedited_copy(target);
                }
            }
            self.sync_edits(shell);
            if edited {
                self.pump(shell);
            } else {
                self.saved(shell, copy_unedited(&path, &written));
            }
        }
    }

    pub(super) unsafe fn saved(&self, shell: &Shell, result: Result<(), SaveError>) {
        unsafe {
            let Finished {
                path,
                leave,
                replacing,
            } = self.state.borrow_mut().saves.finish();
            let (path, result) = match replacing {
                Some((staged, target)) => {
                    let result = result.and_then(|()| replace_existing(&staged, &target));
                    if result.is_err() {
                        let _ = std::fs::remove_file(&staged);
                    }
                    (Some(target), result)
                }
                None => (path, result),
            };
            if let Err(error) = result {
                self.sync_edits(shell);
                let gone = matches!(error, SaveError::SourceChanged)
                    && self
                        .state
                        .borrow()
                        .path
                        .as_ref()
                        .is_some_and(|path| !path.exists());
                let text = if gone { GONE.into() } else { words(&error) };
                alert(shell, NOT_SAVED, &text);
                return;
            }
            self.drop_edits(shell);
            if let Some(leave) = leave {
                self.leave(shell, leave);
            } else if let Some(path) = path {
                {
                    let mut state = self.state.borrow_mut();
                    state.reloading = true;
                    state.queue.queue_open(path, None);
                }
                self.sync_edits(shell);
                self.pump(shell);
            }
        }
    }

    pub unsafe fn drop_edits(&self, shell: &Shell) {
        self.state.borrow_mut().saves.edits.clear();
        unsafe {
            self.sidebar.show_footer(shell, 0);
            self.sync_edits(shell);
        }
    }

    /// Whether the document can go now. If not, \`leave\` follows once its changes are settled.
    pub unsafe fn may_leave(&self, shell: &Shell, leave: Leave) -> bool {
        if self.busy() {
            self.state.borrow_mut().saves.after_save = Some(leave);
            return false;
        }
        let (deleted, path) = {
            let state = self.state.borrow();
            let now = state.pdf.as_ref().map_or(0, |pdf| pdf.pages.len());
            (state.saves.edits.deleted(now), state.path.clone())
        };
        if deleted == 0 {
            return true;
        }
        unsafe { ask::to_save(shell, &path.unwrap_or_default(), deleted, leave) };
        false
    }

    pub unsafe fn save_then(&self, shell: &Shell, leave: Leave) {
        self.state.borrow_mut().saves.after_save = Some(leave);
        unsafe { self.save(shell) }
    }

    pub unsafe fn leave(&self, shell: &Shell, leave: Leave) {
        unsafe {
            match leave {
                // The caller still uses the window, so it closes once GTK is idle.
                Leave::Close => {
                    gobject_sys::g_object_ref(shell.window.cast());
                    glib_sys::g_idle_add(Some(close), shell.window.cast());
                }
                Leave::Open(path) => self.open(shell, path, None),
            }
        }
    }
}

unsafe extern "C" fn close(window: *mut c_void) -> i32 {
    unsafe {
        gtk::gtk_window_close(window.cast());
        gobject_sys::g_object_unref(window.cast());
        0
    }
}

pub(in crate::platform::linux) unsafe fn alert(shell: &Shell, title: &CStr, text: &str) {
    unsafe {
        let text = CString::new(text).unwrap_or_default();
        let alert = gtk::gtk_alert_dialog_new(c"%s".as_ptr(), title.as_ptr());
        gtk::gtk_alert_dialog_set_detail(alert, text.as_ptr());
        gtk::gtk_alert_dialog_set_buttons(alert, [c"OK".as_ptr(), ptr::null()].as_ptr());
        gtk::gtk_alert_dialog_show(alert, shell.window);
        gobject_sys::g_object_unref(alert.cast());
    }
}

fn words(error: &SaveError) -> String {
    let SaveError::Io(cause) = error else {
        return refusal(error);
    };
    let why = match cause.kind() {
        io::ErrorKind::PermissionDenied if cause.raw_os_error().is_some() => {
            "you don’t have permission to change it"
        }
        io::ErrorKind::ReadOnlyFilesystem => "it is read-only",
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "the disk is full",
        _ => return refusal(error),
    };
    format!("The file couldn’t be written: {why}.")
}

/// Adds the PDF ending the chooser does not add itself.
pub(in crate::platform::linux) fn named_pdf(path: &Path) -> PathBuf {
    if path
        .extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("pdf"))
    {
        return path.to_owned();
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".pdf");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_errors_say_what_to_fix() {
        let raw = |code| SaveError::Io(io::Error::from_raw_os_error(code));
        assert_eq!(
            words(&raw(28)),
            "The file couldn’t be written: the disk is full."
        );
        assert_eq!(
            words(&raw(13)),
            "The file couldn’t be written: you don’t have permission to change it."
        );
        let kept = io::Error::new(io::ErrorKind::PermissionDenied, "its permissions");
        assert_eq!(
            words(&SaveError::Io(kept)),
            "The file couldn’t be written: its permissions."
        );
    }

    #[test]
    fn a_saved_copy_ends_in_pdf() {
        for (typed, named) in [
            ("a/b.PDF", "a/b.PDF"),
            ("a/b", "a/b.pdf"),
            ("v1.2", "v1.2.pdf"),
        ] {
            assert_eq!(named_pdf(Path::new(typed)), Path::new(named));
        }
    }
}
