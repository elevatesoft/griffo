mod access;
mod clipboard;
mod contrast;
mod editing;
mod find;
mod flow;
mod ime;
mod menu;
mod motion;
mod opening;
mod paint;
mod pdf;
mod selection;
mod settings;
mod sidebar;
mod text_hit;

use std::{
    cell::RefCell,
    ffi::OsString,
    mem::size_of,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{
            COLORREF, D2DERR_RECREATE_TARGET, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
        },
        Graphics::{
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
                DWMWCP_ROUND, DwmDefWindowProc, DwmSetWindowAttribute,
            },
            Gdi::{
                BeginPaint, EndPaint, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect,
                MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
                MonitorFromRect, MonitorFromWindow, PAINTSTRUCT, ScreenToClient, UpdateWindow,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{
                Dialogs::{
                    CommDlgExtendedError, FNERR_BUFFERTOOSMALL, GetOpenFileNameW,
                    OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
                    OFN_PATHMUSTEXIST, OPENFILENAMEW,
                },
                WM_MOUSELEAVE,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
            },
            Input::{
                KeyboardAndMouse::{
                    GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE,
                    TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_ADD, VK_BACK, VK_CONTROL,
                    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F3, VK_HOME, VK_LEFT, VK_NEXT,
                    VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT,
                    VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
                },
                Touch::{
                    CloseGestureInfoHandle, GESTUREINFO, GID_ZOOM, GetGestureInfo, HGESTUREINFO,
                },
            },
            Shell::{HDROP, ShellExecuteW},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, Result, w},
};

use crate::{
    colors::Appearance,
    document::{
        OpenError, OutlineEntry, SaveError, Theme,
        flow::{FlowDoc, Format},
    },
    find::Find,
    reader::{
        margins::Mode as MarginMode,
        save::Saves,
        worker::{self, Background, Opened, Queue, Request, Response},
    },
};
use contrast::Contrast;
use paint::Painter;
use pdf::Pdf;
use settings::Panel;
use sidebar::{Hit as SideHit, Sidebar, Tab};

const CLASS: PCWSTR = w!("GriffoReader");
const ANIMATION_TIMER: usize = 1;
const TITLE_TIMER: usize = 2;
const MARGIN_TIMER: usize = 3;
const CHROME_TIMER: usize = 4;
const FOOTER_TIMER: usize = 5;
const PREFERENCES_CHANGED: u32 = WM_APP + 1;
const READER_READY: u32 = WM_APP + 2;
const ALERT: u32 = WM_APP + 5;
const DURATION: Duration = Duration::from_millis(600);

#[derive(Clone, Copy)]
struct Grid {
    width: i32,
    height: i32,
    dpi: u32,
}

impl Grid {
    fn read(hwnd: HWND) -> Self {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        Self {
            width: rect.right,
            height: rect.bottom,
            dpi: if dpi == 0 { 96 } else { dpi },
        }
    }

    fn px(self, dip: f32) -> i32 {
        (dip * self.scale()).round() as i32
    }

    fn dip(self, px: i32) -> f32 {
        px as f32 / self.scale()
    }

    fn snap(self, dip: f32) -> f32 {
        self.dip(self.px(dip))
    }

    fn scale(self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn stroke(self, dip: f32) -> f32 {
        self.dip(((dip * self.scale()) as i32).max(1))
    }

    fn button_at(self, x: i32) -> Option<i32> {
        if x >= self.width - self.px(46.0) {
            Some(HTCLOSE as i32)
        } else if x >= self.width - self.px(92.0) {
            Some(HTMAXBUTTON as i32)
        } else if x >= self.width - self.px(138.0) {
            Some(HTMINBUTTON as i32)
        } else {
            None
        }
    }

    fn button_bounds(self, index: i32) -> (f32, f32) {
        (
            self.dip(self.width - self.px((index * 46) as f32)),
            self.dip(self.width - self.px(((index - 1) * 46) as f32)),
        )
    }

    fn radius(self, center_x: f32, fraction: f32) -> f32 {
        let x = self.px(center_x);
        let y = self.px(16.0);
        let far_x = x.max(self.width - x) as f32;
        let far_y = y.max(self.height - y) as f32;
        (far_x.hypot(far_y) + 1.0) * fraction / self.scale()
    }
}

struct Reveal {
    started: Instant,
    from: f32,
    opening: bool,
}

impl Reveal {
    fn phase(&self, now: Instant) -> f32 {
        let delta =
            now.saturating_duration_since(self.started).as_secs_f32() / DURATION.as_secs_f32();
        if self.opening {
            (self.from + delta).min(1.0)
        } else {
            (self.from - delta).max(0.0)
        }
    }
}

struct Reader {
    requests: Sender<Request>,
    responses: Receiver<Response>,
    queue: Queue,
}

enum Sheet {
    Empty,
    Loading,
    Pdf(Pdf),
    Flow(FlowDoc, bool, flow::Kind),
    Unreadable(opening::Failure),
    Panel(Panel),
}

struct State {
    painter: Painter,
    reader: Option<Reader>,
    sidebar: Sidebar,
    document_token: u64,
    find: Option<find::Bar>,
    menu: Option<menu::Menu>,
    cascade: Option<opening::Cascade>,
    search_token: u64,
    selection: Option<selection::Selection>,
    drag_origin: Option<POINT>,
    margin_mode: MarginMode,
    margin_live: bool,
    values: settings::Values,
    persist: bool,
    sheet: Sheet,
    name: String,
    path: Option<PathBuf>,
    unlock: Option<OpenError>,
    saves: Saves<editing::Leave>,
    close_save: editing::CloseSave,
    editable: Option<std::result::Result<(), SaveError>>,
    restore: Option<editing::Restore>,
    alert: Option<(&'static str, String)>,
    theme: Theme,
    contrast: Option<Contrast>,
    follow_system: bool,
    reduce_motion: bool,
    owner: Option<HWND>,
    settings: Option<(HWND, Box<RefCell<State>>)>,
    border: Option<Theme>,
    reveal: Option<Reveal>,
    toggle_waiting: bool,
    active: bool,
    hover: Option<i32>,
    pressed: bool,
    show_title: bool,
    open_hover: bool,
    scroll: f32,
    scroll_max: f32,
    pinch: Option<u64>,
    sidebar_slide: motion::Slide,
    chrome_tick: Option<Instant>,
    title_alpha: f64,
    caption_alpha: [f64; 3],
    access: access::Access,
}

impl State {
    fn new() -> Result<Self> {
        Ok(Self {
            painter: Painter::new()?,
            reader: None,
            sidebar: Sidebar::default(),
            document_token: 0,
            find: None,
            menu: None,
            cascade: None,
            search_token: 0,
            selection: None,
            drag_origin: None,
            margin_mode: MarginMode::Original,
            margin_live: false,
            values: settings::Values::default(),
            persist: false,
            sheet: Sheet::Empty,
            name: String::new(),
            path: None,
            unlock: None,
            saves: Saves::default(),
            close_save: editing::CloseSave::default(),
            editable: None,
            restore: None,
            alert: None,
            theme: if system_dark() {
                Theme::Dark
            } else {
                Theme::Light
            },
            contrast: Contrast::read(),
            follow_system: true,
            reduce_motion: false,
            owner: None,
            settings: None,
            border: None,
            reveal: None,
            toggle_waiting: false,
            active: true,
            hover: None,
            pressed: false,
            show_title: false,
            open_hover: false,
            scroll: 0.0,
            scroll_max: 0.0,
            pinch: None,
            sidebar_slide: motion::Slide::default(),
            chrome_tick: None,
            title_alpha: 0.0,
            caption_alpha: [0.0; 3],
            access: access::Access::default(),
        })
    }

    fn shown(&self) -> Theme {
        self.contrast.map_or(self.theme, |colors| colors.theme())
    }

    fn center(&self) -> f32 {
        if self.sheet.has_sidebar() { 56.0 } else { 28.0 }
    }

    fn load(&mut self, hwnd: HWND, path: PathBuf) {
        self.load_with_password(hwnd, path, None);
    }

    fn load_with_password(&mut self, hwnd: HWND, path: PathBuf, password: Option<String>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let reader = self.reader.get_or_insert_with(|| {
            let (send, responses) = mpsc::channel();
            let hwnd = hwnd.0 as usize;
            let requests = worker::start(move |response| {
                if send.send(response).is_ok() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd as *mut _)),
                            READER_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            });
            Reader {
                requests,
                responses,
                queue: Queue::default(),
            }
        });
        if !reader.queue.queue_open(path, password) {
            return;
        }
        reader.queue.outline_wanted = false;
        reader.queue.check_wanted = false;
        self.sidebar = Sidebar::default();
        self.sidebar_slide = motion::Slide::default();
        self.chrome_tick = None;
        self.sheet = Sheet::Loading;
        self.name.clear();
        self.path = None;
        self.restore = None;
        self.saves = Saves::default();
        self.reveal = None;
        self.toggle_waiting = false;
        unsafe {
            let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
            let _ = KillTimer(Some(hwnd), CHROME_TIMER);
        }
        self.reset_document(hwnd);
        self.scroll = 0.0;
        self.scroll_max = 0.0;
        self.schedule_reader(Grid::read(hwnd));
        invalidate(hwnd);
    }

    fn reset_document(&mut self, hwnd: HWND) {
        self.document_token = self.document_token.wrapping_add(1);
        self.access.focus = 0;
        self.find = None;
        self.menu = None;
        self.selection = None;
        self.drag_origin = None;
        self.margin_live = false;
        self.unlock = None;
        self.editable = None;
        self.open_hover = false;
        self.pinch = None;
        unsafe {
            let _ = KillTimer(Some(hwnd), MARGIN_TIMER);
            let _ = KillTimer(Some(hwnd), FOOTER_TIMER);
        }
        self.painter.reset_document();
    }

    fn reload(&mut self, path: PathBuf) {
        if let Some(reader) = &mut self.reader {
            reader.queue.queue_open(path, None);
        }
    }

