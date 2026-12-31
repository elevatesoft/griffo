use std::cell::RefCell;

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::KeyboardAndMouse::{
            VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB,
            VK_UP,
        },
        WindowsAndMessaging::*,
    },
};

use super::{Grid, Sheet, State, coords, ctrl, invalidate, open_document, opening, settings};

pub(super) const WIDTH: f32 = 264.0;
pub(super) const HEIGHT: f32 = 284.0;
pub(super) const INSET: f32 = 5.0;
pub(super) const ROW: f32 = 32.0;

const OPEN: usize = 0;
const REVEAL: usize = 4;
const FIND: usize = 5;
pub(super) const ZOOM: usize = 6;
const SETTINGS: usize = 7;

pub(super) const ZOOMS: [(&str, Option<f64>, f32, f32); 3] = [
    ("Zoom out", Some(0.8), 128.0, 160.0),
    ("Reset zoom", None, 162.0, 218.0),
    ("Zoom in", Some(1.25), 220.0, 252.0),
];

pub(super) const ROWS: [(&str, &str, f32); 8] = [
    ("Open…", "Ctrl+O", 5.0),
    ("Save", "Ctrl+S", 37.0),
    ("Save as…", "Ctrl+Shift+S", 69.0),
    ("Print…", "Ctrl+P", 101.0),
    ("Show in File Explorer", "", 133.0),
    ("Find…", "Ctrl+F", 174.0),
    ("Zoom", "", 206.0),
    ("Settings", "Ctrl+,", 247.0),
];

pub(super) struct Menu {
    at: Option<(f32, f32)>,
    pub selected: Option<usize>,
    pointer: Option<(f32, f32)>,
}

impl Menu {
    pub fn origin(&self, grid: Grid, title_left: f32) -> (f32, f32) {
        let (x, y) = self.at.unwrap_or((title_left - 17.0, 32.0));
        (
            grid.snap(x.min(grid.dip(grid.width) - WIDTH).max(0.0)),
            grid.snap(y.min(grid.dip(grid.height) - HEIGHT).max(0.0)),
        )
    }
}

pub(super) fn enabled(row: usize, sheet: &Sheet) -> bool {
    match row {
        OPEN | SETTINGS => true,
        REVEAL => !matches!(sheet, Sheet::Empty | Sheet::Loading),
        FIND => matches!(sheet, Sheet::Pdf(_) | Sheet::Flow(..)),
        ZOOM => matches!(sheet, Sheet::Pdf(_)),
        _ => false,
    }
}

fn row_at(x: f32, y: f32) -> Option<usize> {
    if !(INSET..WIDTH - INSET).contains(&x) {
        return None;
    }
    ROWS.iter()
        .position(|(_, _, top)| (*top..top + ROW).contains(&y))
}

fn next(selected: Option<usize>, forward: bool, sheet: &Sheet) -> Option<usize> {
    let count = ROWS.len();
    let step = if forward { 1 } else { count - 1 };
    let mut row = selected.unwrap_or(if forward { count - 1 } else { 0 });
    for _ in 0..count {
        row = (row + step) % count;
        if enabled(row, sheet) {
            return Some(row);
        }
    }
    None
}

pub(super) fn show(hwnd: HWND, state: &RefCell<State>, at: Option<POINT>, keyboard: bool) {
    let Ok(mut state) = state.try_borrow_mut() else {
        return;
    };
    let grid = Grid::read(hwnd);
    state.menu = Some(Menu {
        at: at.map(|point| (grid.dip(point.x), grid.dip(point.y))),
        selected: keyboard.then_some(OPEN),
        pointer: None,
    });
    invalidate(hwnd);
}

