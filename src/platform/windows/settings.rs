mod options;
mod prefs;

use std::{io::Read, sync::OnceLock};

use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

use crate::colors::{Appearance, Choice, Rgb};

use super::*;
pub(super) use options::{
    ChoiceWord, ColorRow, FONT_ROW, FONT_TOP, FontMenu, HUES, SYSTEM_FONT, choice_words,
    field_color, field_point,
};
pub(super) use prefs::Values;

const BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/notices.z"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Settings,
    About,
    Licenses,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Corner,
    Appearance(Appearance),
    Motion(bool),
    Margins(MarginMode),
    Color(ColorRow, Choice),
    Hex(ColorRow),
    Picker(ColorRow),
    FontField,
    FontItem(usize),
    GitHub,
    Problems,
    Notices,
    Notice(usize),
}

pub(super) struct Notice {
    pub name: &'static str,
    pub license: &'static str,
    #[cfg(test)]
    file: &'static str,
    text: &'static str,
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
    pub values: Values,
    pub notices: &'static [Notice],
    pub focus: Option<Control>,
    pub hover: Option<Control>,
    pub pressed: Option<Control>,
    pub expanded: Option<Expanded>,
    pub scroll: f32,
    pub picker: Option<ColorRow>,
    pub hex_input: Option<(ColorRow, String)>,
    pub font_menu: Option<FontMenu>,
    picker_drag: bool,
    notice_drag: bool,
    jump: String,
    jump_at: Option<Instant>,
}

