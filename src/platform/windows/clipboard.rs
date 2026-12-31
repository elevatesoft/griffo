use windows::Win32::{
    Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
    },
};

const UNICODE_TEXT: u32 = 13;

struct Clipboard;

impl Clipboard {
    fn open(hwnd: HWND) -> Option<Self> {
        unsafe { OpenClipboard(Some(hwnd)).ok()? };
        Some(Self)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub(super) fn read(hwnd: HWND, max: usize) -> Option<Vec<u16>> {
    let _clipboard = Clipboard::open(hwnd)?;
    unsafe {
        let memory = HGLOBAL(GetClipboardData(UNICODE_TEXT).ok()?.0);
        let size = (GlobalSize(memory) / 2).min(max);
        let ptr = GlobalLock(memory).cast::<u16>();
        if ptr.is_null() {
            return None;
        }
        let text = std::slice::from_raw_parts(ptr, size)
            .iter()
            .copied()
            .take_while(|&unit| unit != 0)
            .collect();
        let _ = GlobalUnlock(memory);
        Some(text)
    }
}

pub(super) fn write(hwnd: HWND, text: &[u16]) -> bool {
    if text.is_empty() {
        return false;
    }
    let Some(_clipboard) = Clipboard::open(hwnd) else {
        return false;
    };
    unsafe {
        let Ok(memory) = GlobalAlloc(
            GMEM_MOVEABLE,
            text.len().saturating_add(1).saturating_mul(2),
        ) else {
            return false;
        };
        let ptr = GlobalLock(memory).cast::<u16>();
        if !ptr.is_null() {
            ptr.copy_from_nonoverlapping(text.as_ptr(), text.len());
            ptr.add(text.len()).write(0);
            let _ = GlobalUnlock(memory);
            if EmptyClipboard().is_ok()
                && SetClipboardData(UNICODE_TEXT, Some(HANDLE(memory.0))).is_ok()
            {
                return true;
            }
        }
        let _ = GlobalFree(Some(memory));
        false
    }
}
