mod clipboard;
mod flow;
mod paint;
mod settings;
mod text_hit;

use std::{
    cell::RefCell,
    ffi::OsString,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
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
                MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, MonitorFromWindow,
                PAINTSTRUCT, ScreenToClient, UpdateWindow,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{
                Dialogs::{
                    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
                    OPENFILENAMEW,
                },
                WM_MOUSELEAVE,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
                TrackMouseEvent, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT,
                VK_OEM_COMMA, VK_PRIOR, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
            },
            Shell::ShellExecuteW,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, Result, w},
};

use crate::document::{
    FixedPdf, Raster, Theme,
    flow::{FlowDoc, Format},
};
use paint::Painter;
use settings::Panel;

const CLASS: PCWSTR = w!("GriffoReader");
const ANIMATION_TIMER: usize = 1;
const TITLE_TIMER: usize = 2;
const PREFERENCES_CHANGED: u32 = WM_APP + 1;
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

struct PdfPage {
    engine: FixedPdf,
    light: Raster,
    dark: Raster,
    ratio: f32,
    count: usize,
    raster_width: u32,
}

impl PdfPage {
    fn open(path: &Path, pixel_width: u32) -> Option<Self> {
        let pdf = FixedPdf::open(path, None).ok()?;
        let page = pdf.pages()[0];
        Some(Self {
            light: pdf.render(0, pixel_width, Theme::Light).ok()?,
            dark: pdf.render(0, pixel_width, Theme::Dark).ok()?,
            ratio: (page.height / page.width) as f32,
            count: pdf.pages().len(),
            engine: pdf,
            raster_width: pixel_width,
        })
    }

    fn sharpen(&mut self, pixel_width: u32) -> bool {
        if pixel_width <= self.raster_width {
            return false;
        }
        match (
            self.engine.render(0, pixel_width, Theme::Light),
            self.engine.render(0, pixel_width, Theme::Dark),
        ) {
            (Ok(light), Ok(dark)) => {
                self.light = light;
                self.dark = dark;
                self.raster_width = pixel_width;
                true
            }
            _ => false,
        }
    }
}

enum Sheet {
    Empty,
    Pdf(PdfPage),
    Flow(FlowDoc, bool),
    Unreadable,
    Panel(Panel),
}

struct State {
    painter: Painter,
    sheet: Sheet,
    name: String,
    theme: Theme,
    follow_system: bool,
    reduce_motion: bool,
    owner: Option<HWND>,
    settings: Option<(HWND, Box<RefCell<State>>)>,
    border: Option<Theme>,
    reveal: Option<Reveal>,
    active: bool,
    hover: Option<i32>,
    pressed: bool,
    show_title: bool,
    open_hover: bool,
    scroll: f32,
    scroll_max: f32,
}

impl State {
    fn new() -> Result<Self> {
        Ok(Self {
            painter: Painter::new()?,
            sheet: Sheet::Empty,
            name: String::new(),
            theme: if system_dark() {
                Theme::Dark
            } else {
                Theme::Light
            },
            follow_system: true,
            reduce_motion: false,
            owner: None,
            settings: None,
            border: None,
            reveal: None,
            active: true,
            hover: None,
            pressed: false,
            show_title: false,
            open_hover: false,
            scroll: 0.0,
            scroll_max: 0.0,
        })
    }

    fn center(&self) -> f32 {
        if self.sheet.has_sidebar() { 56.0 } else { 28.0 }
    }

    fn load(&mut self, path: &Path, grid: Grid) {
        let width = grid.px(680.0).max(grid.width) as u32;
        self.sheet = if let Some(format) = Format::for_path(path) {
            FlowDoc::open(path, format, None).map_or(Sheet::Unreadable, |doc| {
                let headings = doc.blocks.iter().any(
                    |block| matches!(block, crate::document::flow::Block::Paragraph(p) if p.heading.is_some()),
                );
                Sheet::Flow(doc, headings)
            })
        } else {
            PdfPage::open(path, width).map_or(Sheet::Unreadable, Sheet::Pdf)
        };
        self.name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        self.painter.reset_document();
        self.scroll = 0.0;
        self.scroll_max = 0.0;
    }

