use std::cell::RefCell;

use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MENU_ITEM_FLAGS, MF_GRAYED, MF_POPUP,
            MF_SEPARATOR, MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
        },
    },
    core::{PCWSTR, Result, w},
};

use super::{Grid, Sheet, State, open_document, opening, settings};

const OPEN: usize = 1;
const REVEAL: usize = 2;
const FIND: usize = 3;
const ZOOM_IN: usize = 4;
const ZOOM_OUT: usize = 5;
const FIT: usize = 6;
const SETTINGS: usize = 7;

struct Popup(HMENU);

impl Popup {
    fn new() -> Result<Self> {
        unsafe { CreatePopupMenu().map(Self) }
    }

    fn item(&self, id: usize, label: PCWSTR, enabled: bool) -> Result<()> {
        let flags = MF_STRING
            | if enabled {
                MENU_ITEM_FLAGS(0)
            } else {
                MF_GRAYED
            };
        unsafe { AppendMenuW(self.0, flags, id, label) }
    }

    fn separator(&self) -> Result<()> {
        unsafe { AppendMenuW(self.0, MF_SEPARATOR, 0, PCWSTR::null()) }
    }

    fn submenu(&self, child: Self, label: PCWSTR, enabled: bool) -> Result<()> {
        let flags = MF_POPUP
            | if enabled {
                MENU_ITEM_FLAGS(0)
            } else {
                MF_GRAYED
            };
        unsafe {
            AppendMenuW(self.0, flags, child.0.0 as usize, label)?;
        }
        std::mem::forget(child);
        Ok(())
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

pub(super) fn show(hwnd: HWND, state: &RefCell<State>, at: Option<POINT>) {
    let Ok(menu) = build(state) else {
        return;
    };
    let at = match at {
        Some(screen) => screen,
        None => {
            let grid = Grid::read(hwnd);
            let mut point = POINT {
                x: grid.px(state.borrow().center() + 28.0),
                y: grid.px(32.0),
            };
            let _ = unsafe { ClientToScreen(hwnd, &mut point) };
            point
        }
    };
    let command = unsafe {
        TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            None,
            hwnd,
            None,
        )
        .0
    } as usize;
    drop(menu);
    match command {
        OPEN => open_document(hwnd, state),
        REVEAL => {
            let path = state.borrow().path.clone();
            if let Some(path) = path {
                opening::Action::Reveal.run(hwnd, &path);
            }
        }
        FIND => state.borrow_mut().open_find(hwnd),
        ZOOM_IN => state.borrow_mut().zoom(hwnd, Some(1.25), None),
        ZOOM_OUT => state.borrow_mut().zoom(hwnd, Some(0.8), None),
        FIT => state.borrow_mut().zoom(hwnd, None, None),
        SETTINGS => settings::show(hwnd, state),
        _ => {}
    }
}

fn build(state: &RefCell<State>) -> Result<Popup> {
    let state = state.borrow();
    let document = matches!(state.sheet, Sheet::Pdf(_) | Sheet::Flow(..));
    let pdf = matches!(state.sheet, Sheet::Pdf(_));
    let has_file = !matches!(state.sheet, Sheet::Empty) && state.path.is_some();
    let menu = Popup::new()?;
    menu.item(OPEN, w!("&Open…\tCtrl+O"), true)?;
    menu.item(REVEAL, w!("Show in File &Explorer"), has_file)?;
    menu.separator()?;
    menu.item(FIND, w!("&Find…\tCtrl+F"), document)?;
    let zoom = Popup::new()?;
    zoom.item(ZOOM_IN, w!("Zoom &In\tCtrl++"), true)?;
    zoom.item(ZOOM_OUT, w!("Zoom &Out\tCtrl+-"), true)?;
    zoom.item(FIT, w!("Fit &Width\tCtrl+0"), true)?;
    menu.submenu(zoom, w!("&Zoom"), pdf)?;
    menu.separator()?;
    menu.item(SETTINGS, w!("&Settings…\tCtrl+,"), true)?;
    Ok(menu)
}
