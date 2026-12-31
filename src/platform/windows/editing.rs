use std::{
    cell::RefCell,
    collections::BTreeSet,
    ffi::OsString,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};

use windows::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL, ERROR_LOCK_VIOLATION,
            ERROR_SHARING_VIOLATION, HWND, LPARAM, WIN32_ERROR, WPARAM,
        },
        System::Diagnostics::Debug::MessageBeep,
        UI::{
            Controls::{
                Dialogs::{
                    GetSaveFileNameW, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
                    OFN_PATHMUSTEXIST, OPENFILENAMEW,
                },
                TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TDF_ALLOW_DIALOG_CANCELLATION,
                TDF_POSITION_RELATIVE_TO_WINDOW, TDF_SIZE_TO_CONTENT, TaskDialogIndirect,
            },
            WindowsAndMessaging::{
                IDCANCEL, IDOK, KillTimer, MB_OK, PostMessageW, SetTimer, WM_CLOSE,
            },
        },
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

use crate::{
    document::{Page, SaveError, copy_unedited, replace_existing},
    reader::save::{Finished, reason, refusal},
};

use super::{ALERT, FOOTER_TIMER, Grid, Sheet, State, invalidate, opening, sidebar::FOOTER};

pub(super) enum Leave {
    Close,
    Open(PathBuf),
}

pub(super) struct Restore {
    slot: usize,
    fraction: f64,
    zoom: f64,
}

impl State {
    pub(super) fn busy(&self) -> bool {
        self.saves.busy() || self.restore.is_some()
    }

    pub(super) fn unsaved(&self) -> bool {
        self.saves.edits.edited()
    }

