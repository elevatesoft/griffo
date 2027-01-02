use std::{cell::RefCell, collections::BTreeSet};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::KeyboardAndMouse::{
            GetKeyState, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN,
            VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
        },
        WindowsAndMessaging::*,
    },
};

use super::{
    Grid, Sheet, State, coords, ctrl, editing, invalidate, open_document, opening, settings,
};

const WIDTH: f32 = 264.0;
const HEIGHT: f32 = 252.0;
pub(super) const INSET: f32 = 5.0;
pub(super) const ROW: f32 = 32.0;

const OPEN: usize = 0;
const SAVE: usize = 1;
const SAVE_AS: usize = 2;
const REVEAL: usize = 3;
const FIND: usize = 4;
pub(super) const ZOOM: usize = 5;
const SETTINGS: usize = 6;

pub(super) const ZOOMS: [(&str, Option<f64>, f32, f32); 3] = [
    ("Zoom out", Some(0.8), 128.0, 160.0),
    ("Reset zoom", None, 162.0, 218.0),
    ("Zoom in", Some(1.25), 220.0, 252.0),
];

pub(super) const ROWS: [(&str, &str, f32); 7] = [
    ("Open…", "Ctrl+O", 5.0),
    ("Save", "Ctrl+S", 37.0),
    ("Save as…", "Ctrl+Shift+S", 69.0),
    ("Show in File Explorer", "", 101.0),
    ("Find…", "Ctrl+F", 142.0),
    ("Zoom", "", 174.0),
    ("Settings", "Ctrl+,", 215.0),
];

pub(super) type Commands = [bool; ROWS.len()];

pub(super) struct Menu {
    delete: Option<(String, BTreeSet<usize>)>,
    at: Option<(f32, f32)>,
    pub selected: Option<usize>,
    pointer: Option<(f32, f32)>,
}

impl Menu {
    pub fn origin(&self, grid: Grid, title_left: f32) -> (f32, f32) {
        let (x, y) = self.at.unwrap_or((title_left - 17.0, 32.0));
        let (width, height) = self.size();
        (
            grid.snap(x.min(grid.dip(grid.width) - width).max(0.0)),
            grid.snap(y.min(grid.dip(grid.height) - height).max(0.0)),
        )
    }

    pub fn size(&self) -> (f32, f32) {
        if self.delete.is_some() {
            (160.0, ROW + 2.0 * INSET)
        } else {
            (WIDTH, HEIGHT)
        }
    }

    pub fn commands(&self) -> bool {
        self.delete.is_none()
    }

    pub fn rows(&self) -> Vec<(&str, &str, f32)> {
        self.delete
            .as_ref()
            .map_or_else(|| ROWS.to_vec(), |(label, _)| vec![(label, "", INSET)])
    }

    pub fn on(&self, row: usize, commands: &Commands) -> bool {
        if self.delete.is_some() {
            row == 0
        } else {
            commands[row]
        }
    }
}

impl State {
    pub(super) fn commands(&self) -> Commands {
        std::array::from_fn(|row| match row {
            SAVE => self.unsaved() && !self.busy(),
            SAVE_AS => matches!(self.sheet, Sheet::Pdf(_)) && !self.busy(),
            _ => enabled(row, &self.sheet),
        })
    }
}

fn enabled(row: usize, sheet: &Sheet) -> bool {
    match row {
        OPEN | SETTINGS => true,
        REVEAL => !matches!(sheet, Sheet::Empty | Sheet::Loading),
        FIND => matches!(sheet, Sheet::Pdf(_) | Sheet::Flow(..)),
        ZOOM => matches!(sheet, Sheet::Pdf(_)),
        _ => false,
    }
}

fn row_at(menu: &Menu, x: f32, y: f32) -> Option<usize> {
    if !(INSET..menu.size().0 - INSET).contains(&x) {
        return None;
    }
    menu.rows()
        .iter()
        .position(|(_, _, top)| (*top..top + ROW).contains(&y))
}

#[derive(Debug, PartialEq)]
enum Step {
    Close,
    Select(Option<usize>),
    Zoom(Option<f64>),
    Run(usize),
    Stay,
}

fn step(key: u16, shift: bool, menu: &Menu, commands: &Commands) -> Step {
    let forward = |forward, from| Step::Select(next(from, forward, menu, commands));
    let zoom = menu.commands() && menu.selected == Some(ZOOM);
    match key {
        key if key == VK_ESCAPE.0 => Step::Close,
        key if key == VK_DOWN.0 => forward(true, menu.selected),
        key if key == VK_UP.0 => forward(false, menu.selected),
        key if key == VK_TAB.0 => forward(!shift, menu.selected),
        key if key == VK_HOME.0 => forward(true, None),
        key if key == VK_END.0 => forward(false, None),
        key if zoom && key == VK_LEFT.0 => Step::Zoom(Some(0.8)),
        key if zoom && key == VK_RIGHT.0 => Step::Zoom(Some(1.25)),
        key if key == VK_RETURN.0 || key == VK_SPACE.0 => match menu.selected {
            Some(_) if zoom => Step::Zoom(None),
            Some(row) => Step::Run(row),
            None => Step::Stay,
        },
        _ => Step::Stay,
    }
}

