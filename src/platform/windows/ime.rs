use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT},
    UI::Input::Ime::{
        CANDIDATEFORM, CFS_CANDIDATEPOS, GCS_COMPSTR, GCS_RESULTSTR, HIMC, IME_COMPOSITION_STRING,
        ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow,
    },
};

struct Context(HWND, HIMC);

impl Context {
    fn get(hwnd: HWND) -> Option<Self> {
        let context = unsafe { ImmGetContext(hwnd) };
        (!context.is_invalid()).then_some(Self(hwnd, context))
    }

    fn text(&self, kind: IME_COMPOSITION_STRING) -> Option<Vec<u16>> {
        let size = unsafe { ImmGetCompositionStringW(self.1, kind, None, 0) };
        if size < 0 || size % 2 != 0 || size > 8192 {
            return None;
        }
        let mut text = vec![0; size as usize / 2];
        if size == 0 {
            return Some(text);
        }
        let read = unsafe {
            ImmGetCompositionStringW(self.1, kind, Some(text.as_mut_ptr().cast()), size as u32)
        };
        if read < 0 || read % 2 != 0 || read > size {
            return None;
        }
        text.truncate(read as usize / 2);
        Some(text)
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe {
            let _ = ImmReleaseContext(self.0, self.1);
        }
    }
}

pub(super) fn update(hwnd: HWND, flags: LPARAM, bar: &mut super::find::Bar) -> bool {
    let Some(context) = Context::get(hwnd) else {
        return false;
    };
    let has = |kind: IME_COMPOSITION_STRING| (flags.0 as u32 & kind.0) != 0;
    let mut committed = false;
    if has(GCS_RESULTSTR)
        && let Some(result) = context.text(GCS_RESULTSTR)
    {
        bar.composing.clear();
        bar.replace(result);
        committed = true;
    }
    if has(GCS_COMPSTR) {
        bar.composing = context.text(GCS_COMPSTR).unwrap_or_default();
    } else if flags.0 == 0 {
        bar.composing.clear();
    }
    committed
}

pub(super) fn position(hwnd: HWND, at: POINT) {
    if let Some(context) = Context::get(hwnd) {
        unsafe {
            let _ = ImmSetCandidateWindow(
                context.1,
                &CANDIDATEFORM {
                    dwStyle: CFS_CANDIDATEPOS,
                    ptCurrentPos: at,
                    ..Default::default()
                },
            );
        }
    }
}