impl Panel {
    pub fn new(values: Values) -> Self {
        Self {
            page: Page::Settings,
            values,
            notices: notices(),
            focus: None,
            hover: None,
            pressed: None,
            expanded: None,
            scroll: 0.0,
            picker: None,
            hex_input: None,
            font_menu: None,
            picker_drag: false,
            notice_drag: false,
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
        if self.page == Page::Licenses || self.font_menu.is_some() {
            520.0
        } else if self.picker.is_some() {
            400.0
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
        self.picker = None;
        self.hex_input = None;
        self.font_menu = None;
        self.jump.clear();
    }

    pub fn color_top(&self, row: ColorRow) -> f32 {
        match row {
            ColorRow::Accent => 178.0,
            ColorRow::Select => {
                218.0
                    + if self.picker == Some(ColorRow::Accent) {
                        96.0
                    } else {
                        0.0
                    }
            }
        }
    }

    pub fn font_top(&self) -> f32 {
        258.0 + if self.picker.is_some() { 96.0 } else { 0.0 }
    }

    pub fn hex_text(&self, row: ColorRow, theme: Theme) -> String {
        self.hex_input
            .as_ref()
            .filter(|(editing, _)| *editing == row)
            .map_or_else(
                || {
                    row.pick(&self.values.colors)
                        .typed(row.presets(), theme)
                        .to_string()
                },
                |(_, text)| text.clone(),
            )
    }

    fn sample_color(&mut self, row: ColorRow, x: f32, y: f32) {
        let color = field_color(
            (x - 152.0) / 316.0,
            ((y - self.color_top(row) - 34.0) / 80.0).clamp(0.0, 1.0),
        );
        *row.pick_mut(&mut self.values.colors) = crate::colors::Pick {
            choice: Choice::Custom,
            custom: Some(color),
        };
        self.hex_input = None;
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

    pub fn hit(&self, x: f32, y: f32, width: f32, words: &[ChoiceWord]) -> Option<Control> {
        if (width - 145.0..width - 55.0).contains(&x) && (4.0..28.0).contains(&y) {
            return Some(Control::Corner);
        }
        match self.page {
            Page::Settings => {
                if let Some(word) = words.iter().find(|word| {
                    (word.left - 3.0..word.right + 3.0).contains(&x)
                        && (word.top - 2.0..word.top + 22.0).contains(&y)
                }) {
                    return Some(word.control);
                }
                for row in [ColorRow::Accent, ColorRow::Select] {
                    let top = self.color_top(row);
                    if (top - 2.0..top + 22.0).contains(&y) {
                        if (392.0..468.0).contains(&x) {
                            return Some(Control::Hex(row));
                        }
                        let index =
                            (0..6).find(|&index| (x - (160.0 + index as f32 * 32.0)).abs() <= 12.0);
                        if let Some(index) = index {
                            return Some(Control::Color(row, Choice::Preset(index)));
                        }
                        if (352.0..376.0).contains(&x) {
                            return Some(Control::Color(row, Choice::Custom));
                        }
                    }
                    if self.picker == Some(row)
                        && (152.0..468.0).contains(&x)
                        && (top + 34.0..top + 114.0).contains(&y)
                    {
                        return Some(Control::Picker(row));
                    }
                }
                if (152.0..468.0).contains(&x)
                    && (self.font_top()..self.font_top() + 24.0).contains(&y)
                {
                    return Some(Control::FontField);
                }
                if let Some(menu) = &self.font_menu
                    && (144.0..476.0).contains(&x)
                    && (FONT_TOP..512.0).contains(&y)
                {
                    let index = ((y + menu.scroll - FONT_TOP) / FONT_ROW) as usize;
                    return (index < menu.visible.len()).then_some(Control::FontItem(index));
                }
                None
            }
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
                Control::Appearance(Appearance::System),
                Control::Appearance(Appearance::Light),
                Control::Appearance(Appearance::Dark),
                Control::Motion(false),
                Control::Motion(true),
                Control::Margins(MarginMode::Original),
                Control::Margins(MarginMode::Vertical),
                Control::Margins(MarginMode::All),
            ],
            Page::About => vec![Control::GitHub, Control::Problems, Control::Notices],
            Page::Licenses => (0..self.notices.len()).map(Control::Notice).collect(),
        };
        if self.page == Page::Settings {
            for row in [ColorRow::Accent, ColorRow::Select] {
                controls.extend((0..6).map(|index| Control::Color(row, Choice::Preset(index))));
                controls.push(Control::Color(row, Choice::Custom));
                controls.push(Control::Hex(row));
            }
            controls.push(Control::FontField);
        }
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

    pub fn type_notice(&mut self, ch: char, height: f32) {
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

    pub fn notice_point(&self, x: f32, y: f32, dragging: bool) -> Option<usize> {
        let row = self.expanded.as_ref()?;
        let top = self.row_top(row.index) + 36.0;
        if !dragging
            && (!(24.0..460.0).contains(&x) || !(top..top + row.height).contains(&y) || y < 32.0)
        {
            return None;
        }
        text_hit::position(&row.layout, x - 24.0, y - top).map(|offset| offset.min(row.text.len()))
    }

    pub fn notice_text(&self, index: usize) -> Option<&'static str> {
        self.notices.get(index).map(|notice| notice.text)
    }
}

fn notices() -> &'static [Notice] {
    static RAW: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static INDEX: OnceLock<Option<Vec<Notice>>> = OnceLock::new();
    INDEX
        .get_or_init(|| {
            let raw = RAW.get_or_init(|| {
                const MAX: u64 = 4 * 1024 * 1024;
                let mut raw = Vec::new();
                let count = flate2::read::ZlibDecoder::new(BUNDLE)
                    .take(MAX + 1)
                    .read_to_end(&mut raw)
                    .ok()?;
                (count as u64 <= MAX).then_some(raw)
            });
            let mut bytes = raw.as_deref()?;
            let index = notice_record(&mut bytes)?;
            let mut texts = Vec::new();
            while !bytes.is_empty() {
                texts.push(notice_record(&mut bytes)?);
            }
            index
                .lines()
                .map(|line| {
                    let mut fields = line.split('\t');
                    let name = fields.next()?;
                    let license = fields.next()?;
                    let _file = fields.next()?;
                    let number: usize = fields.next()?.parse().ok()?;
                    Some(Notice {
                        name,
                        license,
                        #[cfg(test)]
                        file: _file,
                        text: *texts.get(number)?,
                    })
                })
                .collect()
        })
        .as_deref()
        .unwrap_or_default()
}

fn notice_record<'a>(bytes: &mut &'a [u8]) -> Option<&'a str> {
    let (size, rest) = bytes.split_at_checked(4)?;
    let len = u32::from_le_bytes(size.try_into().ok()?) as usize;
    let (text, rest) = rest.split_at_checked(len)?;
    *bytes = rest;
    std::str::from_utf8(text).ok()
}

