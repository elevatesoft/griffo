use std::io::{Cursor, Read};

use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

use super::*;

const BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/notices.zip"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Settings,
    About,
    Licenses,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Corner,
    Appearance(u8),
    Motion(bool),
    GitHub,
    Problems,
    Notices,
    Notice(usize),
}

pub(super) struct Notice {
    pub name: String,
    pub license: String,
    file: String,
}

pub(super) struct Expanded {
    pub index: usize,
    pub layout: IDWriteTextLayout,
    pub height: f32,
    pub text: Vec<u16>,
    pub selection: Option<(usize, usize)>,
}

impl Expanded {
    pub fn selected(&self) -> Option<&[u16]> {
        let (a, b) = self.selection?;
        (a != b).then(|| &self.text[a.min(b)..a.max(b)])
    }
}

pub(super) struct Panel {
    pub page: Page,
    pub appearance: u8,
    pub reduce_motion: bool,
    pub notices: Vec<Notice>,
    pub focus: Option<Control>,
    pub hover: Option<Control>,
    pub pressed: Option<Control>,
    pub expanded: Option<Expanded>,
    pub scroll: f32,
    dragging_text: bool,
    jump: String,
    jump_at: Option<Instant>,
}

pub(super) struct SettingWord {
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub control: Control,
    pub selected: bool,
}