pub(super) fn input(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    cell: &RefCell<State>,
) -> Option<LRESULT> {
    let mut guard = cell.try_borrow_mut().ok()?;
    let state = &mut *guard;
    let grid = Grid::read(hwnd);
    let title_left = state.title_left(grid);
    let menu = state.menu.as_mut()?;
    let (left, top) = menu.origin(grid, title_left);
    let inside = |point: POINT| {
        let (x, y) = (grid.dip(point.x) - left, grid.dip(point.y) - top);
        ((0.0..WIDTH).contains(&x) && (0.0..HEIGHT).contains(&y)).then_some((x, y))
    };
    let on_screen = || {
        let mut point = coords(lp);
        let _ = unsafe { ScreenToClient(hwnd, &mut point) };
        point
    };
    let mut command = None;
    match msg {
        WM_NCHITTEST => {
            inside(on_screen())?;
            return Some(LRESULT(HTCLIENT as isize));
        }
        WM_MOUSEMOVE => {
            let point = coords(lp);
            let at = (grid.dip(point.x), grid.dip(point.y));
            if menu.pointer.replace(at).is_some_and(|before| before != at) {
                let row = inside(point)
                    .and_then(|(x, y)| row_at(x, y))
                    .filter(|&row| enabled(row, &state.sheet));
                if menu.selected != row {
                    menu.selected = row;
                    invalidate(hwnd);
                }
            }
        }
        WM_NCMOUSEMOVE => {
            menu.selected = None;
            return None;
        }
        WM_LBUTTONUP => {
            if let Some((x, y)) = inside(coords(lp)) {
                if let Some(row) = row_at(x, y).filter(|&row| enabled(row, &state.sheet)) {
                    if row == ZOOM {
                        let x = x - INSET;
                        if let Some((_, factor, ..)) = ZOOMS
                            .iter()
                            .find(|(_, _, left, right)| (*left..*right).contains(&x))
                        {
                            state.zoom(hwnd, *factor, None);
                        }
                    } else {
                        command = Some(row);
                    }
                }
            } else {
                state.menu = None;
                invalidate(hwnd);
            }
        }
        WM_KEYDOWN => {
            let key = wp.0 as u16;
            if ctrl() && key != VK_CONTROL.0 {
                state.menu = None;
                invalidate(hwnd);
                return None;
            }
            let zoom = menu.selected == Some(ZOOM);
            if key == VK_ESCAPE.0 {
                state.menu = None;
            } else if key == VK_DOWN.0 || key == VK_TAB.0 {
                menu.selected = next(menu.selected, true, &state.sheet);
            } else if key == VK_UP.0 {
                menu.selected = next(menu.selected, false, &state.sheet);
            } else if key == VK_HOME.0 {
                menu.selected = next(None, true, &state.sheet);
            } else if key == VK_END.0 {
                menu.selected = next(None, false, &state.sheet);
            } else if zoom && key == VK_LEFT.0 {
                state.zoom(hwnd, Some(0.8), None);
            } else if zoom && key == VK_RIGHT.0 {
                state.zoom(hwnd, Some(1.25), None);
            } else if zoom && key == VK_RETURN.0 {
                state.zoom(hwnd, None, None);
            } else if key == VK_RETURN.0 {
                command = menu.selected;
            }
            invalidate(hwnd);
        }
        WM_LBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_CHAR => {}
        WM_CONTEXTMENU => {
            if lp.0 as i32 == -1 || inside(on_screen()).is_none() {
                return None;
            }
        }
        WM_SYSCOMMAND if wp.0 & 0xFFF0 == SC_KEYMENU as usize && lp.0 == 0 => {
            state.menu = None;
            invalidate(hwnd);
        }
        WM_NCLBUTTONDOWN => {
            state.menu = None;
            invalidate(hwnd);
            return None;
        }
        WM_ACTIVATE if wp.0 as u16 == WA_INACTIVE as u16 => {
            state.menu = None;
            invalidate(hwnd);
            return None;
        }
        _ => return None,
    }
    if let Some(row) = command {
        drop(guard);
        run(hwnd, cell, row);
    }
    Some(LRESULT(0))
}

pub(super) fn run(hwnd: HWND, state: &RefCell<State>, row: usize) {
    let path = {
        let mut state = state.borrow_mut();
        if !enabled(row, &state.sheet) {
            return;
        }
        state.menu = None;
        invalidate(hwnd);
        state.path.clone()
    };
    match row {
        OPEN => open_document(hwnd, state),
        REVEAL => {
            if let Some(path) = path {
                opening::Action::Reveal.run(hwnd, &path);
            }
        }
        FIND => state.borrow_mut().open_find(hwnd),
        SETTINGS => settings::show(hwnd, state),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{HEIGHT, ROW, ROWS, enabled, next, row_at};
    use crate::platform::windows::Sheet;

    #[test]
    fn rows_fill_the_drawn_menu_and_skip_unavailable_commands() {
        assert_eq!(ROWS[7].2 + ROW + 5.0, HEIGHT);
        assert_eq!(row_at(130.0, 5.0), Some(0));
        assert_eq!(row_at(130.0, 164.9), Some(4));
        assert_eq!(row_at(130.0, 169.0), None);
        assert_eq!(row_at(3.0, 20.0), None);
        assert!((1..=3).all(|row| !enabled(row, &Sheet::Empty)));
        assert_eq!(next(Some(0), true, &Sheet::Empty), Some(7));
        assert_eq!(next(Some(7), true, &Sheet::Empty), Some(0));
        assert_eq!(next(None, true, &Sheet::Empty), Some(0));
        assert_eq!(next(None, false, &Sheet::Empty), Some(7));
    }
}