#[cfg(test)]
#[test]
#[ignore = "requires the original Windows notices ZIP"]
fn about_keeps_every_original_windows_notice() {
    let path = std::env::var_os("GRIFFO_WINDOWS_REFERENCE_NOTICES")
        .expect("set GRIFFO_WINDOWS_REFERENCE_NOTICES to the original Windows notices ZIP");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut index = String::new();
    archive
        .by_name("index.tsv")
        .unwrap()
        .read_to_string(&mut index)
        .unwrap();
    let panel = Panel::new(Values::default());
    assert_eq!(panel.notices.len(), index.lines().count());
    assert!(!panel.notices.is_empty());
    for (position, line) in index.lines().enumerate() {
        let notice = &panel.notices[position];
        assert_eq!(
            line,
            format!("{}\t{}\t{}", notice.name, notice.license, notice.file)
        );
        let mut original = Vec::new();
        archive
            .by_name(notice.file)
            .unwrap()
            .read_to_end(&mut original)
            .unwrap();
        assert_eq!(
            panel.notice_text(position).unwrap().as_bytes(),
            original,
            "{}",
            notice.name
        );
    }
    println!(
        "Verified {} unchanged Windows About notices",
        panel.notices.len()
    );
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
    panel.values = state.values.clone();
    panel.values.colors.appearance = state.appearance();
    panel.persist = state.persist;
    panel.painter.set_ui_font(&state.values.font);
    panel.sheet = Sheet::Panel(Panel::new(panel.values.clone()));
    let panel = Box::new(RefCell::new(panel));
    let Ok(hwnd) = create_hwnd(&panel, Some(owner)) else {
        return;
    };
    resize_window(hwnd, Grid::read(hwnd), 492.0, 304.0);
    set_border(hwnd, state.shown(), state.contrast);
    panel.borrow_mut().border = Some(state.shown());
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
    let current_theme = state.theme;
    let words = match &state.sheet {
        Sheet::Panel(panel) if panel.page == Page::Settings => state.painter.choice_words(panel),
        _ => Vec::new(),
    };
    let Sheet::Panel(panel) = &mut state.sheet else {
        return None;
    };
    let mut action = None;
    let mut changed = false;
    let mut release = false;
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let point = coords(lp);
            let (x, y) = (grid.dip(point.x), grid.dip(point.y));
            let hit = panel.hit(x, y, grid.dip(grid.width), &words);
            if msg == WM_LBUTTONDOWN {
                if let Some((row, text)) = panel.hex_input.take() {
                    if hit == Some(Control::Hex(row)) {
                        panel.hex_input = Some((row, text));
                    } else if let Some(color) = Rgb::parse(&text) {
                        row.pick_mut(&mut panel.values.colors).enter(
                            color,
                            row.presets(),
                            current_theme,
                        );
                        changed = true;
                    }
                }
                panel.pressed = hit;
                panel.focus = None;
                if let Some(Control::Picker(row)) = hit {
                    panel.sample_color(row, x, y);
                    panel.picker_drag = true;
                    unsafe {
                        SetCapture(hwnd);
                    }
                } else if let Some(offset) = panel.notice_point(x, y, false) {
                    panel.expanded.as_mut().unwrap().selection = Some((offset, offset));
                    panel.notice_drag = true;
                    unsafe {
                        SetCapture(hwnd);
                    }
                } else if let Some(expanded) = &mut panel.expanded {
                    expanded.selection = None;
                }
            } else if panel.picker_drag {
                panel.picker_drag = false;
                panel.pressed = None;
                if let Some(row) = panel.picker {
                    panel.sample_color(row, x, y);
                }
                changed = true;
                release = true;
            } else if panel.notice_drag {
                panel.notice_drag = false;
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
            let point = coords(lp);
            let (x, y) = (grid.dip(point.x), grid.dip(point.y));
            if panel.picker_drag
                && let Some(row) = panel.picker
            {
                panel.sample_color(row, x, y);
            } else if panel.notice_drag {
                if let Some(offset) = panel.notice_point(x, y, true)
                    && let Some((_, end)) = panel
                        .expanded
                        .as_mut()
                        .and_then(|row| row.selection.as_mut())
                {
                    *end = offset;
                }
            } else {
                return None;
            }
        }
        WM_CAPTURECHANGED => {
            changed = std::mem::take(&mut panel.picker_drag);
            panel.notice_drag = false;
        }
        WM_MOUSEWHEEL => {
            let amount = -f32::from((wp.0 >> 16) as i16);
            if let Some(menu) = &mut panel.font_menu {
                menu.scroll(amount);
            } else {
                panel.move_scroll(amount, height);
            }
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32).filter(|ch| !ch.is_control()) {
                if let Some((_, text)) = &mut panel.hex_input {
                    if text.len() < 7 && (ch.is_ascii_hexdigit() || ch == '#' && text.is_empty()) {
                        text.push(ch.to_ascii_uppercase());
                    }
                } else if let Some(menu) = &mut panel.font_menu {
                    if menu.query.len() < 128 {
                        menu.query.push(ch);
                        menu.filter();
                    }
                } else if panel.page == Page::Licenses && !ctrl() && !ch.is_whitespace() {
                    panel.type_notice(ch, height);
                }
            }
        }
        WM_KEYDOWN => match wp.0 as u16 {
            key if key == u16::from(b'C') && ctrl() => {
                if let Some(text) = panel.expanded.as_ref().and_then(Expanded::selected) {
                    clipboard::write(hwnd, text);
                }
            }
            key if key == u16::from(b'V') && ctrl() => {
                if let Some((_, text)) = &mut panel.hex_input
                    && let Some(value) = clipboard::read(hwnd, 32)
                {
                    let value = String::from_utf16_lossy(&value);
                    if let Some(color) = Rgb::parse(&value) {
                        *text = color.to_string();
                    }
                }
            }
            key if key == u16::from(b'A') && ctrl() => {
                if let Some((_, text)) = &mut panel.hex_input {
                    text.clear();
                } else if let Some(row) = &mut panel.expanded {
                    row.selection = Some((0, row.text.len()));
                }
            }
            key if key == VK_TAB.0 => {
                panel.tab(unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }, height)
            }
            key if key == VK_ESCAPE.0 => {
                if panel.hex_input.take().is_some()
                    || panel.picker.take().is_some()
                    || panel.font_menu.take().is_some()
                {
                    panel.focus = None;
                } else if panel.expanded.take().is_some() {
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
            key if key == VK_RETURN.0 => {
                if let Some((row, text)) = panel.hex_input.take() {
                    if let Some(color) = Rgb::parse(&text) {
                        row.pick_mut(&mut panel.values.colors).enter(
                            color,
                            row.presets(),
                            current_theme,
                        );
                        changed = true;
                    }
                } else {
                    action = panel
                        .font_menu
                        .as_ref()
                        .map(|menu| Control::FontItem(menu.active))
                        .or(panel.focus);
                }
            }
            key if key == VK_SPACE.0 && panel.font_menu.is_none() => action = panel.focus,
            key if key == VK_BACK.0 || key == VK_DELETE.0 => {
                if let Some((_, text)) = &mut panel.hex_input {
                    text.pop();
                } else if let Some(menu) = &mut panel.font_menu {
                    menu.query.pop();
                    menu.filter();
                }
            }
            key if key == VK_UP.0 || key == VK_DOWN.0 => {
                if let Some(menu) = &mut panel.font_menu {
                    menu.step(if key == VK_UP.0 { -1 } else { 1 });
                } else {
                    panel.tab(key == VK_UP.0, height);
                }
            }
            key if key == VK_PRIOR.0 || key == VK_NEXT.0 => {
                let direction = if key == VK_PRIOR.0 { -1.0 } else { 1.0 };
                if let Some(menu) = &mut panel.font_menu {
                    menu.scroll(direction * (512.0 - FONT_TOP));
                } else {
                    panel.move_scroll(direction * (height - 40.0), height);
                }
            }
            _ => {}
        },
        _ => {}
    }
    if let Some(action) = action {
        changed |= activate(hwnd, &mut state, action);
    }
    apply_changes(hwnd, &mut state, changed);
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