    fn schedule_reader(&mut self, grid: Grid) {
        let theme = self.shown();
        let Some(reader) = &mut self.reader else {
            return;
        };
        if reader.queue.working {
            return;
        }
        let body_grid = self.sidebar.body_grid(grid);
        let request = reader
            .queue
            .take_open()
            .or_else(|| self.saves.begin(self.document_token))
            .or_else(|| self.selection.as_ref()?.next_page().map(Request::Text))
            .or_else(|| {
                let Sheet::Pdf(pdf) = &self.sheet else {
                    return None;
                };
                if body_grid.width <= 0 || grid.height <= grid.px(32.0) {
                    return None;
                }
                reader
                    .queue
                    .background(self.document_token, |kind| match kind {
                        Background::RequiredMargins | Background::Margins => {
                            let required = matches!(kind, Background::RequiredMargins);
                            if required && self.margin_live {
                                None
                            } else {
                                pdf.next_margin(body_grid, self.scroll, required)
                                    .map(|page| Request::MeasureMargins(self.document_token, page))
                            }
                        }
                        Background::Canvas => {
                            pdf.next(body_grid, self.scroll, theme).map(Request::Render)
                        }
                        Background::Thumbnail => self
                            .sidebar
                            .next_thumbnail(
                                grid,
                                pdf.layout.len(),
                                |slot| pdf.layout.page(slot),
                                theme,
                            )
                            .map(Request::Render),
                        Background::Find => {
                            let find = self.find.as_ref()?.pdf.as_ref()?;
                            Some(Request::SearchPage(
                                find.token,
                                find.next_page()?,
                                find.query.clone(),
                            ))
                        }
                    })
            });
        if let Some(request) = request {
            reader.queue.working = reader.requests.send(request).is_ok();
            if !reader.queue.working && matches!(self.sheet, Sheet::Loading) {
                self.sheet = Sheet::Unreadable(opening::Failure::unavailable());
            }
        }
    }

    fn receive(&mut self, hwnd: HWND, response: Response) {
        let Some(reader) = &mut self.reader else {
            return;
        };
        match response {
            Response::FlowPreview(path, doc) => {
                if reader.queue.pending() {
                    return;
                }
                self.name = opening::file_name(&path);
                self.sheet = Sheet::flow(doc, &path);
                self.path = Some(path);
                if !unsafe { IsZoomed(hwnd).as_bool() } {
                    let (width, height) = self.initial_size();
                    resize_placed_window(
                        hwnd,
                        Grid::read(hwnd),
                        width,
                        height,
                        self.cascade.take(),
                    );
                }
                invalidate(hwnd);
            }
            Response::Opened(path, opened) => {
                reader.queue.working = false;
                reader.queue.opened();
                if !reader.queue.pending() {
                    let restore = self.restore.take();
                    if restore.is_some() {
                        let sidebar = std::mem::take(&mut self.sidebar);
                        if let (Ok(Opened::Pdf(_)), Sheet::Pdf(pdf)) = (&opened, &self.sheet) {
                            self.sidebar = sidebar.reopened(|index| pdf.slot_of(index));
                        } else {
                            self.sidebar_slide = motion::Slide::default();
                        }
                        self.reset_document(hwnd);
                    }
                    let preview = if let Sheet::Flow(doc, ..) = &mut self.sheet {
                        Some(std::mem::take(&mut doc.blocks))
                    } else {
                        None
                    };
                    if preview.is_some() && opened.is_err() {
                        self.sidebar = Sidebar::default();
                        self.sidebar_slide = motion::Slide::default();
                        self.scroll = 0.0;
                        self.reset_document(hwnd);
                    }
                    let extended = preview.is_some() && opened.is_ok();
                    let keep_frame =
                        extended || restore.is_some() && matches!(opened, Ok(Opened::Pdf(_)));
                    let Some(reader) = &mut self.reader else {
                        return;
                    };
                    self.name = opening::file_name(&path);
                    let grid = Grid::read(hwnd);
                    self.sheet = match opened {
                        Ok(Opened::Pdf(pages)) => {
                            reader.queue.check_wanted = true;
                            reader.queue.outline_wanted = self.sidebar.tab.is_some();
                            self.sidebar.pages.set_count(pages.len());
                            let mut pdf = Pdf::new(pages, grid, self.margin_mode);
                            if restore.is_some()
                                && let Sheet::Pdf(before) =
                                    std::mem::replace(&mut self.sheet, Sheet::Loading)
                            {
                                pdf.adopt(before);
                            }
                            Sheet::Pdf(pdf)
                        }
                        Ok(Opened::Flow(mut doc)) => {
                            let mut blocks = preview.unwrap_or_default();
                            blocks.append(&mut doc.blocks);
                            doc.blocks = blocks;
                            Sheet::flow(doc, &path)
                        }
                        Err(error @ (OpenError::Password | OpenError::WrongPassword)) => {
                            self.unlock = Some(error);
                            self.name.clear();
                            Sheet::Empty
                        }
                        Err(error) => Sheet::Unreadable(opening::Failure::new(&path, error)),
                    };
                    self.path = Some(path);
                    if extended {
                        self.painter.reset_flow();
                        self.sidebar.forget_outline();
                        let scroll = self.scroll;
                        let current = self
                            .find
                            .as_ref()
                            .and_then(|bar| bar.flow.as_ref())
                            .filter(|find| !find.hits.is_empty())
                            .map(|find| find.current);
                        self.search(hwnd);
                        if let Some(current) = current
                            && let Some(bar) = &mut self.find
                            && let Some(find) = &mut bar.flow
                        {
                            find.current = current;
                            bar.status = find.status();
                            self.scroll = scroll;
                        }
                    }
                    if let Some(restore) = restore {
                        self.restore_place(grid, restore);
                    }
                    if let Some(leave) = self.saves.after_save.take() {
                        self.leave(hwnd, leave);
                        return;
                    }
                    if !keep_frame && !unsafe { IsZoomed(hwnd).as_bool() } {
                        let (width, height) = self.initial_size();
                        resize_placed_window(hwnd, grid, width, height, self.cascade.take());
                    }
                    invalidate(hwnd);
                }
            }
            Response::Rendered(key, raster) => {
                reader.queue.working = false;
                let grid = Grid::read(hwnd);
                let body_grid = self.sidebar.body_grid(grid);
                if raster.is_err()
                    && let Sheet::Pdf(pdf) = &mut self.sheet
                {
                    pdf.unreadable.insert(key.page);
                }
                if grid.width > 0
                    && grid.height > grid.px(32.0)
                    && let Sheet::Pdf(pdf) = &mut self.sheet
                {
                    if reader.queue.thumbnail {
                        self.sidebar.complete_thumbnail(key, raster.ok());
                    } else {
                        self.scroll = pdf.resize(body_grid, self.scroll);
                        self.scroll = pdf.complete(body_grid, self.scroll, key, raster.ok());
                    }
                    invalidate(hwnd);
                }
            }
            Response::Outline(token, entries) => {
                reader.queue.working = false;
                if token == self.document_token {
                    self.sidebar.set_outline(entries);
                    if self.sidebar.tab == Some(Tab::Contents) && !self.sidebar.has_outline() {
                        self.sidebar.set_tab(Some(Tab::Pages));
                    }
                    invalidate(hwnd);
                }
            }
            Response::Editability(token, result) => {
                reader.queue.working = false;
                if token == self.document_token {
                    self.editable = Some(result);
                }
            }
            Response::SavedCopy(token, result) | Response::SavedInPlace(token, result) => {
                reader.queue.working = false;
                if token == self.document_token {
                    self.saved(hwnd, result);
                }
            }
            Response::SearchPage(token, page, hits) => {
                reader.queue.working = false;
                if let Some(bar) = &mut self.find
                    && let Some(find) = &mut bar.pdf
                    && token == find.token
                {
                    let first_hit = find.receive(token, page, hits);
                    if find.done() {
                        bar.status = find.status(&bar.pages);
                    }
                    if first_hit {
                        self.reveal_match(hwnd);
                    }
                    invalidate(hwnd);
                }
            }
            Response::Text(page, glyphs) => {
                reader.queue.working = false;
                if let Some(selection) = &mut self.selection {
                    selection.receive(page, glyphs);
                    invalidate(hwnd);
                }
            }
            Response::MeasuredMargins(token, page, bounds) => {
                reader.queue.working = false;
                if token == self.document_token
                    && let Sheet::Pdf(pdf) = &mut self.sheet
                {
                    self.scroll = pdf.record_margin(page, bounds, self.scroll, self.margin_live);
                    invalidate(hwnd);
                }
            }
        }
        self.refresh_deletable();
        let grid = Grid::read(hwnd);
        self.relayout(grid);
        self.schedule_reader(grid);
    }

    fn initial_size(&self) -> (f32, f32) {
        match &self.sheet {
            Sheet::Pdf(pdf) => (680.0, pdf.initial_height()),
            Sheet::Flow(..) => (760.0, 912.0),
            _ => (480.0, 653.0),
        }
    }

    fn open_link(&self, grid: Grid, at: POINT) -> bool {
        match &self.sheet {
            Sheet::Empty => in_open_link(grid, at),
            Sheet::Unreadable(failure) => self.painter.failure_link(failure, &self.name, grid, at),
            _ => false,
        }
    }

    fn title_left(&self, grid: Grid) -> f32 {
        paint::title_left(self.center(), self.sidebar.width(grid))
    }

    fn in_find(&self, grid: Grid, point: POINT) -> bool {
        let (left, right) = find::field(grid, self.sidebar.width(grid));
        self.find.is_some()
            && (6.0..26.0).contains(&grid.dip(point.y))
            && (left..right).contains(&grid.dip(point.x))
    }

    fn title_hit(&self, grid: Grid, at: POINT) -> bool {
        if self.owner.is_some()
            || self.find.is_some()
            || !(grid.px(4.0)..grid.px(28.0)).contains(&at.y)
        {
            return false;
        }
        let x = grid.dip(at.x);
        let left = self.title_left(grid);
        if x < left {
            return false;
        }
        let document = matches!(self.sheet, Sheet::Pdf(_) | Sheet::Flow(..));
        let right = paint::title_right(grid, document);
        let name = if self.name.is_empty() {
            "Griffo"
        } else {
            &self.name
        };
        x < right
            && x < left
                + self
                    .painter
                    .title_width(name, self.title_note(), right - left)
                + 4.0
    }

    fn toggle(&mut self, hwnd: HWND) {
        if self.contrast.is_some() {
            return;
        }
        if self.toggle_waiting {
            self.toggle_waiting = false;
        } else if self.reveal.is_none() && !self.alternate_ready(Grid::read(hwnd)) {
            self.toggle_waiting = true;
            invalidate(hwnd);
        } else {
            self.begin_toggle(hwnd);
        }
    }

    fn alternate_ready(&self, grid: Grid) -> bool {
        match &self.sheet {
            Sheet::Pdf(pdf) => pdf.theme_ready(
                self.sidebar.body_grid(grid),
                self.scroll,
                opposite(self.theme),
            ),
            _ => true,
        }
    }

