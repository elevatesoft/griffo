use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    mem::size_of,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            Shell::{
                ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW, DragFinish,
                DragQueryFileW, HDROP, SHOpenFolderAndSelectItems, SHParseDisplayName,
                ShellExecuteW,
            },
            WindowsAndMessaging::{
                DialogBoxParamW, EndDialog, GetDlgItem, GetDlgItemTextW, GetWindowLongPtrW,
                GetWindowRect, GetWindowTextLengthW, IDCANCEL, IDOK, SW_SHOWNORMAL,
                SetDlgItemTextW, SetWindowLongPtrW, WINDOW_LONG_PTR_INDEX, WM_COMMAND,
                WM_INITDIALOG,
            },
        },
    },
    core::{PCWSTR, PWSTR, w},
};

use crate::document::{OpenError, flow::Format};

use super::{editing::dialog, work_area};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Paper {
    Plain,
    Torn,
    Folded,
}

#[derive(Clone)]
pub(super) enum Action {
    Reveal,
    Open(String),
}

impl Action {
    pub fn label(&self) -> String {
        match self {
            Self::Reveal => "Show in File Explorer".into(),
            Self::Open(name) => format!("Open in {name}"),
        }
    }

    pub fn run(self, hwnd: HWND, file: &Path) {
        let Ok(path) = std::path::absolute(file) else {
            return;
        };
        let path = wide(path.as_os_str());
        if matches!(self, Self::Open(_)) {
            let launched = unsafe {
                ShellExecuteW(
                    Some(hwnd),
                    w!("open"),
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if launched.0 as usize > 32 {
                return;
            }
        }
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return;
            }
            let mut item = std::ptr::null_mut();
            if SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut item, 0, None).is_ok() {
                let _ = SHOpenFolderAndSelectItems(item, None, 0);
                CoTaskMemFree(Some(item.cast()));
            }
            CoUninitialize();
        }
    }
}

pub(super) struct Failure {
    pub detail: String,
    pub paper: Paper,
    pub action: Option<Action>,
}

impl Failure {
    pub fn new(path: &Path, error: OpenError) -> Self {
        let ext = path
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase);
        let ext = ext.as_deref();
        let pdf = ext == Some("pdf");
        let kind = match Format::for_path(path) {
            Some(Format::Docx) => "DOCX file",
            Some(Format::Rtf) => "RTF file",
            Some(Format::Markdown) => "Markdown file",
            Some(Format::Text | Format::Code(_)) => "text file",
            Some(Format::Html) => "HTML file",
            Some(Format::Epub) => "EPUB book",
            Some(Format::Odt) => "ODT file",
            None if pdf => "PDF",
            _ => "file",
        };
        let (detail, paper) = match error {
            OpenError::Damaged if pdf && ends_early(path) => (
                "This PDF can’t be read. The end of the file is missing, which usually means a download stopped early.".into(),
                Paper::Torn,
            ),
            OpenError::Damaged => (format!("This {kind} can’t be read. The file is damaged."), Paper::Torn),
            OpenError::Unsupported if pdf => ("This PDF uses features Griffo can’t open.".into(), Paper::Folded),
            OpenError::Unsupported => (match ext {
                Some("ppt" | "pptx") => "Griffo can’t open PowerPoint files.".into(),
                Some(ext) => format!("Griffo can’t open .{ext} files."),
                None => "Griffo can’t open this kind of file.".into(),
            }, Paper::Folded),
            OpenError::TooLarge => (format!("This {kind} is larger than Griffo can open."), Paper::Folded),
            OpenError::Io(error) if error.kind() == ErrorKind::NotFound => {
                ("This file is no longer here.".into(), Paper::Plain)
            }
            error => (error.to_string(), Paper::Plain),
        };
        let action = path.is_file().then(|| {
            if matches!(ext, Some("ppt" | "pptx"))
                && matches!(paper, Paper::Folded)
                && let Some(name) = associated_app(ext.unwrap_or_default())
            {
                Action::Open(name)
            } else {
                Action::Reveal
            }
        });
        Self {
            detail,
            paper,
            action,
        }
    }

    pub fn unavailable() -> Self {
        Self {
            detail: "This document can’t be read.".into(),
            paper: Paper::Plain,
            action: None,
        }
    }
}

fn associated_app(ext: &str) -> Option<String> {
    let ext = wide(OsStr::new(&format!(".{ext}")));
    let mut name = [0; 256];
    let mut len = name.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_FRIENDLYAPPNAME,
            PCWSTR(ext.as_ptr()),
            PCWSTR::null(),
            Some(PWSTR(name.as_mut_ptr())),
            &mut len,
        )
        .ok()
        .ok()?;
    }
    let name = String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0)?]);
    (!name.is_empty() && !name.eq_ignore_ascii_case("Griffo")).then_some(name)
}