pub(super) fn choice_words(
    panel: &Panel,
    mut measure: impl FnMut(&str, bool) -> f32,
) -> Vec<SettingWord> {
    let mut words = Vec::with_capacity(5);
    let mut row = |y, choices: &[(&'static str, Control, bool)]| {
        let mut x = 152.0;
        for &(label, control, selected) in choices {
            let width = measure(label, selected);
            words.push(SettingWord {
                label,
                x,
                y,
                width,
                control,
                selected,
            });
            x += width + 20.0;
        }
    };
    row(
        58.0,
        &[
            ("System", Control::Appearance(0), panel.appearance == 0),
            ("Light", Control::Appearance(1), panel.appearance == 1),
            ("Dark", Control::Appearance(2), panel.appearance == 2),
        ],
    );
    row(
        98.0,
        &[
            ("Off", Control::Motion(false), !panel.reduce_motion),
            ("On", Control::Motion(true), panel.reduce_motion),
        ],
    );
    words
}

impl Panel {
    pub fn new(appearance: u8, reduce_motion: bool) -> Self {
        Self {
            page: Page::Settings,
            appearance,
            reduce_motion,
            notices: notices(),
            focus: None,
            hover: None,
            pressed: None,
            expanded: None,
            scroll: 0.0,
            dragging_text: false,
            jump: String::new(),
            jump_at: None,
        }
    }

    pub fn title(&self) -> &'static str {
        match self.page {
            Page::Settings => "Settings",
            Page::About => "About",
            Page::Licenses => "Licenses",
        }
    }

    pub fn corner(&self) -> &'static str {
        match self.page {
            Page::Settings => "About",
            Page::About => "Settings",
            Page::Licenses => "About",
        }
    }

    pub fn height(&self) -> f32 {
        if self.page == Page::Licenses {
            520.0
        } else {
            304.0
        }
    }

    pub fn page(&mut self, page: Page) {
        self.page = page;
        self.focus = None;
        self.hover = None;
        self.pressed = None;
        self.expanded = None;
        self.scroll = 0.0;
        self.jump.clear();
    }

    pub fn row_top(&self, index: usize) -> f32 {
        40.0 + index as f32 * 28.0 - self.scroll
            + self
                .expanded
                .as_ref()
                .filter(|row| index > row.index)
                .map_or(0.0, |row| row.height + 20.0)
    }

    pub fn max_scroll(&self, height: f32) -> f32 {
        (self.row_top(self.notices.len()) + self.scroll + 8.0 - height).max(0.0)
    }

    pub fn move_scroll(&mut self, delta: f32, height: f32) {
        self.scroll = (self.scroll + delta).clamp(0.0, self.max_scroll(height));
    }

    pub fn hit(&self, x: f32, y: f32, width: f32, words: &[SettingWord]) -> Option<Control> {
        if (width - 145.0..width - 55.0).contains(&x) && (4.0..28.0).contains(&y) {
            return Some(Control::Corner);
        }
        match self.page {
            Page::Settings => words
                .iter()
                .find(|word| {
                    (word.x - 3.0..word.x + word.width + 3.0).contains(&x)
                        && (word.y - 2.0..word.y + 22.0).contains(&y)
                })
                .map(|word| word.control),
            Page::About => [
                (178.0, 264.0, Control::GitHub),
                (218.0, 274.0, Control::Problems),
                (258.0, 360.0, Control::Notices),
            ]
            .into_iter()
            .find_map(|(top, right, control)| {
                ((152.0..right).contains(&x) && (top..top + 20.0).contains(&y)).then_some(control)
            }),
            Page::Licenses if (16.0..476.0).contains(&x) && y >= 32.0 => (0..self.notices.len())
                .find(|&index| {
                    let top = self.row_top(index);
                    (top..top + 28.0).contains(&y)
                })
                .map(Control::Notice),
            _ => None,
        }
    }

    pub fn tab(&mut self, backwards: bool, height: f32) {
        let mut controls = match self.page {
            Page::Settings => vec![
                Control::Appearance(0),
                Control::Appearance(1),
                Control::Appearance(2),
                Control::Motion(false),
                Control::Motion(true),
            ],
            Page::About => vec![Control::GitHub, Control::Problems, Control::Notices],
            Page::Licenses => (0..self.notices.len()).map(Control::Notice).collect(),
        };
        controls.push(Control::Corner);
        let len = controls.len();
        let index = self
            .focus
            .and_then(|focus| controls.iter().position(|&control| control == focus));
        let next = match (index, backwards) {
            (Some(index), true) => (index + len - 1) % len,
            (Some(index), false) => (index + 1) % len,
            (None, true) => len - 1,
            (None, false) => 0,
        };
        self.focus = Some(controls[next]);
        if let Control::Notice(index) = controls[next] {
            self.show_notice(index, height);
        }
    }

    fn show_notice(&mut self, index: usize, height: f32) {
        let top = self.row_top(index);
        if top < 40.0 {
            self.move_scroll(top - 40.0, height);
        } else if top + 28.0 > height {
            self.move_scroll(top + 28.0 - height, height);
        }
    }

    fn type_notice(&mut self, ch: char, height: f32) {
        let now = Instant::now();
        if self
            .jump_at
            .is_none_or(|last| now.duration_since(last) > Duration::from_millis(900))
        {
            self.jump.clear();
        }
        self.jump_at = Some(now);
        self.jump.extend(ch.to_lowercase());
        if let Some(index) = self
            .notices
            .iter()
            .position(|notice| notice.name.to_lowercase().starts_with(&self.jump))
        {
            self.focus = Some(Control::Notice(index));
            self.show_notice(index, height);
        }
    }

    fn notice_point(&self, x: f32, y: f32, dragging: bool) -> Option<usize> {
        let row = self.expanded.as_ref()?;
        let top = self.row_top(row.index) + 36.0;
        if !dragging
            && (!(24.0..460.0).contains(&x) || !(top..top + row.height).contains(&y) || y < 32.0)
        {
            return None;
        }
        text_hit::position(&row.layout, x - 24.0, y - top).map(|offset| offset.min(row.text.len()))
    }

    pub fn notice_text(&self, index: usize) -> Option<String> {
        let mut archive = zip::ZipArchive::new(Cursor::new(BUNDLE)).ok()?;
        let mut text = String::new();
        archive
            .by_name(&self.notices.get(index)?.file)
            .ok()?
            .read_to_string(&mut text)
            .ok()?;
        Some(text)
    }
}