    fn begin_toggle(&mut self, hwnd: HWND) {
        self.toggle_waiting = false;
        self.follow_system = false;
        let now = Instant::now();
        let previous = self.reveal.take();
        let (from, opening) = previous.map_or((0.0, true), |reveal| {
            let phase = reveal.phase(now);
            if reveal.opening && phase >= 1.0 {
                (1.0, false)
            } else if !reveal.opening && phase <= 0.0 {
                (0.0, true)
            } else {
                (phase, !reveal.opening)
            }
        });
        if !self.reduce_motion
            && animations_enabled()
            && unsafe { SetTimer(Some(hwnd), ANIMATION_TIMER, 10, None) } != 0
        {
            self.reveal = Some(Reveal {
                started: now,
                from,
                opening,
            });
        } else {
            if opening {
                self.theme = opposite(self.theme);
            }
            unsafe {
                let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
            }
        }
        invalidate(hwnd);
    }

    fn appearance(&self) -> Appearance {
        if self.follow_system {
            Appearance::System
        } else if self.theme == Theme::Dark {
            Appearance::Dark
        } else {
            Appearance::Light
        }
    }

    fn update_values(&mut self, hwnd: HWND, values: settings::Values) {
        let appearance = values.colors.appearance;
        if appearance != self.appearance() || values.colors.reduce_motion != self.reduce_motion {
            self.follow_system = appearance == Appearance::System;
            self.reduce_motion = values.colors.reduce_motion;
            self.reveal = None;
            self.toggle_waiting = false;
            self.theme = if appearance == Appearance::Dark || (self.follow_system && system_dark())
            {
                Theme::Dark
            } else {
                Theme::Light
            };
            unsafe {
                let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
            }
        }
        if self.values.font != values.font {
            self.painter.set_ui_font(&values.font);
            self.sidebar.invalidate_outline_layout();
        }
        self.change_margins(hwnd, values.margins);
        self.values = values;
        if self.reduce_motion && self.chrome_tick.is_some() {
            self.advance_chrome(hwnd, f64::INFINITY);
        }
        invalidate(hwnd);
    }

    fn paint(&mut self, hwnd: HWND, grid: Grid, maximized: bool) {
        if grid.width <= 0 || grid.height <= 0 {
            return;
        }
        self.start_chrome_motion(hwnd);
        self.relayout(grid);
        let _ = self
            .painter
            .prepare_flow(&self.sheet, self.sidebar.body_grid(grid));
        self.prepare_sidebar(grid);
        self.schedule_reader(grid);
        if self.toggle_waiting && self.alternate_ready(grid) {
            self.begin_toggle(hwnd);
        }
        let (phase, complete) = self.reveal.as_ref().map_or((0.0, true), |reveal| {
            let phase = reveal.phase(Instant::now());
            (
                phase,
                if reveal.opening {
                    phase >= 1.0
                } else {
                    phase <= 0.0
                },
            )
        });
        let scene = paint::Scene {
            sheet: &self.sheet,
            name: &self.name,
            note: self.title_note(),
            unsaved: self.unsaved(),
            commands: self.commands(),
            center: self.center(),
            active: self.active,
            hover: self.hover,
            pressed: self.pressed,
            open_hover: self.open_hover,
            maximized,
            scroll: self.scroll,
            sidebar: &self.sidebar,
            find: self.find.as_ref(),
            menu: self.menu.as_ref(),
            selection: self.selection.as_ref(),
            colors: self.values.colors,
            contrast: self.contrast,
            keyboard_focus: access::focus_rect(hwnd, self, grid),
            title_alpha: self.title_alpha,
            caption_alpha: Some(self.caption_alpha),
        };
        let eased = ease(phase);
        match self.painter.paint(hwnd, grid, scene, self.shown(), eased) {
            Ok(max) => {
                self.scroll_max = max;
                self.scroll = self.scroll.min(max);
            }
            Err(error) if error.code() == D2DERR_RECREATE_TARGET => {
                self.painter.reset_target();
                invalidate(hwnd);
                return;
            }
            Err(_) => return,
        }
        if complete {
            if phase >= 1.0 {
                self.theme = opposite(self.theme);
            }
            if self.border != Some(self.shown()) {
                set_border(hwnd, self.shown(), self.contrast);
                self.border = Some(self.shown());
            }
            if self.reveal.take().is_some() {
                unsafe {
                    let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
                }
            }
        }
    }

    #[cfg(test)]
    fn print(&self, dc: HDC, grid: Grid, maximized: bool) -> Result<()> {
        if grid.width <= 0 || grid.height <= 0 {
            return Ok(());
        }
        let scene = paint::Scene {
            sheet: &self.sheet,
            name: &self.name,
            note: self.title_note(),
            unsaved: self.unsaved(),
            commands: self.commands(),
            center: self.center(),
            active: self.active,
            hover: self.hover,
            pressed: self.pressed,
            open_hover: self.open_hover,
            maximized,
            scroll: self.scroll,
            sidebar: &self.sidebar,
            find: self.find.as_ref(),
            menu: self.menu.as_ref(),
            selection: self.selection.as_ref(),
            colors: self.values.colors,
            contrast: self.contrast,
            keyboard_focus: None,
            title_alpha: f64::from(u8::from(
                self.show_title || self.menu.as_ref().is_some_and(menu::Menu::commands),
            )),
            caption_alpha: None,
        };
        let phase = self
            .reveal
            .as_ref()
            .map_or(0.0, |reveal| reveal.phase(Instant::now()));
        self.painter
            .print(dc, grid, scene, self.shown(), ease(phase))
    }

    fn scroll_by(&mut self, hwnd: HWND, amount: f32) {
        self.scroll = (self.scroll + amount).clamp(0.0, self.scroll_max);
        self.show_title = true;
        self.start_chrome_motion(hwnd);
        unsafe {
            SetTimer(Some(hwnd), TITLE_TIMER, 1500, None);
        }
        invalidate(hwnd);
    }

    fn zoom(&mut self, hwnd: HWND, factor: Option<f64>, at: Option<POINT>) {
        let grid = Grid::read(hwnd);
        let body = self.sidebar.body_grid(grid);
        let width = body.dip(body.width);
        let height = (body.dip(body.height) - 32.0).max(0.0);
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let (x, y) = at.map_or((width * 0.5, height * 0.5), |point| {
            (
                (grid.dip(point.x) - self.sidebar.width(grid)).clamp(0.0, width),
                (grid.dip(point.y) - 32.0).clamp(0.0, height),
            )
        });
        if let Sheet::Pdf(pdf) = &mut self.sheet {
            self.scroll = pdf.change_zoom(body, self.scroll, factor, x, y);
            self.relayout(grid);
            self.schedule_reader(grid);
            invalidate(hwnd);
        }
    }

    fn relayout(&mut self, grid: Grid) {
        let grid = self.sidebar.body_grid(grid);
        if let Sheet::Pdf(pdf) = &mut self.sheet
            && grid.width > 0
        {
            self.scroll = pdf.resize(grid, self.scroll);
            self.scroll_max = (pdf.layout.height as f32
                - grid.dip(grid.height - grid.px(32.0)).max(0.0))
            .max(0.0);
            self.scroll = self.scroll.min(self.scroll_max);
        }
    }

    fn change_margins(&mut self, hwnd: HWND, mode: MarginMode) {
        if self.margin_mode == mode {
            return;
        }
        self.margin_mode = mode;
        let grid = Grid::read(hwnd);
        if let Sheet::Pdf(pdf) = &mut self.sheet {
            let body = self.sidebar.body_grid(grid);
            self.scroll = pdf.change_margins(mode, body, self.scroll);
            self.relayout(grid);
            self.schedule_reader(grid);
        }
        invalidate(hwnd);
    }

    fn pdf_count(&self) -> usize {
        if let Sheet::Pdf(pdf) = &self.sheet {
            pdf.layout.len()
        } else {
            0
        }
    }

    fn prepare_sidebar(&mut self, grid: Grid) {
        if self.sidebar.tab.is_none() {
            return;
        }
        match &self.sheet {
            Sheet::Pdf(pdf) => {
                let slot = pdf
                    .layout
                    .anchor(f64::from(self.scroll))
                    .map_or(0, |(slot, _)| slot);
                self.sidebar.follow_page(slot, grid, pdf.layout.len());
                self.painter
                    .prepare_outline(&mut self.sidebar, grid, slot, true, |index| {
                        pdf.slot_of(index)
                    });
            }
            Sheet::Flow(..) => {
                let Some(flow) = self.painter.flow() else {
                    return;
                };
                if !self.sidebar.outline_known() {
                    let mut entries: Vec<_> = if flow.code {
                        flow.names.iter().map(|(entry, _)| entry.clone()).collect()
                    } else if flow.kind == flow::Kind::Book {
                        flow.book_contents().cloned().collect()
                    } else {
                        flow.paragraphs
                            .iter()
                            .enumerate()
                            .filter_map(|(index, paragraph)| {
                                Some(OutlineEntry {
                                    page: Some(index),
                                    title: String::from_utf16_lossy(&paragraph.text),
                                    depth: usize::from(paragraph.heading?.saturating_sub(1)),
                                })
                            })
                            .collect()
                    };
                    if !flow.code {
                        flow::nest_outline(&mut entries);
                    }
                    self.sidebar.set_outline(entries);
                }
                let slot = if flow.code {
                    flow.names
                        .partition_point(|(_, y)| *y <= self.scroll + 0.01)
                        .saturating_sub(1)
                } else if flow.kind == flow::Kind::Book {
                    flow.book_position(self.scroll)
                } else {
                    flow.paragraphs
                        .partition_point(|paragraph| paragraph.y <= self.scroll)
                        .saturating_sub(1)
                };
                self.painter
                    .prepare_outline(&mut self.sidebar, grid, slot, false, Some);
            }
            _ => {}
        }
    }

    fn toggle_sidebar(&mut self, hwnd: HWND) {
        if !self.sheet.has_sidebar() {
            return;
        }
        let grid = Grid::read(hwnd);
        let pdf = self.pdf_count() > 0;
        let tab = if self.sidebar_slide.open() {
            None
        } else if pdf {
            if !self.sidebar.outline_known()
                && let Some(reader) = &mut self.reader
            {
                reader.queue.outline_wanted = true;
            }
            Some(self.sidebar.remembered.unwrap_or(Tab::Pages))
        } else {
            Some(Tab::Contents)
        };
        if self.sidebar.tab.is_none() {
            self.sidebar.moving_width = Some(0.0);
            self.sidebar.set_tab(tab);
        } else if tab.is_none() {
            self.sidebar.set_hover(None);
            self.sidebar.focused = false;
        }
        self.sidebar_slide.aim(hwnd, grid, tab.is_some());
        self.start_chrome_motion(hwnd);
        if tab == Some(Tab::Pages) {
            self.sidebar.show_page(Grid::read(hwnd), self.pdf_count());
        }
        invalidate(hwnd);
    }