fn ends_early(path: &Path) -> bool {
    let read = || -> std::io::Result<bool> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut head = Vec::new();
        (&mut file).take(1024).read_to_end(&mut head)?;
        if !head.windows(5).any(|bytes| bytes == b"%PDF-") {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(len.saturating_sub(2048)))?;
        let mut tail = Vec::new();
        file.take(2048).read_to_end(&mut tail)?;
        Ok(!tail.windows(5).any(|bytes| bytes == b"%%EOF"))
    };
    read().unwrap_or(false)
}

#[cfg(test)]
#[test]
fn only_a_pdf_header_can_indicate_an_incomplete_download() {
    let path = std::env::temp_dir().join(format!("griffo-pdf-header-{}.pdf", std::process::id()));
    std::fs::write(&path, b"<!doctype html><title>Not a PDF</title>").unwrap();
    let html = ends_early(&path);
    std::fs::write(&path, b"%PDF-1.7\n1 0 obj").unwrap();
    let truncated = ends_early(&path);
    std::fs::remove_file(&path).unwrap();
    assert!(!html);
    assert!(truncated);
}

pub(super) fn dropped_files(drop: HDROP) -> Vec<PathBuf> {
    unsafe {
        let paths = (0..DragQueryFileW(drop, u32::MAX, None))
            .filter_map(|index| {
                let length = DragQueryFileW(drop, index, None);
                let mut buffer = vec![0; length as usize + 1];
                let copied = DragQueryFileW(drop, index, Some(&mut buffer));
                (copied == length && copied != 0)
                    .then(|| PathBuf::from(OsString::from_wide(&buffer[..copied as usize])))
            })
            .collect();
        DragFinish(drop);
        paths
    }
}

pub(super) fn dialog_files(buffer: &[u16]) -> Vec<PathBuf> {
    let mut fields = buffer
        .split(|&unit| unit == 0)
        .take_while(|part| !part.is_empty())
        .map(OsString::from_wide);
    let Some(first) = fields.next() else {
        return Vec::new();
    };
    let folder = PathBuf::from(first);
    match fields.next() {
        Some(name) => std::iter::once(name)
            .chain(fields)
            .map(|name| folder.join(name))
            .collect(),
        None => vec![folder],
    }
}

fn unique(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(std::fs::canonicalize(path).unwrap_or_else(|_| path.clone())))
        .collect()
}

pub(super) fn first_in_batch(hwnd: HWND, paths: Vec<PathBuf>) -> Option<PathBuf> {
    let paths = if paths.len() > 1 {
        unique(paths)
    } else {
        paths
    };
    if paths.len() > 10
        && dialog(
            hwnd,
            &format!("Open {} files?", paths.len()),
            "Each file opens in its own window.",
            &[(IDOK.0, "Open"), (IDCANCEL.0, "Cancel")],
        ) != IDOK.0
    {
        return None;
    }
    let mut paths = paths.into_iter();
    let first = paths.next()?;
    if paths.len() == 0 {
        return Some(first);
    }
    let mut bounds = RECT::default();
    let anchor = if unsafe { GetWindowRect(hwnd, &mut bounds).is_ok() } {
        work_area(hwnd).map(|work| POINT {
            x: bounds.left.clamp(work.left, work.right - 1),
            y: bounds.top.clamp(work.top, work.bottom - 1),
        })
    } else {
        None
    };
    let exe = std::env::current_exe();
    let mut failed = false;
    for (index, path) in paths.enumerate() {
        let (Ok(exe), Ok(path)) = (&exe, std::path::absolute(path)) else {
            failed = true;
            continue;
        };
        let mut process = Command::new(exe);
        if let Some(anchor) = anchor {
            process.arg(format!("--step={},{},{}", index + 1, anchor.x, anchor.y));
        }
        if process.arg("--").arg(path).spawn().is_err() {
            failed = true;
        }
    }
    if failed {
        dialog(
            hwnd,
            "Some windows couldn’t be opened",
            "Try opening those files again.",
            &[(IDOK.0, "OK")],
        );
    }
    Some(first)
}

#[derive(Clone, Copy)]
pub(super) struct Cascade {
    step: u32,
    pub anchor: POINT,
}

impl Cascade {
    pub fn from_args(args: &[OsString]) -> Option<Self> {
        args.iter().take_while(|arg| *arg != "--").find_map(|arg| {
            let mut parts = arg.to_str()?.strip_prefix("--step=")?.split(',');
            let step = parts.next()?.parse().ok()?;
            let x = parts.next()?.parse().ok()?;
            let y = parts.next()?.parse().ok()?;
            (step != 0 && parts.next().is_none()).then_some(Self {
                step,
                anchor: POINT { x, y },
            })
        })
    }