fn notices() -> Vec<Notice> {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(BUNDLE)) else {
        return Vec::new();
    };
    let Ok(mut index) = archive.by_name("index.tsv") else {
        return Vec::new();
    };
    let mut text = String::new();
    if index.read_to_string(&mut text).is_err() {
        return Vec::new();
    }
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(Notice {
                name: fields.next()?.into(),
                license: fields.next()?.into(),
                file: fields.next()?.into(),
            })
        })
        .collect()
}

pub(super) fn show(owner: HWND, cell: &RefCell<State>) {
    let Ok(mut state) = cell.try_borrow_mut() else {
        return;
    };
    if let Some((hwnd, _)) = &state.settings
        && unsafe { IsWindow(Some(*hwnd)).as_bool() }
    {
        unsafe {
            let _ = SetForegroundWindow(*hwnd);
        }
        return;
    }
    let Ok(mut panel) = State::new() else {
        return;
    };
    panel.theme = state.theme;
    panel.follow_system = state.follow_system;
    panel.owner = Some(owner);
    panel.sheet = Sheet::Panel(Panel::new(state.appearance(), state.reduce_motion));
    let panel = Box::new(RefCell::new(panel));
    let Ok(hwnd) = create_hwnd(&panel, Some(owner)) else {
        return;
    };
    resize_window(hwnd, Grid::read(hwnd), 492.0, 304.0);
    set_border(hwnd, state.theme);
    panel.borrow_mut().border = Some(state.theme);
    state.settings = Some((hwnd, panel));
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    invalidate(hwnd);
}

pub(super) fn input(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    cell: &RefCell<State>,
) -> Option<LRESULT> {
    if !matches!(
        msg,
        WM_KEYDOWN
            | WM_CHAR
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_MOUSEWHEEL
            | WM_MOUSEMOVE
            | WM_CAPTURECHANGED
    ) {
        return None;
    }
    let mut close = false;
    let mut state = cell.try_borrow_mut().ok()?;
    let grid = Grid::read(hwnd);
    let height = grid.dip(grid.height);
    let words = match &state.sheet {
        Sheet::Panel(panel) if panel.page == Page::Settings => {
            state.painter.settings_choices(panel)
        }
        _ => Vec::new(),
    };
    let Sheet::Panel(panel) = &mut state.sheet else {
        return None;
    };
    let mut action = None;
    let mut release = false;
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let point = coords(lp);
            let (x, y) = (grid.dip(point.x), grid.dip(point.y));
            let hit = panel.hit(x, y, grid.dip(grid.width), &words);
            if msg == WM_LBUTTONDOWN {
                panel.pressed = hit;
                panel.focus = None;
                if let Some(offset) = panel.notice_point(x, y, false) {
                    panel.expanded.as_mut().unwrap().selection = Some((offset, offset));
                    panel.dragging_text = true;
                    unsafe {
                        SetCapture(hwnd);
                    }
                } else if let Some(row) = &mut panel.expanded {
                    row.selection = None;
                }
            } else if panel.dragging_text {
                panel.dragging_text = false;
                panel.pressed = None;
                if let Some(offset) = panel.notice_point(x, y, true)
                    && let Some((_, end)) = panel
                        .expanded
                        .as_mut()
                        .and_then(|row| row.selection.as_mut())
                {
                    *end = offset;
                }
                release = true;
            } else if panel.pressed.take() == hit {
                action = hit;
            }
        }
        WM_MOUSEMOVE => {
            if !panel.dragging_text {
                return None;
            }
            let point = coords(lp);
            if let Some(offset) = panel.notice_point(grid.dip(point.x), grid.dip(point.y), true)
                && let Some((_, end)) = panel
                    .expanded
                    .as_mut()
                    .and_then(|row| row.selection.as_mut())
            {
                *end = offset;
            }
        }
        WM_CAPTURECHANGED => panel.dragging_text = false,
        WM_MOUSEWHEEL => panel.move_scroll(-f32::from((wp.0 >> 16) as i16), height),
        WM_CHAR => {
            if panel.page == Page::Licenses
                && !ctrl()
                && let Some(ch) =
                    char::from_u32(wp.0 as u32).filter(|ch| !ch.is_control() && !ch.is_whitespace())
            {
                panel.type_notice(ch, height);
            }
        }
        WM_KEYDOWN => match wp.0 as u16 {
            key if key == u16::from(b'C') && ctrl() => {
                if let Some(text) = panel.expanded.as_ref().and_then(Expanded::selected) {
                    clipboard::write(hwnd, text);
                }
            }
            key if key == u16::from(b'A') && ctrl() => {
                if let Some(row) = &mut panel.expanded {
                    row.selection = Some((0, row.text.len()));
                }
            }
            key if key == VK_TAB.0 => {
                panel.tab(unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }, height)
            }
            key if key == VK_ESCAPE.0 => {
                if panel.expanded.take().is_some() {
                    panel.move_scroll(0.0, height);
                } else {
                    match panel.page {
                        Page::Settings => close = true,
                        Page::About => panel.page(Page::Settings),
                        Page::Licenses => panel.page(Page::About),
                    }
                }
                resize_panel(hwnd, panel);
            }
            key if key == VK_RETURN.0 || key == VK_SPACE.0 => action = panel.focus,
            key if key == VK_UP.0 || key == VK_DOWN.0 => panel.tab(key == VK_UP.0, height),
            key if key == VK_PRIOR.0 || key == VK_NEXT.0 => {
                let direction = if key == VK_PRIOR.0 { -1.0 } else { 1.0 };
                panel.move_scroll(direction * (height - 40.0), height);
            }
            _ => {}
        },
        _ => {}
    }
    if let Some(action) = action {
        activate(hwnd, &mut state, action);
    }
    drop(state);
    if release {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
    if close {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    } else {
        invalidate(hwnd);
    }
    Some(LRESULT(0))
}