    fn start_chrome_motion(&mut self, hwnd: HWND) {
        if self.chrome_tick.is_some()
            || !(self.sidebar_slide.moving()
                || self.sidebar.hover_moving()
                || self.sidebar.footer.moving()
                || self.title_alpha != self.title_goal()
                || self.caption_alpha != self.caption_goals())
        {
            return;
        }
        if self.reduce_motion
            || !animations_enabled()
            || unsafe { SetTimer(Some(hwnd), CHROME_TIMER, 10, None) } == 0
        {
            self.advance_chrome(hwnd, f64::INFINITY);
        } else {
            self.chrome_tick = Some(Instant::now());
        }
    }

    fn title_goal(&self) -> f64 {
        f64::from(u8::from(
            self.show_title
                || self.saves.busy()
                || self.menu.as_ref().is_some_and(menu::Menu::commands)
                || self.access.focus == access::FILE,
        ))
    }

    fn caption_goals(&self) -> [f64; 3] {
        [HTCLOSE, HTMAXBUTTON, HTMINBUTTON]
            .map(|code| f64::from(u8::from(self.active && self.hover == Some(code as i32))))
    }

    fn advance_chrome(&mut self, hwnd: HWND, seconds: f64) {
        let (width, sliding) = self.sidebar_slide.step(hwnd, Grid::read(hwnd), seconds);
        self.sidebar.moving_width = sliding.then_some(width);
        if !sliding && !self.sidebar_slide.open() && self.sidebar.tab.is_some() {
            self.sidebar.set_tab(None);
        }
        let fading = self.sidebar.advance_hover(seconds);
        let rising = self.sidebar.footer.advance(seconds);
        if rising || self.sidebar.footer_height() > 0.0 {
            let count = self.pdf_count();
            self.sidebar.scroll_pages(0.0, Grid::read(hwnd), count);
        }
        let fade = seconds / 0.1;
        use crate::reader::motion::toward;
        let title_goal = self.title_goal();
        self.title_alpha = toward(self.title_alpha, title_goal, fade);
        let caption_goals = self.caption_goals();
        for (alpha, goal) in self.caption_alpha.iter_mut().zip(caption_goals) {
            *alpha = toward(
                *alpha,
                goal,
                if self.pressed { f64::INFINITY } else { fade },
            );
        }
        if !sliding
            && !fading
            && !rising
            && self.caption_alpha == caption_goals
            && self.title_alpha == title_goal
        {
            self.chrome_tick = None;
            unsafe {
                let _ = KillTimer(Some(hwnd), CHROME_TIMER);
            }
        }
        invalidate(hwnd);
    }

    fn sidebar_hit(&self, grid: Grid, point: POINT) -> Option<SideHit> {
        if !self.sidebar_slide.open() {
            return None;
        }
        let count = self.pdf_count();
        self.sidebar.hit(
            grid,
            (grid.dip(point.x), grid.dip(point.y)),
            count,
            count > 0,
        )
    }

    fn icon_center(&self, grid: Grid, slot: usize, page: crate::document::Page) -> (f32, f32) {
        let number = self
            .painter
            .number_width(slot, self.sidebar.pages.current == slot);
        self.sidebar.icon_center(grid, slot, page, number)
    }

    fn over_icon(&self, grid: Grid, at: (f32, f32)) -> Option<usize> {
        let Sheet::Pdf(pdf) = &self.sheet else {
            return None;
        };
        let count = pdf.layout.len();
        let slot = self.sidebar.page_area(grid, at, count)?;
        self.sidebar.delete_label(slot, count)?;
        let (x, y) = self.icon_center(grid, slot, pdf.layout.page(slot));
        let at = self.sidebar.inside(grid, at);
        ((at.0 - x).abs() <= 12.0 && (at.1 - y).abs() <= 12.0).then_some(slot)
    }

    fn point_sidebar(&mut self, grid: Grid, point: POINT) -> Option<SideHit> {
        let at = (grid.dip(point.x), grid.dip(point.y));
        if !self.sidebar.moved(at) || !self.sidebar_slide.open() {
            return None;
        }
        let over = self.over_icon(grid, at);
        if let Some((slot, inside)) = &mut self.sidebar.pressed {
            *inside = slot.is_some() && *slot == over;
            return self.sidebar.hover;
        }
        self.sidebar.over = over.is_some();
        self.sidebar
            .page_area(grid, at, self.pdf_count())
            .map(SideHit::Page)
            .or_else(|| self.sidebar_hit(grid, point))
    }

    fn press_icon(&mut self, grid: Grid, point: POINT) -> bool {
        if !self.sidebar_slide.open() || self.pdf_count() == 0 {
            return false;
        }
        let at = (grid.dip(point.x), grid.dip(point.y));
        let quiet = self
            .sidebar
            .quiet
            .filter(|_| self.sidebar.pointer == Some(at));
        let again = quiet.is_some_and(|since| {
            since.elapsed().as_millis() < u128::from(unsafe { GetDoubleClickTime() })
        });
        let slot = self.over_icon(grid, at).filter(|_| quiet.is_none());
        if slot.is_some() || again {
            self.sidebar.pressed = Some((slot, slot.is_some()));
            self.sidebar.focused = true;
        }
        slot.is_some() || again
    }

    fn leave_sidebar(&mut self) {
        self.sidebar.focused = false;
        self.sidebar.pages.selected.clear();
    }

    fn follow_sidebar(&mut self, hwnd: HWND, hit: SideHit) {
        self.sidebar.focused = true;
        match hit {
            SideHit::Tab(tab) => {
                self.sidebar.set_tab(Some(tab));
                if tab == Tab::Pages {
                    self.sidebar.show_page(Grid::read(hwnd), self.pdf_count());
                }
            }
            SideHit::Page(slot) => {
                if ctrl() {
                    self.sidebar.pages.toggle(slot);
                } else {
                    let extend = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
                        && !self.sidebar.pages.selected.is_empty();
                    self.sidebar.pages.select(slot, extend);
                    if !extend {
                        self.jump_to(hwnd, slot);
                    }
                }
            }
            SideHit::Undo => self.undo_deletion(hwnd),
            SideHit::Outline(index) => {
                if let Some(slot) = self.sidebar.rows.get(index).and_then(|row| row.slot) {
                    self.jump_to(hwnd, slot);
                }
            }
        }
        invalidate(hwnd);
    }

    fn jump_to(&mut self, hwnd: HWND, slot: usize) {
        let target = match &self.sheet {
            Sheet::Pdf(pdf) if slot < pdf.layout.len() => pdf.layout.frame(slot).y as f32,
            Sheet::Flow(..) => {
                let Some(flow) = self.painter.flow() else {
                    return;
                };
                if flow.code {
                    let Some((_, y)) = flow.names.get(slot) else {
                        return;
                    };
                    *y
                } else {
                    let Some(paragraph) = flow.paragraphs.get(slot) else {
                        return;
                    };
                    paragraph.y
                        + if flow.kind == flow::Kind::Book {
                            0.0
                        } else {
                            flow.padding()
                        }
                }
            }
            _ => return,
        };
        self.scroll_by(hwnd, target - self.scroll);
    }

    fn open_find(&mut self, hwnd: HWND) {
        if !matches!(self.sheet, Sheet::Pdf(_) | Sheet::Flow(..)) {
            return;
        }
        let bar = self.find.get_or_insert_with(find::Bar::default);
        bar.focused = true;
        bar.select_all();
        self.sidebar.focused = false;
        invalidate(hwnd);
    }

    fn blur_find(&mut self, hwnd: HWND) {
        let had_focus = self.find.as_ref().is_some_and(|bar| bar.focused);
        if find::blur(&mut self.find) {
            self.show_title = true;
            self.start_chrome_motion(hwnd);
            unsafe { SetTimer(Some(hwnd), TITLE_TIMER, 1500, None) };
        }
        if had_focus {
            invalidate(hwnd);
        }
    }

    fn search(&mut self, hwnd: HWND) {
        let Some(bar) = &mut self.find else { return };
        let grid = Grid::read(hwnd);
        self.search_token = self.search_token.wrapping_add(1);
        match &self.sheet {
            Sheet::Pdf(pdf) => {
                if bar.pages.is_empty() {
                    bar.pages = (0..pdf.layout.len())
                        .map(|slot| pdf.layout.page(slot).index)
                        .collect();
                }
                let slot = pdf
                    .layout
                    .anchor(f64::from(self.scroll))
                    .map_or(0, |(slot, _)| slot);
                let find = Find::new(
                    self.search_token,
                    String::from_utf16_lossy(&bar.query),
                    &bar.pages,
                    slot,
                );
                bar.status = if find.done() {
                    String::new()
                } else {
                    "Searching".into()
                };
                bar.pdf = Some(find);
            }
            Sheet::Flow(..) => {
                let _ = self
                    .painter
                    .prepare_flow(&self.sheet, self.sidebar.body_grid(grid));
                if let Some(flow) = self.painter.flow() {
                    let top = (self.scroll - flow.padding()).max(0.0);
                    let from = flow.paragraph_at(0.0, top).unwrap_or_default();
                    bar.search_flow(flow, from);
                    self.reveal_match(hwnd);
                }
            }
            _ => {}
        }
        self.schedule_reader(grid);
        invalidate(hwnd);
    }

    fn step_find(&mut self, hwnd: HWND, forward: bool) {
        let Some(bar) = &mut self.find else {
            self.open_find(hwnd);
            return;
        };
        if let Some(find) = &mut bar.pdf {
            find.step(forward, &bar.pages);
            if find.done() {
                bar.status = find.status(&bar.pages);
            }
        }
        if let Some(flow) = &mut bar.flow {
            flow.step(forward);
            bar.status = flow.status();
        }
        self.reveal_match(hwnd);
        invalidate(hwnd);
    }

    fn reveal_match(&mut self, hwnd: HWND) {
        let Some(bar) = self.find.as_ref() else {
            return;
        };
        let bounds = match &self.sheet {
            Sheet::Pdf(pdf) => (|| {
                let find = bar.pdf.as_ref()?;
                let (page, _) = find.current?;
                let slot = bar.pages.iter().position(|&index| index == page)?;
                let bounds = find.current_hit()?.rects.first()?;
                Some((
                    pdf.layout.source_y(slot, bounds.y) as f32,
                    pdf.layout.source_y(slot, bounds.y + bounds.height) as f32,
                ))
            })(),
            Sheet::Flow(..) => (|| {
                let find = bar.flow.as_ref()?;
                let hit = find.hits.get(find.current)?;
                let flow = self.painter.flow()?;
                let paragraph = flow.paragraphs.get(hit.paragraph)?;
                let marks = paragraph.rects(hit.start..hit.end, 0.0, paragraph.y + flow.padding());
                let mark = marks.first()?;
                Some((mark.top, mark.top + mark.height))
            })(),
            _ => None,
        };
        if let Some((top, bottom)) = bounds {
            let grid = Grid::read(hwnd);
            let height = grid.dip(grid.height) - 32.0;
            if top < self.scroll || bottom > self.scroll + height {
                self.scroll_by(hwnd, top - height * 0.33 - self.scroll);
            }
        }
    }