pub(super) fn invoke(hwnd: HWND, state: &mut State, control: Control) {
    let changed = activate(hwnd, state, control);
    apply_changes(hwnd, state, changed);
    invalidate(hwnd);
}

pub(super) fn set_hex(hwnd: HWND, state: &mut State, row: ColorRow, text: &str) {
    let theme = state.theme;
    if let Sheet::Panel(panel) = &mut state.sheet
        && let Some(color) = Rgb::parse(text)
    {
        panel.hex_input = None;
        row.pick_mut(&mut panel.values.colors)
            .enter(color, row.presets(), theme);
        apply_changes(hwnd, state, true);
        invalidate(hwnd);
    }
}

fn apply_changes(hwnd: HWND, state: &mut State, changed: bool) {
    if changed && let Sheet::Panel(panel) = &state.sheet {
        let values = panel.values.clone();
        state.update_values(hwnd, values);
        if state.persist {
            state.values.write_registry();
        }
        if let Some(owner) = state.owner {
            unsafe {
                let _ = PostMessageW(Some(owner), PREFERENCES_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn activate(hwnd: HWND, state: &mut State, control: Control) -> bool {
    let Sheet::Panel(panel) = &mut state.sheet else {
        return false;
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
                    .and_then(|text| state.painter.notice(index, text).ok())
            };
            let grid = Grid::read(hwnd);
            panel.move_scroll(0.0, grid.dip(grid.height));
        }
        Control::Appearance(value) => {
            panel.values.colors.appearance = value;
            return true;
        }
        Control::Motion(value) => {
            panel.values.colors.reduce_motion = value;
            return true;
        }
        Control::Margins(value) => {
            panel.values.margins = value;
            return true;
        }
        Control::Color(row, Choice::Preset(index)) => {
            row.pick_mut(&mut panel.values.colors).choice = Choice::Preset(index);
            panel.hex_input = None;
            panel.picker = None;
            resize_panel(hwnd, panel);
            return true;
        }
        Control::Color(row, Choice::Custom) => {
            panel.hex_input = None;
            panel.font_menu = None;
            let pick = row.pick_mut(&mut panel.values.colors);
            if let Some(color) = pick.custom {
                pick.choice = Choice::Custom;
                pick.custom = Some(color);
            }
            panel.picker = (panel.picker != Some(row)).then_some(row);
            resize_panel(hwnd, panel);
            return true;
        }
        Control::Hex(row) => {
            panel.hex_input = Some((row, String::new()));
            panel.focus = Some(control);
        }
        Control::FontField => {
            panel.picker = None;
            panel.hex_input = None;
            panel.focus = Some(control);
            panel.font_menu = if panel.font_menu.is_some() {
                None
            } else {
                Some(FontMenu::new(
                    state.painter.font_names(),
                    &panel.values.font,
                ))
            };
            resize_panel(hwnd, panel);
        }
        Control::FontItem(index) => {
            if let Some(name) = panel
                .font_menu
                .as_ref()
                .and_then(|menu| menu.visible.get(index))
            {
                panel.values.font = if name == SYSTEM_FONT {
                    String::new()
                } else {
                    name.clone()
                };
                panel.font_menu = None;
                resize_panel(hwnd, panel);
                return true;
            }
        }
        Control::Picker(_) => {}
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
    false
}

fn resize_panel(hwnd: HWND, panel: &Panel) {
    resize_window(hwnd, Grid::read(hwnd), 492.0, panel.height());
    let title: Vec<_> = panel.title().encode_utf16().chain([0]).collect();
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(title.as_ptr()));
    }
}