fn next(selected: Option<usize>, forward: bool, menu: &Menu, commands: &Commands) -> Option<usize> {
    let count = menu.rows().len();
    let step = if forward { 1 } else { count - 1 };
    let mut row = selected.unwrap_or(if forward { count - 1 } else { 0 });
    for _ in 0..count {
        row = (row + step) % count;
        if menu.on(row, commands) {
            return Some(row);
        }
    }
    None
}

pub(super) fn show(hwnd: HWND, state: &RefCell<State>, at: Option<POINT>, keyboard: bool) {
    let Ok(mut state) = state.try_borrow_mut() else {
        return;
    };
    state.blur_find(hwnd);
    let grid = Grid::read(hwnd);
    state.menu = Some(Menu {
        delete: None,
        at: at.map(|point| (grid.dip(point.x), grid.dip(point.y))),
        selected: keyboard.then_some(OPEN),
        pointer: None,
    });
    invalidate(hwnd);
}

pub(super) fn show_delete(
    hwnd: HWND,
    state: &mut State,
    at: POINT,
    label: String,
    pages: BTreeSet<usize>,
) {
    state.blur_find(hwnd);
    let grid = Grid::read(hwnd);
    state.menu = Some(Menu {
        delete: Some((label, pages)),
        at: Some((grid.dip(at.x), grid.dip(at.y))),
        selected: None,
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
    let commands = state.commands();
    let menu = state.menu.as_mut()?;
    let (left, top) = menu.origin(grid, title_left);
    let (width, height) = menu.size();
    let inside = |point: POINT| {
        let (x, y) = (grid.dip(point.x) - left, grid.dip(point.y) - top);
        ((0.0..width).contains(&x) && (0.0..height).contains(&y)).then_some((x, y))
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
            state.sidebar.pointer = Some(at);
            if menu.pointer.replace(at).is_some_and(|before| before != at) {
                let row = inside(point)
                    .and_then(|(x, y)| row_at(menu, x, y))
                    .filter(|&row| menu.on(row, &commands));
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
                if let Some(row) = row_at(menu, x, y).filter(|&row| menu.on(row, &commands)) {
                    if menu.commands() && row == ZOOM {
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
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
            match step(key, shift, menu, &commands) {
                Step::Close => state.menu = None,
                Step::Select(row) => menu.selected = row,
                Step::Zoom(factor) => state.zoom(hwnd, factor, None),
                Step::Run(row) => command = Some(row),
                Step::Stay => {}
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
        let commands = state.commands();
        let Some(menu) = state.menu.take_if(|menu| menu.on(row, &commands)) else {
            return;
        };
        invalidate(hwnd);
        if let Some((_, pages)) = menu.delete {
            state.delete_pages(hwnd, &pages);
            return;
        }
        state.path.clone()
    };
    match row {
        OPEN => open_document(hwnd, state),
        SAVE => state.borrow_mut().save(hwnd),
        SAVE_AS => editing::save_as(hwnd, state),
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
    use std::collections::BTreeSet;

    use super::*;

    fn menu(selected: Option<usize>, delete: bool) -> Menu {
        Menu {
            delete: delete.then(|| ("Delete 2 pages".into(), BTreeSet::from([1, 2]))),
            at: None,
            selected,
            pointer: None,
        }
    }

    #[test]
    fn keys_move_both_ways_and_space_does_what_enter_does() {
        let on: Commands = std::array::from_fn(|row| row != REVEAL);
        let key = |key: u16, shift, selected| step(key, shift, &menu(selected, false), &on);
        assert_eq!(key(VK_TAB.0, false, Some(2)), Step::Select(Some(4)));
        assert_eq!(key(VK_TAB.0, true, Some(4)), Step::Select(Some(2)));
        assert_eq!(key(VK_TAB.0, true, Some(0)), Step::Select(Some(6)));
        for run in [VK_RETURN.0, VK_SPACE.0] {
            assert_eq!(key(run, false, Some(1)), Step::Run(1));
            assert_eq!(key(run, false, Some(ZOOM)), Step::Zoom(None));
            assert_eq!(key(run, false, None), Step::Stay);
            assert_eq!(
                step(run, false, &menu(Some(0), true), &[false; 7]),
                Step::Run(0)
            );
        }
        let delete = menu(None, true);
        assert_eq!(delete.size(), (160.0, 42.0));
        assert_eq!(row_at(&delete, 80.0, 20.0), Some(0));
        assert_eq!(next(None, true, &delete, &[false; 7]), Some(0));
    }

    #[test]
    fn rows_fill_the_drawn_menu_and_skip_unavailable_commands() {
        assert_eq!(ROWS[6].2 + ROW + 5.0, HEIGHT);
        let menu = menu(None, false);
        assert_eq!(row_at(&menu, 130.0, 5.0), Some(0));
        assert_eq!(row_at(&menu, 130.0, 132.9), Some(3));
        assert_eq!(row_at(&menu, 130.0, 137.0), None);
        assert_eq!(row_at(&menu, 3.0, 20.0), None);
        let empty: Commands = std::array::from_fn(|row| enabled(row, &Sheet::Empty));
        assert!((1..=3).all(|row| !enabled(row, &Sheet::Empty)));
        assert_eq!(next(Some(0), true, &menu, &empty), Some(6));
        assert_eq!(next(Some(6), true, &menu, &empty), Some(0));
        assert_eq!(next(None, true, &menu, &empty), Some(0));
        assert_eq!(next(None, false, &menu, &empty), Some(6));
    }
}