    fn find_key(&mut self, hwnd: HWND, key: u16) -> bool {
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
        if key == VK_F3.0 {
            self.step_find(hwnd, !shift);
            return true;
        }
        if key == u16::from(b'F') && ctrl() {
            self.open_find(hwnd);
            return true;
        }
        let Some(bar) = &mut self.find else {
            return false;
        };
        match key {
            key if key == VK_ESCAPE.0 => self.find = None,
            key if key == VK_RETURN.0 => self.step_find(hwnd, !shift),
            _ if !bar.focused => return false,
            key if key == VK_BACK.0 || key == VK_DELETE.0 => {
                bar.delete(key == VK_DELETE.0);
                self.search(hwnd);
            }
            key if key == VK_LEFT.0 || key == VK_RIGHT.0 => {
                bar.move_caret(key == VK_RIGHT.0, shift)
            }
            key if key == VK_HOME.0 || key == VK_END.0 => {
                bar.set_caret(if key == VK_HOME.0 { 0 } else { bar.query.len() }, shift);
            }
            key if key == u16::from(b'A') && ctrl() => bar.select_all(),
            key if key == u16::from(b'V') && ctrl() => {
                if let Some(text) = clipboard::read(hwnd, 4096) {
                    bar.replace(text);
                    self.search(hwnd);
                }
            }
            key if key == u16::from(b'C') && ctrl() => {
                clipboard::write(hwnd, &bar.query[bar.selection()]);
            }
            _ => return false,
        }
        invalidate(hwnd);
        true
    }

    fn document_point(&self, grid: Grid, point: POINT, dragging: bool) -> Option<selection::Point> {
        let left = self.sidebar.width(grid);
        if !dragging && (grid.dip(point.y) < 32.0 || grid.dip(point.x) < left) {
            return None;
        }
        let x = (grid.dip(point.x) - left).clamp(0.0, grid.dip(grid.width) - left);
        let y = grid
            .dip(point.y)
            .clamp(32.0, grid.dip(grid.height).max(32.0))
            - 32.0
            + self.scroll;
        match &self.sheet {
            Sheet::Pdf(pdf) => {
                let slot = if dragging {
                    pdf.layout.anchor(f64::from(y)).map(|(slot, _)| slot)
                } else {
                    pdf.layout.page_at(f64::from(y))
                }?;
                let x = x - pdf.horizontal_offset(self.sidebar.body_grid(grid));
                if !dragging && !(0.0..pdf.layout.width as f32).contains(&x) {
                    return None;
                }
                Some(selection::Point::Pdf(
                    pdf.layout.page(slot).index,
                    pdf.layout.page_point(
                        slot,
                        (f64::from(x).clamp(0.0, pdf.layout.width), f64::from(y)),
                    ),
                ))
            }
            Sheet::Flow(..) => {
                let flow = self.painter.flow()?;
                let y = y - flow.padding();
                let x = x - flow.margin(self.sidebar.body_grid(grid));
                let index = flow.paragraph_at(x, y)?;
                let paragraph = flow.paragraphs.get(index)?;
                let offset = paragraph.position(x - paragraph.x, y - paragraph.y)?;
                Some(selection::Point::Flow(index, offset))
            }
            _ => None,
        }
    }

    fn flow_destination(&self, grid: Grid, point: POINT) -> Option<usize> {
        let flow = self.painter.flow()?;
        if flow.kind != flow::Kind::Book {
            return None;
        }
        let body = self.sidebar.body_grid(grid);
        let x = grid.dip(point.x) - self.sidebar.width(grid) - flow.margin(body);
        let y = grid.dip(point.y) + self.scroll - 32.0 - flow.padding();
        let at = flow.paragraph_at(x, y)?;
        flow.destination(flow.paragraphs.get(at)?.link(x, y)?)
    }

    fn drag_document(&mut self, hwnd: HWND, grid: Grid, point: POINT) {
        if self.drag_origin.is_some_and(|start| {
            (point.x - start.x).abs().max((point.y - start.y).abs()) >= grid.px(2.0)
        }) && let Some(point) = self.document_point(grid, point, true)
            && let Some(selection) = &mut self.selection
        {
            selection.extend(point);
            self.schedule_reader(grid);
            invalidate(hwnd);
        }
    }
}

impl Sheet {
    fn flow(doc: FlowDoc, path: &Path) -> Self {
        let headings = flow::has_outline(&doc.blocks);
        let kind = match Format::for_path(path) {
            Some(Format::Markdown) => flow::Kind::Markdown,
            Some(Format::Html | Format::Epub | Format::Odt) => flow::Kind::Book,
            _ => flow::Kind::Text,
        };
        Self::Flow(doc, headings, kind)
    }

    fn has_sidebar(&self) -> bool {
        match self {
            Self::Pdf(_) => true,
            Self::Flow(_, headings, _) => *headings,
            _ => false,
        }
    }
}

pub(crate) fn run() {
    if let Err(error) = run_window() {
        let detail: Vec<u16> = format!("Griffo could not start.\n\n{error}\0")
            .encode_utf16()
            .collect();
        unsafe {
            MessageBoxW(None, PCWSTR(detail.as_ptr()), w!("Griffo"), MB_ICONERROR);
        }
    }
}

fn run_window() -> Result<()> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let cascade = opening::Cascade::from_args(&args);
    unsafe {
        let state = Box::new(RefCell::new(State::new()?));
        let hwnd = create_window(&state)?;
        {
            let mut state = state.borrow_mut();
            state.persist = true;
            state.cascade = cascade;
            state.update_values(hwnd, settings::Values::read_registry());
        }
        if let Some(step) = cascade
            && monitor_work_rect(MonitorFromPoint(step.anchor, MONITOR_DEFAULTTONULL)).is_some()
        {
            let _ = SetWindowPos(
                hwnd,
                None,
                step.anchor.x,
                step.anchor.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        let grid = Grid::read(hwnd);
        if let Some(path) = opening::first_in_batch(hwnd, crate::arguments::files(args)) {
            state.borrow_mut().load(hwnd, path);
        }
        let (width, height) = state.borrow().initial_size();
        resize_placed_window(hwnd, grid, width, height, cascade);
        let (theme, contrast) = (state.borrow().shown(), state.borrow().contrast);
        set_border(hwnd, theme, contrast);
        state.borrow_mut().border = Some(theme);
        let _ = ShowWindow(
            hwnd,
            if cascade.is_some() {
                SW_SHOWNOACTIVATE
            } else {
                SW_SHOW
            },
        );
        invalidate(hwnd);
        let _ = UpdateWindow(hwnd);
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => {
                    let error = windows::core::Error::from_thread();
                    let _ = DestroyWindow(hwnd);
                    return Err(error);
                }
                0 => break,
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        Ok(())
    }
}

fn create_window(state: &RefCell<State>) -> Result<HWND> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        if RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), PCWSTR(1usize as *const u16))?,
            lpszClassName: CLASS,
            ..Default::default()
        }) == 0
        {
            return Err(windows::core::Error::from_thread());
        }
        create_hwnd(state, None)
    }
}