    pub(super) fn title_note(&self) -> &'static str {
        if self.saves.busy() {
            " — Saving…"
        } else if self.unsaved() {
            " — Edited"
        } else {
            ""
        }
    }

    pub(super) fn refresh_deletable(&mut self) {
        self.sidebar.deletable = matches!(self.editable, Some(Ok(())))
            && matches!(&self.sheet, Sheet::Pdf(pdf) if pdf.unreadable.is_empty());
    }

    fn alert(&mut self, hwnd: HWND, title: &'static str, text: String) {
        self.alert = Some((title, text));
        unsafe {
            let _ = PostMessageW(Some(hwnd), ALERT, WPARAM(0), LPARAM(0));
        }
    }

    pub(super) fn delete_pages(&mut self, hwnd: HWND, selected: &BTreeSet<usize>) {
        const REFUSED: &str = "Pages can’t be deleted from this file";
        let Sheet::Pdf(pdf) = &self.sheet else {
            return;
        };
        if selected.is_empty() || self.busy() {
            return;
        }
        if !pdf.unreadable.is_empty() {
            self.alert(
                hwnd,
                REFUSED,
                "Part of it can’t be read, and saving could lose that part.".into(),
            );
            return;
        }
        match &self.editable {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                let reason = reason(error);
                self.alert(hwnd, REFUSED, reason);
                return;
            }
            None => return beep(),
        }
        match self.saves.edits.delete(pdf.pages().to_vec(), selected) {
            Some(kept) => self.set_pages(hwnd, kept, selected.len()),
            None => beep(),
        }
    }

    pub(super) fn undo_deletion(&mut self, hwnd: HWND) {
        if self.busy() {
            return;
        }
        if let Some(pages) = self.saves.edits.undo() {
            self.set_pages(hwnd, pages, 0);
        }
    }

    fn set_pages(&mut self, hwnd: HWND, pages: Vec<Page>, deleted: usize) {
        let Sheet::Pdf(pdf) = &mut self.sheet else {
            return;
        };
        let count = pages.len();
        self.scroll = pdf.set_pages(pages, self.scroll);
        self.selection = None;
        self.drag_origin = None;
        let grid = Grid::read(hwnd);
        self.relayout(grid);
        self.sidebar.pages.set_count(count);
        self.sidebar.invalidate_outline_layout();
        self.sidebar.quiet();
        if deleted > 0 {
            self.sidebar.deleted = deleted;
        }
        self.show_footer(hwnd, deleted > 0);
        self.sidebar.scroll_pages(0.0, grid, count);
        if let Some(bar) = &mut self.find {
            bar.pages.clear();
            if !bar.query.is_empty() {
                self.search(hwnd);
            }
        }
        self.schedule_reader(grid);
        invalidate(hwnd);
    }

    pub(super) fn show_footer(&mut self, hwnd: HWND, shown: bool) {
        self.sidebar.footer.goal = if shown { f64::from(FOOTER) } else { 0.0 };
        unsafe {
            let _ = KillTimer(Some(hwnd), FOOTER_TIMER);
            if shown {
                SetTimer(Some(hwnd), FOOTER_TIMER, 8000, None);
            }
        }
        self.start_chrome_motion(hwnd);
        invalidate(hwnd);
    }

    pub(super) fn save(&mut self, hwnd: HWND) {
        if !self.unsaved() || self.busy() {
            return;
        }
        if let (Some(path), Sheet::Pdf(pdf)) = (self.path.clone(), &self.sheet) {
            self.saves.queue(path, false, indices(pdf.pages()));
            self.start_chrome_motion(hwnd);
            self.schedule_reader(Grid::read(hwnd));
            invalidate(hwnd);
        }
    }

    pub(super) fn save_copy(&mut self, hwnd: HWND, target: PathBuf) {
        let (Some(path), Sheet::Pdf(pdf)) = (self.path.clone(), &self.sheet) else {
            return;
        };
        if self.busy() {
            return;
        }
        if same_file(&target, &path) {
            self.save(hwnd);
            return;
        }
        let staged = target.exists().then(|| {
            target.with_file_name(format!(
                ".{}.{}.griffo",
                opening::file_name(&target),
                std::process::id()
            ))
        });
        let written = staged.clone().unwrap_or_else(|| target.clone());
        self.saves.replacing = staged.map(|staged| (staged, target.clone()));
        if self.saves.edits.edited() {
            self.saves.queue(written, true, indices(pdf.pages()));
            self.start_chrome_motion(hwnd);
            self.schedule_reader(Grid::read(hwnd));
            invalidate(hwnd);
        } else {
            self.saves.begin_unedited_copy(target);
            self.saved(hwnd, copy_unedited(&path, &written));
        }
    }

    pub(super) fn saved(&mut self, hwnd: HWND, result: Result<(), SaveError>) {
        let Finished {
            path,
            leave,
            replacing,
        } = self.saves.finish();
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
        self.start_chrome_motion(hwnd);
        invalidate(hwnd);
        if let Err(error) = result {
            self.alert(hwnd, "The PDF wasn’t saved", words(&error));
            return;
        }
        self.saves.edits.clear();
        self.show_footer(hwnd, false);
        match (leave, path, &self.sheet) {
            (Some(leave), ..) => self.leave(hwnd, leave),
            (None, Some(path), Sheet::Pdf(pdf)) => {
                let (slot, fraction) = pdf
                    .layout
                    .anchor(f64::from(self.scroll))
                    .unwrap_or((0, 0.0));
                self.restore = Some(Restore {
                    slot,
                    fraction,
                    zoom: pdf.zoom(),
                });
                self.reload(path);
            }
            _ => {}
        }
    }

    pub(super) fn leave(&mut self, hwnd: HWND, leave: Leave) {
        match leave {
            Leave::Close => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Leave::Open(path) => self.load(hwnd, path),
        }
    }

    pub(super) fn restore_place(&mut self, grid: Grid, restore: Restore) {
        let body = self.sidebar.body_grid(grid);
        if let Sheet::Pdf(pdf) = &mut self.sheet {
            self.scroll = pdf.restore(body, restore.zoom, restore.slot, restore.fraction);
        }
    }
}

pub(super) fn open(hwnd: HWND, cell: &RefCell<State>, path: PathBuf) {
    if may_leave(hwnd, cell, || Leave::Open(path.clone()))
        && let Ok(mut state) = cell.try_borrow_mut()
    {
        state.load(hwnd, path);
    }
}