fn activate(hwnd: HWND, state: &mut State, control: Control) {
    let Sheet::Panel(panel) = &mut state.sheet else {
        return;
    };
    match control {
        Control::Corner => {
            panel.page(match panel.page {
                Page::Settings | Page::Licenses => Page::About,
                Page::About => Page::Settings,
            });
            resize_panel(hwnd, panel);
        }
        Control::Notices => {
            panel.page(Page::Licenses);
            resize_panel(hwnd, panel);
        }
        Control::Notice(index) => {
            panel.expanded = if panel
                .expanded
                .as_ref()
                .is_some_and(|row| row.index == index)
            {
                None
            } else {
                panel
                    .notice_text(index)
                    .and_then(|text| state.painter.notice(index, &text).ok())
            };
            let grid = Grid::read(hwnd);
            panel.move_scroll(0.0, grid.dip(grid.height));
        }
        Control::Appearance(_) | Control::Motion(_) => {
            match control {
                Control::Appearance(value) => panel.appearance = value,
                Control::Motion(value) => panel.reduce_motion = value,
                _ => unreachable!(),
            }
            let (appearance, reduce_motion) = (panel.appearance, panel.reduce_motion);
            state.set_preferences(hwnd, appearance, reduce_motion);
            unsafe {
                let _ = PostMessageW(
                    state.owner,
                    PREFERENCES_CHANGED,
                    WPARAM(appearance as usize),
                    LPARAM(reduce_motion as isize),
                );
            }
        }
        Control::GitHub | Control::Problems => unsafe {
            let link = if control == Control::GitHub {
                w!("https://github.com/elevatesoft/griffo")
            } else {
                w!("https://github.com/elevatesoft/griffo/issues/new")
            };
            ShellExecuteW(
                Some(hwnd),
                w!("open"),
                link,
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        },
    }
}

fn resize_panel(hwnd: HWND, panel: &Panel) {
    resize_window(hwnd, Grid::read(hwnd), 492.0, panel.height());
    let title: Vec<_> = panel.title().encode_utf16().chain([0]).collect();
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(title.as_ptr()));
    }
}