fn create_hwnd(state: &RefCell<State>, owner: Option<HWND>) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let hwnd = CreateWindowExW(
            if owner.is_none() {
                WS_EX_ACCEPTFILES
            } else {
                WINDOW_EX_STYLE::default()
            },
            CLASS,
            if owner.is_some() {
                w!("Settings")
            } else {
                w!("Griffo")
            },
            if owner.is_some() {
                WS_CAPTION | WS_SYSMENU
            } else {
                WS_OVERLAPPEDWINDOW
            },
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            480,
            653,
            owner,
            None,
            Some(instance),
            Some(std::ptr::from_ref(state).cast()),
        )?;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&DWMWCP_ROUND).cast(),
            size_of::<i32>() as u32,
        );
        Ok(hwnd)
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        } else if msg == WM_NCDESTROY {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<State>;
            if let Some(state) = ptr.as_ref()
                && let Ok(state) = state.try_borrow()
            {
                state.access.close();
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<State>;
        if let Some(state) = ptr.as_ref() {
            let result = dispatch(hwnd, msg, wp, lp, state);
            if matches!(
                msg,
                WM_SIZE
                    | WM_MOVE
                    | WM_ACTIVATE
                    | WM_SETFOCUS
                    | WM_KILLFOCUS
                    | WM_KEYDOWN
                    | WM_LBUTTONUP
                    | WM_MOUSEWHEEL
                    | WM_PAINT
                    | READER_READY
                    | WM_TIMER
                    | access::FOCUS
                    | access::INVOKE
                    | access::TYPE
                    | WM_CHAR
                    | WM_IME_COMPOSITION
            ) {
                access::refresh(hwnd, state);
            }
            if let Some(result) = result {
                return result;
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn dispatch(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    state: &RefCell<State>,
) -> Option<LRESULT> {
    if msg == WM_GETOBJECT {
        return access::answer(hwnd, wp, lp, state);
    }
    if msg == access::FOCUS {
        if let Ok(mut state) = state.try_borrow_mut() {
            focus_control(hwnd, &mut state, wp.0 as i32);
        }
        return Some(LRESULT(0));
    }
    if msg == access::TYPE {
        if let Ok(mut state) = state.try_borrow_mut() {
            access::type_text(hwnd, &mut state);
        }
        return Some(LRESULT(0));
    }
    if msg == access::INVOKE {
        invoke_control(hwnd, state, wp.0 as i32);
        return Some(LRESULT(0));
    }
    if state.try_borrow().is_ok_and(|state| state.owner.is_some())
        && let Some(result) = settings::input(hwnd, msg, wp, lp, state)
    {
        return Some(result);
    }
    if let Some(result) = menu::input(hwnd, msg, wp, lp, state) {
        return Some(result);
    }
    if msg == WM_KEYDOWN
        && wp.0 == VK_TAB.0 as usize
        && let Ok(mut state) = state.try_borrow_mut()
        && state.owner.is_none()
    {
        let backwards = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
        let target = access::tab(hwnd, &state, backwards);
        focus_control(hwnd, &mut state, target);
        return Some(LRESULT(0));
    }
    if msg == WM_KEYDOWN
        && matches!(wp.0 as u16, key if key == VK_RETURN.0 || key == VK_SPACE.0)
        && let Ok(state_ref) = state.try_borrow()
        && (matches!(
            state_ref.access.focus,
            access::FILE
                | access::SIDEBAR
                | access::THEME
                | access::OPEN
                | access::EXPLAIN
                | access::MINIMIZE
                | access::MAXIMIZE
                | access::CLOSE
                | access::PAGES
                | access::CONTENTS
        ) || access::sidebar_hit(state_ref.access.focus, &state_ref).is_some())
    {
        let id = state_ref.access.focus;
        drop(state_ref);
        invoke_control(hwnd, state, id);
        return Some(LRESULT(0));
    }
    if msg == WM_KEYDOWN
        && let Ok(mut state) = state.try_borrow_mut()
        && state.owner.is_none()
        && state.find_key(hwnd, wp.0 as u16)
    {
        return Some(LRESULT(0));
    }
    match msg {
        WM_IME_SETCONTEXT
            if state
                .try_borrow()
                .is_ok_and(|state| state.find.as_ref().is_some_and(|bar| bar.focused)) =>
        unsafe {
            return Some(DefWindowProcW(
                hwnd,
                msg,
                wp,
                LPARAM(lp.0 & !(0x80000000u32 as isize)),
            ));
        },
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => {
            let Ok(mut state) = state.try_borrow_mut() else {
                return None;
            };
            let grid = Grid::read(hwnd);
            let Some(bar) = state.find.as_ref().filter(|bar| bar.focused) else {
                return None;
            };
            let field = find::field(grid, state.sidebar.width(grid));
            let x = grid.px(state.painter.find_ime_x(bar, field));
            let bar = state.find.as_mut().unwrap();
            if msg == WM_IME_COMPOSITION {
                if ime::update(hwnd, lp, bar) {
                    state.search(hwnd);
                }
            } else {
                bar.composing.clear();
            }
            if msg != WM_IME_ENDCOMPOSITION {
                ime::position(
                    hwnd,
                    POINT {
                        x,
                        y: grid.px(30.0),
                    },
                );
            }
            invalidate(hwnd);
        }
        WM_KEYDOWN if wp.0 == b'C' as usize && ctrl() => {
            if let Ok(state) = state.try_borrow()
                && let Some(selection) = &state.selection
                && let Some(text) = selection.payload(state.painter.flow())
            {
                clipboard::write(hwnd, &text);
            }
        }
        WM_CHAR if wp.0 >= 32 && wp.0 != 127 => {
            if let Ok(mut state) = state.try_borrow_mut()
                && let Some(bar) = &mut state.find
                && bar.focused
            {
                bar.replace([wp.0 as u16]);
                state.search(hwnd);
                return Some(LRESULT(0));
            }
            return None;
        }
        WM_NCCALCSIZE if wp.0 != 0 => unsafe {
            let proposed = &mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
            if IsZoomed(hwnd).as_bool()
                && let Some(work) =
                    monitor_work_rect(MonitorFromRect(proposed, MONITOR_DEFAULTTONEAREST))
            {
                proposed.left = proposed.left.max(work.left);
                proposed.top = proposed.top.max(work.top);
                proposed.right = proposed.right.min(work.right);
                proposed.bottom = proposed.bottom.min(work.bottom);
            }
        },
        WM_NCHITTEST => {
            let grid = Grid::read(hwnd);
            let mut point = coords(lp);
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            if state.try_borrow().is_ok_and(|state| state.owner.is_some()) {
                let code = if point.y < grid.px(32.0) && point.x >= grid.width - grid.px(46.0) {
                    HTCLOSE
                } else if point.y < grid.px(32.0) && point.x < grid.width - grid.px(145.0) {
                    HTCAPTION
                } else {
                    HTCLIENT
                };
                return Some(LRESULT(code as isize));
            }
            if state
                .try_borrow()
                .is_ok_and(|state| state.in_find(grid, point) || state.title_hit(grid, point))
            {
                return Some(LRESULT(HTCLIENT as isize));
            }
            let center = state.try_borrow().map_or(28.0, |state| state.center());
            return Some(LRESULT(hit_test(hwnd, grid, point, center) as isize));
        }
        WM_NCMOUSEMOVE | WM_MOUSEMOVE => {
            if let Ok(mut state) = state.try_borrow_mut() {
                let hover = (msg == WM_NCMOUSEMOVE).then_some(wp.0 as i32);
                state.hover = hover;
                state.show_title = true;
                let grid = Grid::read(hwnd);
                if let Sheet::Panel(panel) = &state.sheet {
                    let point = coords(lp);
                    let hover = (msg == WM_MOUSEMOVE)
                        .then(|| {
                            let words = state.painter.choice_words(panel);
                            panel.hit(
                                grid.dip(point.x),
                                grid.dip(point.y),
                                grid.dip(grid.width),
                                &words,
                            )
                        })
                        .flatten();
                    if let Sheet::Panel(panel) = &mut state.sheet {
                        panel.hover = hover;
                    }
                }
                state.open_hover = msg == WM_MOUSEMOVE && state.open_link(grid, coords(lp));
                let side_hover = if msg == WM_MOUSEMOVE {
                    state.drag_document(hwnd, grid, coords(lp));
                    state.point_sidebar(grid, coords(lp))
                } else {
                    None
                };
                state.sidebar.set_hover(side_hover);
                state.start_chrome_motion(hwnd);
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: if hover.is_some() {
                        TME_LEAVE | TME_NONCLIENT
                    } else {
                        TME_LEAVE
                    },
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut track);
                    SetTimer(Some(hwnd), TITLE_TIMER, 1500, None);
                }
                invalidate(hwnd);
            }
            return None;
        }
        WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.hover = None;
                state.open_hover = false;
                if state.menu.is_none() {
                    state.sidebar.set_hover(None);
                    state.sidebar.over = false;
                }
                state.start_chrome_motion(hwnd);
                if let Sheet::Panel(panel) = &mut state.sheet {
                    panel.hover = None;
                    panel.pressed = None;
                }
                invalidate(hwnd);
            }
            if msg == WM_NCMOUSELEAVE {
                let mut result = LRESULT(0);
                if unsafe { DwmDefWindowProc(hwnd, msg, wp, lp, &mut result).as_bool() } {
                    return Some(result);
                }
            }
            return None;
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONUP => {
            if let Ok(mut state) = state.try_borrow_mut() {
                if msg == WM_NCLBUTTONDOWN {
                    state.blur_find(hwnd);
                }
                state.pressed = msg == WM_NCLBUTTONDOWN && wp.0 == HTCLOSE as usize;
                invalidate(hwnd);
            }
            return None;
        }
        WM_ACTIVATE => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.active = (wp.0 as u16) != WA_INACTIVE as u16;
                state.pressed = false;
                invalidate(hwnd);
            }
            return None;
        }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            if let Ok(mut state) = state.try_borrow_mut() {
                if state.follow_system {
                    state.theme = if system_dark() {
                        Theme::Dark
                    } else {
                        Theme::Light
                    };
                }
                let contrast = Contrast::read();
                if state.contrast != contrast {
                    state.contrast = contrast;
                    state.reveal = None;
                    state.toggle_waiting = false;
                    state.border = None;
                    state.painter.reset_target();
                }
                invalidate(hwnd);
            }
            return None;
        }
        WM_DPICHANGED => unsafe {
            let rect = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            invalidate(hwnd);
        },
        WM_EXITSIZEMOVE => {
            invalidate(hwnd);
            return None;
        }
        WM_SIZE => {
            invalidate(hwnd);
            return None;
        }
        WM_LBUTTONDOWN => {
            if let Ok(mut state) = state.try_borrow_mut() {
                let grid = Grid::read(hwnd);
                let point = coords(lp);
                if state.press_icon(grid, point) {
                    unsafe {
                        SetCapture(hwnd);
                    }
                    invalidate(hwnd);
                } else if let Some(position) = state.document_point(grid, point, false) {
                    let mut selection = selection::Selection::new(position);
                    if let Sheet::Pdf(pdf) = &state.sheet {
                        selection.deleted = pdf.deleted();
                    }
                    state.selection = Some(selection);
                    state.drag_origin = Some(point);
                    unsafe {
                        SetCapture(hwnd);
                    }
                    invalidate(hwnd);
                }
            }
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.drag_origin = None;
                state.sidebar.pressed = None;
            }
            return None;
        }
        WM_LBUTTONUP => {
            let point = coords(lp);
            let grid = Grid::read(hwnd);
            let mut open = false;
            let mut popup = false;
            let mut failure_action = None;
            if let Ok(mut state) = state.try_borrow_mut() {
                let in_find = state.in_find(grid, point);
                let title = state.title_hit(grid, point);
                state.access.focus = 0;
                if !in_find || state.sidebar.pressed.is_some() || state.drag_origin.is_some() {
                    state.blur_find(hwnd);
                }
                if let Some((slot, _)) = state.sidebar.pressed.take() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let at = (grid.dip(point.x), grid.dip(point.y));
                    if let Some(slot) = slot
                        && state.over_icon(grid, at) == Some(slot)
                    {
                        state.sidebar.pointer = Some(at);
                        let pages = state.sidebar.pages.targets(slot);
                        state.delete_pages(hwnd, &pages);
                    }
                    invalidate(hwnd);
                } else if let Some(start) = state.drag_origin {
                    let close =
                        (point.x - start.x).abs().max((point.y - start.y).abs()) < grid.px(2.0);
                    let link = close.then(|| state.flow_destination(grid, point)).flatten();
                    state.drag_document(hwnd, grid, point);
                    state.drag_origin = None;
                    state.leave_sidebar();
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if let Some(slot) = link {
                        state.selection = None;
                        state.jump_to(hwnd, slot);
                    }
                    invalidate(hwnd);
                } else if in_find {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                    state.find.as_mut().unwrap().composing.clear();
                    let bar = state.find.as_ref().unwrap();
                    let field = find::field(grid, state.sidebar.width(grid));
                    let caret = state.painter.find_caret(bar, field, grid.dip(point.x));
                    let bar = state.find.as_mut().unwrap();
                    bar.focused = true;
                    bar.set_caret(caret, shift);
                    invalidate(hwnd);
                } else if theme_hit(grid, point, state.center()) {
                    state.toggle(hwnd);
                } else if state.sheet.has_sidebar() && theme_hit(grid, point, 28.0) {
                    state.toggle_sidebar(hwnd);
                } else if let Some(hit) = state.sidebar_hit(grid, point) {
                    state.follow_sidebar(hwnd, hit);
                } else if title {
                    popup = true;
                } else {
                    state.leave_sidebar();
                    if state.open_link(grid, point) {
                        match &state.sheet {
                            Sheet::Empty => open = true,
                            Sheet::Unreadable(failure) => {
                                failure_action = failure.action.clone().zip(state.path.clone());
                            }
                            _ => {}
                        }
                    }
                }
            }
            if open {
                open_document(hwnd, state);
            }
            if popup {
                menu::show(hwnd, state, None, false);
            }
            if let Some((action, path)) = failure_action {
                action.run(hwnd, &path);
            }
        }
        WM_DROPFILES => {
            let paths = opening::dropped_files(HDROP(wp.0 as *mut _));
            if state.try_borrow().is_ok_and(|state| state.owner.is_none())
                && let Some(path) = opening::first_in_batch(hwnd, paths)
            {
                editing::open(hwnd, state, path);
            }
        }
        WM_CONTEXTMENU if state.try_borrow().is_ok_and(|state| state.owner.is_none()) => {
            let screen = coords(lp);
            if screen.x == -1 && screen.y == -1 {
                menu::show(hwnd, state, None, true);
            } else {
                let mut client = screen;
                let grid = Grid::read(hwnd);
                if unsafe { ScreenToClient(hwnd, &mut client).as_bool() }
                    && (0..grid.width).contains(&client.x)
                    && (grid.px(32.0)..grid.height).contains(&client.y)
                {
                    if let Ok(mut state) = state.try_borrow_mut() {
                        let at = (grid.dip(client.x), grid.dip(client.y));
                        let count = state.pdf_count();
                        if let Some(slot) = state.sidebar.page_area(grid, at, count) {
                            if let Some(label) = state.sidebar.delete_label(slot, count) {
                                let pages = state.sidebar.pages.targets(slot);
                                state.sidebar.pointer = Some(at);
                                menu::show_delete(hwnd, &mut state, client, label, pages);
                            }
                            return Some(LRESULT(0));
                        }
                    }
                    menu::show(hwnd, state, Some(client), false);
                } else {
                    return None;
                }
            }
        }
        WM_SYSCOMMAND
            if wp.0 & 0xFFF0 == SC_KEYMENU as usize
                && lp.0 == 0
                && state.try_borrow().is_ok_and(|state| state.owner.is_none()) =>
        {
            menu::show(hwnd, state, None, true);
        }
        WM_KEYDOWN if (wp.0 == b'O' as usize && ctrl()) || wp.0 == VK_RETURN.0 as usize => {
            open_document(hwnd, state);
        }
        WM_KEYDOWN if wp.0 == b'S' as usize && ctrl() => {
            if unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 } {
                editing::save_as(hwnd, state);
            } else if let Ok(mut state) = state.try_borrow_mut() {
                state.save(hwnd);
            }
        }
        WM_KEYDOWN if wp.0 == b'Z' as usize && ctrl() => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.undo_deletion(hwnd);
            }
        }
        WM_CLOSE if state.try_borrow().is_ok_and(|state| state.owner.is_none()) => {
            if editing::may_leave(hwnd, state, || editing::Leave::Close) {
                return None;
            }
        }
        WM_QUERYENDSESSION
            if state
                .try_borrow()
                .is_ok_and(|state| state.unsaved() || state.saves.busy()) => {}
        ALERT => editing::show_alert(hwnd, state),
        WM_TIMER if wp.0 == editing::CLOSE_TIMER => editing::offer_close(hwnd, state),
        WM_TIMER if wp.0 == FOOTER_TIMER => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.show_footer(hwnd, false);
            }
        }
        WM_KEYDOWN if wp.0 == VK_OEM_COMMA.0 as usize && ctrl() => {
            settings::show(hwnd, state);
        }
        WM_KEYDOWN if wp.0 == b'B' as usize && ctrl() => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.toggle_sidebar(hwnd);
            }
        }
        WM_KEYDOWN
            if ctrl()
                && [
                    VK_OEM_PLUS.0,
                    VK_ADD.0,
                    VK_OEM_MINUS.0,
                    VK_SUBTRACT.0,
                    u16::from(b'0'),
                ]
                .contains(&(wp.0 as u16)) =>
        {
            let key = wp.0 as u16;
            let factor = if key == VK_OEM_PLUS.0 || key == VK_ADD.0 {
                Some(1.25)
            } else if key == VK_OEM_MINUS.0 || key == VK_SUBTRACT.0 {
                Some(0.8)
            } else {
                None
            };
            if let Ok(mut state) = state.try_borrow_mut() {
                state.zoom(hwnd, factor, None);
            }
        }
        PREFERENCES_CHANGED => {
            if let Ok(mut state) = state.try_borrow_mut() {
                let values = state.settings.as_ref().and_then(|(_, panel)| {
                    panel.try_borrow().ok().map(|panel| panel.values.clone())
                });
                if let Some(values) = values {
                    state.update_values(hwnd, values);
                }
            }
        }
        READER_READY => {
            let unlock = if let Ok(mut state) = state.try_borrow_mut() {
                while let Some(response) = state
                    .reader
                    .as_ref()
                    .and_then(|reader| reader.responses.try_recv().ok())
                {
                    state.receive(hwnd, response);
                }
                state
                    .unlock
                    .take()
                    .and_then(|error| Some((error, state.path.clone()?, state.document_token)))
            } else {
                None
            };
            if let Some((error, path, token)) = unlock
                && let Some(password) = opening::password(hwnd, &path, &error)
                && let Ok(mut state) = state.try_borrow_mut()
                && state.document_token == token
            {
                state.load_with_password(hwnd, path, Some(password));
            }
        }
        WM_KEYDOWN => {
            if let Ok(mut state) = state.try_borrow_mut() {
                let grid = Grid::read(hwnd);
                let page = (grid.dip(grid.height) - 56.0).max(40.0);
                if state.sidebar.focused {
                    if state.sidebar.tab == Some(Tab::Pages)
                        && (wp.0 as u16 == VK_DOWN.0 || wp.0 as u16 == VK_UP.0)
                    {
                        let slot = if wp.0 as u16 == VK_DOWN.0 {
                            (state.sidebar.pages.current + 1)
                                .min(state.pdf_count().saturating_sub(1))
                        } else {
                            state.sidebar.pages.current.saturating_sub(1)
                        };
                        state.follow_sidebar(hwnd, SideHit::Page(slot));
                        state.jump_to(hwnd, slot);
                        return Some(LRESULT(0));
                    }
                    if state.sidebar.tab == Some(Tab::Pages) {
                        if wp.0 as u16 == VK_DELETE.0 || wp.0 as u16 == VK_BACK.0 {
                            let pages = state.sidebar.pages.selected.clone();
                            state.delete_pages(hwnd, &pages);
                            return Some(LRESULT(0));
                        }
                        if wp.0 as u16 == VK_ESCAPE.0 {
                            state.sidebar.pages.selected.clear();
                            invalidate(hwnd);
                            return Some(LRESULT(0));
                        }
                    }
                }
                let amount = match wp.0 as u16 {
                    key if key == VK_DOWN.0 => 40.0,
                    key if key == VK_UP.0 => -40.0,
                    key if key == VK_NEXT.0 => page,
                    key if key == VK_PRIOR.0 => -page,
                    key if key == VK_HOME.0 => -state.scroll_max,
                    key if key == VK_END.0 => state.scroll_max,
                    _ => return None,
                };
                state.scroll_by(hwnd, amount);
            }
        }
        WM_GESTURE => {
            let handle = HGESTUREINFO(lp.0 as *mut _);
            let mut gesture = GESTUREINFO {
                cbSize: size_of::<GESTUREINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGestureInfo(handle, &mut gesture) }.is_err()
                || gesture.dwID != GID_ZOOM.0
                || !state
                    .try_borrow()
                    .is_ok_and(|state| matches!(state.sheet, Sheet::Pdf(_)))
            {
                return None;
            }
            let _ = unsafe { CloseGestureInfoHandle(handle) };
            if let Ok(mut state) = state.try_borrow_mut() {
                let distance = gesture.ullArguments;
                let previous = if gesture.dwFlags & GF_BEGIN != 0 {
                    None
                } else {
                    state.pinch
                };
                state.pinch = (gesture.dwFlags & GF_END == 0 && distance != 0).then_some(distance);
                if let Some(previous) = previous
                    && distance > 0
                {
                    let mut at = POINT {
                        x: i32::from(gesture.ptsLocation.x),
                        y: i32::from(gesture.ptsLocation.y),
                    };
                    let _ = unsafe { ScreenToClient(hwnd, &mut at) };
                    state.zoom(hwnd, Some(distance as f64 / previous as f64), Some(at));
                }
            }
        }
        WM_MOUSEHWHEEL => {
            let grid = Grid::read(hwnd);
            if let Ok(mut state) = state.try_borrow_mut() {
                let body = state.sidebar.body_grid(grid);
                if let Sheet::Pdf(pdf) = &mut state.sheet {
                    pdf.pan_by(body, f64::from((wp.0 >> 16) as i16));
                    invalidate(hwnd);
                }
            }
        }
        WM_MOUSEWHEEL => {
            if let Ok(mut state) = state.try_borrow_mut() {
                let delta = (wp.0 >> 16) as i16;
                let grid = Grid::read(hwnd);
                let mut point = coords(lp);
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut point);
                }
                if wp.0 & 0x0008 != 0 && matches!(state.sheet, Sheet::Pdf(_)) {
                    state.zoom(
                        hwnd,
                        Some(1.25_f64.powf(f64::from(delta) / 120.0)),
                        Some(point),
                    );
                } else if grid.dip(point.x) < state.sidebar.width(grid) {
                    let count = state.pdf_count();
                    state
                        .sidebar
                        .scroll(-f32::from(delta), grid, count, count > 0);
                    let hover = state.point_sidebar(grid, point);
                    state.sidebar.set_hover(hover);
                    state.start_chrome_motion(hwnd);
                    invalidate(hwnd);
                } else {
                    if matches!(state.sheet, Sheet::Pdf(_))
                        && state.margin_mode != MarginMode::Original
                    {
                        state.margin_live =
                            unsafe { SetTimer(Some(hwnd), MARGIN_TIMER, 140, None) } != 0;
                    }
                    state.scroll_by(hwnd, -f32::from(delta));
                    state.drag_document(hwnd, grid, point);
                }
            }
        }
        WM_TIMER if wp.0 == MARGIN_TIMER => {
            unsafe {
                let _ = KillTimer(Some(hwnd), MARGIN_TIMER);
            }
            if let Ok(mut state) = state.try_borrow_mut() {
                state.margin_live = false;
                let scroll = state.scroll;
                if let Sheet::Pdf(pdf) = &mut state.sheet {
                    state.scroll = pdf.finish_scroll(scroll);
                    let grid = Grid::read(hwnd);
                    state.relayout(grid);
                    state.schedule_reader(grid);
                }
            }
            invalidate(hwnd);
        }
        WM_TIMER if wp.0 == CHROME_TIMER => {
            if unsafe { IsIconic(hwnd).as_bool() }
                && let Ok(mut state) = state.try_borrow_mut()
            {
                state.advance_chrome(hwnd, f64::INFINITY);
            }
            invalidate(hwnd);
        }
        WM_TIMER if matches!(wp.0, ANIMATION_TIMER | TITLE_TIMER) => {
            if wp.0 == TITLE_TIMER {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TITLE_TIMER);
                }
                if let Ok(mut state) = state.try_borrow_mut() {
                    state.show_title = false;
                    state.start_chrome_motion(hwnd);
                }
            }
            invalidate(hwnd);
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_PAINT => unsafe {
            if let Ok(mut state) = state.try_borrow_mut()
                && let Some(then) = state.chrome_tick
            {
                let now = Instant::now();
                state.chrome_tick = Some(now);
                let seconds = if animations_enabled() {
                    now.duration_since(then).as_secs_f64().min(0.05)
                } else {
                    f64::INFINITY
                };
                state.advance_chrome(hwnd, seconds);
            }
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut paint);
            if let Ok(mut state) = state.try_borrow_mut() {
                state.paint(hwnd, Grid::read(hwnd), IsZoomed(hwnd).as_bool());
            }
            let _ = EndPaint(hwnd, &paint);
            if state
                .try_borrow()
                .is_ok_and(|state| state.chrome_tick.is_some() || state.reveal.is_some())
            {
                invalidate(hwnd);
            }
        },
        WM_DESTROY if state.try_borrow().is_ok_and(|state| state.owner.is_none()) => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.reader = None;
            }
            unsafe { PostQuitMessage(0) }
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