pub(super) fn may_leave(hwnd: HWND, cell: &RefCell<State>, leave: impl FnOnce() -> Leave) -> bool {
    const SAVE: i32 = 101;
    const DISCARD: i32 = 102;
    let (count, name) = {
        let Ok(mut state) = cell.try_borrow_mut() else {
            return false;
        };
        if state.busy() {
            state.saves.after_save = Some(leave());
            return false;
        }
        (
            state.saves.edits.deleted(state.pdf_count()),
            state.name.clone(),
        )
    };
    if count == 0 {
        return true;
    }
    let pages = if count == 1 {
        "1 page was".into()
    } else {
        format!("{count} pages were")
    };
    let answer = dialog(
        hwnd,
        &format!("Save the changes to {name}?"),
        &format!("{pages} deleted. The change is lost if you don’t save it."),
        &[
            (SAVE, "Save"),
            (DISCARD, "Don’t save"),
            (IDCANCEL.0, "Cancel"),
        ],
    );
    let Ok(mut state) = cell.try_borrow_mut() else {
        return false;
    };
    if answer == DISCARD {
        state.saves.edits.clear();
        return true;
    }
    if answer == SAVE {
        state.saves.after_save = Some(leave());
        state.save(hwnd);
    }
    false
}

pub(super) fn save_as(hwnd: HWND, cell: &RefCell<State>) {
    let (path, token) = {
        let Ok(state) = cell.try_borrow() else {
            return;
        };
        match (&state.path, &state.sheet) {
            (Some(path), Sheet::Pdf(_)) if !state.busy() => (path.clone(), state.document_token),
            _ => return,
        }
    };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut chosen: Vec<u16> = format!("{stem} copy.pdf").encode_utf16().collect();
    chosen.resize(32_768, 0);
    let folder = HSTRING::from(path.parent().unwrap_or(Path::new("")).as_os_str());
    let mut panel = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: w!("PDF\0*.pdf\0"),
        lpstrFile: PWSTR(chosen.as_mut_ptr()),
        nMaxFile: chosen.len() as u32,
        lpstrInitialDir: PCWSTR(folder.as_ptr()),
        lpstrDefExt: w!("pdf"),
        Flags: OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { !GetSaveFileNameW(&mut panel).as_bool() } {
        return;
    }
    let length = chosen.iter().position(|&c| c == 0).unwrap_or(chosen.len());
    let target = PathBuf::from(OsString::from_wide(&chosen[..length]));
    if let Ok(mut state) = cell.try_borrow_mut()
        && state.document_token == token
    {
        state.save_copy(hwnd, target);
    }
}

pub(super) fn show_alert(hwnd: HWND, cell: &RefCell<State>) {
    let alert = cell
        .try_borrow_mut()
        .ok()
        .and_then(|mut state| state.alert.take());
    if let Some((title, text)) = alert {
        dialog(hwnd, title, &text, &[(IDOK.0, "OK")]);
    }
}

fn dialog(hwnd: HWND, title: &str, text: &str, buttons: &[(i32, &str)]) -> i32 {
    let (title, text) = (HSTRING::from(title), HSTRING::from(text));
    let words: Vec<_> = buttons
        .iter()
        .map(|(_, label)| HSTRING::from(*label))
        .collect();
    let rows: Vec<_> = buttons
        .iter()
        .zip(&words)
        .map(|((id, _), label)| TASKDIALOG_BUTTON {
            nButtonID: *id,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: hwnd,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION
            | TDF_POSITION_RELATIVE_TO_WINDOW
            | TDF_SIZE_TO_CONTENT,
        pszWindowTitle: w!("Griffo"),
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        cButtons: rows.len() as u32,
        pButtons: rows.as_ptr(),
        nDefaultButton: buttons[0].0,
        ..Default::default()
    };
    let mut answer = IDCANCEL.0;
    unsafe {
        let _ = TaskDialogIndirect(&config, Some(&mut answer), None, None);
    }
    answer
}

fn words(error: &SaveError) -> String {
    let SaveError::Io(cause) = error else {
        return refusal(error);
    };
    let why = match cause.raw_os_error().map(|code| WIN32_ERROR(code as u32)) {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => "another app is using it",
        Some(ERROR_ACCESS_DENIED) => "you don’t have permission to change it",
        Some(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL) => "the disk is full",
        _ => return refusal(error),
    };
    format!("The file couldn’t be written: {why}.")
}

fn indices(pages: &[Page]) -> Vec<usize> {
    pages.iter().map(|page| page.index).collect()
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn beep() {
    unsafe {
        let _ = MessageBeep(MB_OK);
    }
}