    pub fn position(self, work: RECT, width: i32, height: i32, gap: i32) -> (i32, i32) {
        (
            stepped(self.anchor.x, work.left, work.right - width, gap, self.step),
            stepped(
                self.anchor.y,
                work.top,
                work.bottom - height,
                gap,
                self.step,
            ),
        )
    }
}

fn stepped(anchor: i32, start: i32, end: i32, gap: i32, step: u32) -> i32 {
    let anchor = anchor.clamp(start, end);
    let gap = gap.max(1);
    let before_wrap = ((end - anchor) / gap + 1) as u32;
    if step < before_wrap {
        anchor + step as i32 * gap
    } else {
        let span = ((end - start) / gap + 1) as u32;
        start + ((step - before_wrap) % span) as i32 * gap
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[test]
    fn opens_each_name_from_the_dialog_and_preserves_single_paths() {
        let read = |fields: &str| dialog_files(&fields.encode_utf16().collect::<Vec<_>>());
        let folder = Path::new(r"C:\Documents");
        assert_eq!(
            read("C:\\Documents\0First file.pdf\0第二.pdf\0\0ignored"),
            [folder.join("First file.pdf"), folder.join("第二.pdf")]
        );
        assert_eq!(
            read("C:\\Documents\\First file.pdf\0\0"),
            [folder.join("First file.pdf")]
        );
        assert!(read("\0").is_empty());
    }

    #[test]
    fn canonical_duplicates_keep_the_first_spelling_and_order() {
        let temp = std::env::temp_dir().join(format!("griffo-batch-{}.txt", std::process::id()));
        std::fs::write(&temp, "A made-up document").unwrap();
        let canonical = temp.canonicalize().unwrap();
        let missing = temp.with_extension("missing");
        let paths = unique(vec![
            temp.clone(),
            missing.clone(),
            canonical,
            missing.clone(),
        ]);
        std::fs::remove_file(&temp).unwrap();
        assert_eq!(paths, [temp, missing]);
    }

    #[test]
    fn cascade_wraps_each_axis_and_options_do_not_consume_dash_names() {
        let args = ["--step=2,-100,100", "--", "--step=3,0,0"].map(OsString::from);
        let cascade = Cascade::from_args(&args).unwrap();
        assert!(Cascade::from_args(&args[1..]).is_none());
        assert_eq!(
            crate::arguments::files(args),
            [PathBuf::from("--step=3,0,0")]
        );
        let work = RECT {
            left: -120,
            top: 10,
            right: 0,
            bottom: 220,
        };
        assert_eq!(cascade.position(work, 90, 70, 22), (-98, 144));
    }
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(super) fn password(hwnd: HWND, path: &Path, error: &OpenError) -> Option<String> {
    let instance = unsafe { GetModuleHandleW(None).ok()? };
    let mut data = Password {
        detail: format!("{}\r\n{error}\0", file_name(path))
            .encode_utf16()
            .collect(),
        result: None,
    };
    let result = unsafe {
        DialogBoxParamW(
            Some(instance.into()),
            PCWSTR(101usize as *const u16),
            Some(hwnd),
            Some(password_dialog),
            LPARAM(std::ptr::from_mut(&mut data) as isize),
        )
    };
    if result == IDOK.0 as isize {
        data.result
    } else {
        None
    }
}

struct Password {
    detail: Vec<u16>,
    result: Option<String>,
}

unsafe extern "system" fn password_dialog(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> isize {
    const USER: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX(2 * size_of::<isize>() as i32);
    const DETAIL: i32 = 1001;
    const EDIT: i32 = 1002;
    unsafe {
        if message == WM_INITDIALOG {
            SetWindowLongPtrW(hwnd, USER, lp.0);
            let data = &*(lp.0 as *const Password);
            let _ = SetDlgItemTextW(hwnd, DETAIL, PCWSTR(data.detail.as_ptr()));
            return 1;
        }
        if message == WM_COMMAND {
            let command = i32::from(wp.0 as u16);
            if command == IDOK.0 {
                let data = &mut *(GetWindowLongPtrW(hwnd, USER) as *mut Password);
                if let Ok(edit) = GetDlgItem(Some(hwnd), EDIT) {
                    let mut input = vec![0; GetWindowTextLengthW(edit).max(0) as usize + 1];
                    let len = GetDlgItemTextW(hwnd, EDIT, &mut input);
                    data.result = Some(String::from_utf16_lossy(&input[..len as usize]));
                    input.fill(0);
                }
            }
            if command == IDOK.0 || command == IDCANCEL.0 {
                let _ = EndDialog(hwnd, command as isize);
                return 1;
            }
        }
    }
    0
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}