fn focus_control(hwnd: HWND, state: &mut State, id: i32) {
    let commands = state.commands();
    if let Some(menu) = &mut state.menu {
        let row = (id - access::MENU_BASE) as usize;
        if row < menu.rows().len() && menu.on(row, &commands) {
            menu.selected = Some(row);
            invalidate(hwnd);
        }
        return;
    }
    let panel_control = access::panel_control(hwnd, state, id);
    if let Sheet::Panel(panel) = &mut state.sheet
        && let Some(control) = panel_control
    {
        panel.focus = Some(control);
        invalidate(hwnd);
        return;
    }
    state.access.focus = id;
    if id != access::FIND {
        state.blur_find(hwnd);
    } else if let Some(find) = &mut state.find {
        find.focused = true;
    }
    state.sidebar.focused = access::sidebar_hit(id, state).is_some();
    if id == access::FILE {
        state.show_title = true;
    }
    state.start_chrome_motion(hwnd);
    invalidate(hwnd);
}

fn invoke_control(hwnd: HWND, state: &RefCell<State>, id: i32) {
    let row = (id - access::MENU_BASE) as usize;
    if row < menu::ROWS.len() {
        menu::run(hwnd, state, row);
        return;
    }
    {
        let Ok(mut state) = state.try_borrow_mut() else {
            return;
        };
        if id != access::FIND {
            state.blur_find(hwnd);
        }
        let zoom = menu::ZOOMS.get((id - access::ZOOM_BASE) as usize);
        if let (true, Some((_, factor, ..))) = (state.menu.is_some(), zoom) {
            state.zoom(hwnd, *factor, None);
            return;
        }
        invalidate(hwnd);
        state.menu = None;
    }
    match id {
        access::FILE => menu::show(hwnd, state, None, true),
        access::OPEN => open_document(hwnd, state),
        access::MINIMIZE | access::MAXIMIZE | access::CLOSE => unsafe {
            let command = match id {
                access::MINIMIZE => SC_MINIMIZE,
                access::MAXIMIZE if IsZoomed(hwnd).as_bool() => SC_RESTORE,
                access::MAXIMIZE => SC_MAXIMIZE,
                _ => SC_CLOSE,
            };
            let _ = PostMessageW(
                Some(hwnd),
                WM_SYSCOMMAND,
                WPARAM(command as usize),
                LPARAM(0),
            );
        },
        _ => {
            let Ok(mut state) = state.try_borrow_mut() else {
                return;
            };
            if let Some(control) = access::panel_control(hwnd, &state, id) {
                settings::invoke(hwnd, &mut state, control);
                return;
            }
            if let Some(slot) = access::delete_slot(id) {
                let count = state.pdf_count();
                if state.sidebar.delete_label(slot, count).is_some() {
                    let pages = state.sidebar.pages.targets(slot);
                    state.delete_pages(hwnd, &pages);
                }
                return;
            }
            if let Some(hit) = access::sidebar_hit(id, &state) {
                state.follow_sidebar(hwnd, hit);
                return;
            }
            match id {
                access::SIDEBAR => state.toggle_sidebar(hwnd),
                access::THEME => state.toggle(hwnd),
                access::EXPLAIN => {
                    let action = match &state.sheet {
                        Sheet::Unreadable(failure) => failure.action.clone(),
                        _ => None,
                    };
                    let path = state.path.clone();
                    drop(state);
                    access::reveal(hwnd, path, action);
                }
                _ => {}
            }
        }
    }
}