    fn initial_size(&self) -> (f32, f32) {
        match &self.sheet {
            Sheet::Pdf(page) => (680.0, (680.0 * page.ratio).round() + 32.0),
            Sheet::Flow(..) => (760.0, 912.0),
            _ => (480.0, 653.0),
        }
    }

    fn toggle(&mut self, hwnd: HWND) {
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

    fn appearance(&self) -> u8 {
        if self.follow_system {
            0
        } else if self.theme == Theme::Dark {
            2
        } else {
            1
        }
    }

    fn set_preferences(&mut self, hwnd: HWND, appearance: u8, reduce_motion: bool) {
        self.follow_system = appearance == 0;
        self.reduce_motion = reduce_motion;
        self.reveal = None;
        self.theme = if appearance == 2 || (appearance == 0 && system_dark()) {
            Theme::Dark
        } else {
            Theme::Light
        };
        unsafe {
            let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
        }
        invalidate(hwnd);
    }

    fn paint(&mut self, hwnd: HWND, grid: Grid, maximized: bool) {
        if grid.width <= 0 || grid.height <= 0 {
            return;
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
            center: self.center(),
            active: self.active,
            hover: self.hover,
            pressed: self.pressed,
            show_title: self.show_title,
            open_hover: self.open_hover,
            maximized,
            scroll: self.scroll,
        };
        let eased = ease(phase);
        match self.painter.paint(hwnd, grid, scene, self.theme, eased) {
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
            if self.border != Some(self.theme) {
                set_border(hwnd, self.theme);
                self.border = Some(self.theme);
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
            center: self.center(),
            active: self.active,
            hover: self.hover,
            pressed: self.pressed,
            show_title: self.show_title,
            open_hover: self.open_hover,
            maximized,
            scroll: self.scroll,
        };
        let phase = self
            .reveal
            .as_ref()
            .map_or(0.0, |reveal| reveal.phase(Instant::now()));
        self.painter.print(dc, grid, scene, self.theme, ease(phase))
    }

    fn scroll_by(&mut self, hwnd: HWND, amount: f32) {
        self.scroll = (self.scroll + amount).clamp(0.0, self.scroll_max);
        self.show_title = true;
        unsafe {
            SetTimer(Some(hwnd), TITLE_TIMER, 1500, None);
        }
        invalidate(hwnd);
    }

    fn sharpen_pdf(&mut self, grid: Grid) {
        if let Sheet::Pdf(pdf) = &mut self.sheet
            && grid.width > 0
            && pdf.sharpen(grid.width as u32)
        {
            self.painter.reset_document();
        }
    }
}

impl Sheet {
    fn has_sidebar(&self) -> bool {
        match self {
            Self::Pdf(_) => true,
            Self::Flow(_, headings) => *headings,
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
    unsafe {
        let state = Box::new(RefCell::new(State::new()?));
        let hwnd = create_window(&state)?;
        let grid = Grid::read(hwnd);
        if let Some(path) = std::env::args_os().nth(1) {
            state.borrow_mut().load(Path::new(&path), grid);
        }
        let (width, height) = state.borrow().initial_size();
        resize_window(hwnd, grid, width, height);
        let theme = state.borrow().theme;
        set_border(hwnd, theme);
        state.borrow_mut().border = Some(theme);
        let _ = ShowWindow(hwnd, SW_SHOW);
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
            WINDOW_EX_STYLE::default(),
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
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<State>;
        if let Some(state) = ptr.as_ref()
            && let Some(result) = dispatch(hwnd, msg, wp, lp, state)
        {
            return result;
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
    if state.try_borrow().is_ok_and(|state| state.owner.is_some())
        && let Some(result) = settings::input(hwnd, msg, wp, lp, state)
    {
        return Some(result);
    }
    match msg {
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
                            let words = state.painter.settings_choices(panel);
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
                state.open_hover = msg == WM_MOUSEMOVE
                    && matches!(state.sheet, Sheet::Empty)
                    && in_open_link(grid, coords(lp));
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
        WM_SETTINGCHANGE => {
            if let Ok(mut state) = state.try_borrow_mut()
                && state.follow_system
            {
                state.theme = if system_dark() {
                    Theme::Dark
                } else {
                    Theme::Light
                };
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
            if let Ok(mut state) = state.try_borrow_mut() {
                state.sharpen_pdf(Grid::read(hwnd));
            }
            invalidate(hwnd);
        },
        WM_EXITSIZEMOVE => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.sharpen_pdf(Grid::read(hwnd));
            }
            invalidate(hwnd);
            return None;
        }
        WM_SIZE => {
            invalidate(hwnd);
            return None;
        }
        WM_LBUTTONUP => {
            let point = coords(lp);
            let grid = Grid::read(hwnd);
            let mut open = false;
            if let Ok(mut state) = state.try_borrow_mut() {
                if theme_hit(grid, point, state.center()) {
                    state.toggle(hwnd);
                } else {
                    open = matches!(state.sheet, Sheet::Empty) && in_open_link(grid, point);
                }
            }
            if open {
                open_document(hwnd, state);
            }
        }
        WM_KEYDOWN if (wp.0 == b'O' as usize && ctrl()) || wp.0 == VK_RETURN.0 as usize => {
            open_document(hwnd, state);
        }
        WM_KEYDOWN if wp.0 == VK_OEM_COMMA.0 as usize && ctrl() => {
            settings::show(hwnd, state);
        }
        PREFERENCES_CHANGED => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.set_preferences(hwnd, wp.0 as u8, lp.0 != 0);
            }
        }
        WM_KEYDOWN => {
            if let Ok(mut state) = state.try_borrow_mut() {
                let grid = Grid::read(hwnd);
                let page = (grid.dip(grid.height) - 56.0).max(40.0);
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
        WM_MOUSEWHEEL => {
            if let Ok(mut state) = state.try_borrow_mut() {
                let delta = (wp.0 >> 16) as i16;
                state.scroll_by(hwnd, f32::from(delta) * -1.0);
            }
        }
        WM_TIMER if matches!(wp.0, ANIMATION_TIMER | TITLE_TIMER) => {
            if wp.0 == TITLE_TIMER {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TITLE_TIMER);
                }
                if let Ok(mut state) = state.try_borrow_mut() {
                    state.show_title = false;
                }
            }
            invalidate(hwnd);
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_PAINT => unsafe {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut paint);
            if let Ok(mut state) = state.try_borrow_mut() {
                state.paint(hwnd, Grid::read(hwnd), IsZoomed(hwnd).as_bool());
            }
            let _ = EndPaint(hwnd, &paint);
        },
        WM_DESTROY if state.try_borrow().is_ok_and(|state| state.owner.is_none()) => unsafe {
            PostQuitMessage(0)
        },
        _ => return None,
    }
    Some(LRESULT(0))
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
        if theme_hit(grid, point, center) {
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
    let mut path = vec![0u16; 32_768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: w!("Documents\0*.pdf;*.docx;*.rtf;*.md;*.markdown;*.txt\0All files\0*.*\0"),
        lpstrFile: PWSTR(path.as_mut_ptr()),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { !GetOpenFileNameW(&mut dialog).as_bool() } {
        return;
    }
    let length = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    let path = PathBuf::from(OsString::from_wide(&path[..length]));
    let grid = Grid::read(hwnd);
    let (width, height) = {
        let Ok(mut state) = state.try_borrow_mut() else {
            return;
        };
        state.load(&path, grid);
        state.initial_size()
    };
    if unsafe { !IsZoomed(hwnd).as_bool() } {
        resize_window(hwnd, grid, width, height);
    }
    invalidate(hwnd);
}

fn resize_window(hwnd: HWND, grid: Grid, width: f32, height: f32) {
    if let Some(work) = work_area(hwnd) {
        let width = grid.px(width).min(work.right - work.left);
        let height = grid.px(height).min(work.bottom - work.top);
        let mut bounds = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut bounds);
            let left = bounds.left.clamp(work.left, work.right - width);
            let top = bounds.top.clamp(work.top, work.bottom - height);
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

fn set_border(hwnd: HWND, theme: Theme) {
    let value = if theme == Theme::Dark { 0x47 } else { 0xD0 };
    let color = COLORREF(value * 0x010101);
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