fn hit_test(hwnd: HWND, grid: Grid, point: POINT, center: f32) -> i32 {
    let POINT { x, y } = point;
    let (rx, ry) = unsafe {
        let pad = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, grid.dpi);
        (
            GetSystemMetricsForDpi(SM_CXSIZEFRAME, grid.dpi) + pad,
            GetSystemMetricsForDpi(SM_CYSIZEFRAME, grid.dpi) + pad,
        )
    };
    let can_resize = unsafe { !IsZoomed(hwnd).as_bool() };
    let side = if x < rx {
        -1
    } else if x >= grid.width - rx {
        1
    } else {
        0
    };
    if can_resize && (y < ry || y >= grid.height - ry) {
        return match (y < ry, side) {
            (true, -1) => HTTOPLEFT as i32,
            (true, 1) => HTTOPRIGHT as i32,
            (true, _) => HTTOP as i32,
            (false, -1) => HTBOTTOMLEFT as i32,
            (false, 1) => HTBOTTOMRIGHT as i32,
            (false, _) => HTBOTTOM as i32,
        };
    }
    if y < grid.px(32.0) {
        if let Some(button) = grid.button_at(x) {
            return button;
        }
        if theme_hit(grid, point, center) || center == 56.0 && theme_hit(grid, point, 28.0) {
            return HTCLIENT as i32;
        }
    }
    if can_resize && side != 0 {
        return if side < 0 { HTLEFT } else { HTRIGHT } as i32;
    }
    if y < grid.px(32.0) {
        HTCAPTION as i32
    } else {
        HTCLIENT as i32
    }
}

fn coords(lp: LPARAM) -> POINT {
    POINT {
        x: lp.0 as i16 as i32,
        y: (lp.0 >> 16) as i16 as i32,
    }
}

fn theme_hit(grid: Grid, point: POINT, center: f32) -> bool {
    (grid.px(center - 12.0)..grid.px(center + 12.0)).contains(&point.x)
        && (grid.px(4.0)..grid.px(28.0)).contains(&point.y)
}

fn in_open_link(grid: Grid, point: POINT) -> bool {
    (grid.px(56.0)..grid.px(169.0)).contains(&point.x)
        && (grid.px(88.0)..grid.px(108.0)).contains(&point.y)
}

fn open_document(hwnd: HWND, state: &RefCell<State>) {
    let mut paths = vec![0u16; 65_536];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: w!(
            "All files\0*.*\0Documents\0*.pdf;*.docx;*.rtf;*.md;*.markdown;*.txt;*.html;*.htm;*.xhtml;*.epub;*.odt\0"
        ),
        lpstrFile: PWSTR(paths.as_mut_ptr()),
        nMaxFile: paths.len() as u32,
        Flags: OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { !GetOpenFileNameW(&mut dialog).as_bool() } {
        if unsafe { CommDlgExtendedError() } == FNERR_BUFFERTOOSMALL {
            editing::dialog(
                hwnd,
                "Too many files selected",
                "Select fewer files and try again.",
                &[(IDOK.0, "OK")],
            );
        }
        return;
    }
    if let Some(path) = opening::first_in_batch(hwnd, opening::dialog_files(&paths)) {
        editing::open(hwnd, state, path);
    }
}

fn resize_window(hwnd: HWND, grid: Grid, width: f32, height: f32) {
    resize_placed_window(hwnd, grid, width, height, None);
}

fn resize_placed_window(
    hwnd: HWND,
    grid: Grid,
    width: f32,
    height: f32,
    cascade: Option<opening::Cascade>,
) {
    if let Some(work) = work_area(hwnd) {
        let width = grid.px(width).min(work.right - work.left);
        let height = grid.px(height).min(work.bottom - work.top);
        let mut bounds = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut bounds);
            let (left, top) = cascade.map_or_else(
                || {
                    (
                        bounds.left.clamp(work.left, work.right - width),
                        bounds.top.clamp(work.top, work.bottom - height),
                    )
                },
                |step| step.position(work, width, height, grid.px(22.0)),
            );
            let _ = SetWindowPos(
                hwnd,
                None,
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
        }
    }
}

fn work_area(hwnd: HWND) -> Option<RECT> {
    monitor_work_rect(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
}

fn monitor_work_rect(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(monitor, &mut info)
            .as_bool()
            .then_some(info.rcWork)
    }
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn ctrl() -> bool {
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

fn animations_enabled() -> bool {
    let mut enabled = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(std::ptr::from_mut(&mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        );
    }
    enabled.as_bool()
}

fn system_dark() -> bool {
    paint::system_dark()
}

fn set_border(hwnd: HWND, theme: Theme, contrast: Option<Contrast>) {
    let value = if theme == Theme::Dark { 0x47 } else { 0xD0 };
    let color = COLORREF(contrast.map_or(value * 0x010101, |colors| {
        let highlight = colors.highlight;
        u32::from_le_bytes([highlight.0, highlight.1, highlight.2, 0])
    }));
    let dark = BOOL(i32::from(theme == Theme::Dark));
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark).cast(),
            size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&color).cast(),
            size_of::<COLORREF>() as u32,
        );
    }
}

fn opposite(theme: Theme) -> Theme {
    match theme {
        Theme::Light => Theme::Dark,
        Theme::Dark => Theme::Light,
    }
}

fn ease(phase: f32) -> f32 {
    let bezier = |t: f32, a: f32, b: f32| {
        let s = 1.0 - t;
        (3.0 * s * s * a + 3.0 * s * t * b + t * t) * t
    };
    if phase <= 0.0 || phase >= 1.0 {
        return phase;
    }
    let mut lo = 0.0;
    let mut hi = 1.0;
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        if bezier(mid, 0.76, 0.24) < phase {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier((lo + hi) / 2.0, 0.0, 1.0)
}
