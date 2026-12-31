use std::mem::{ManuallyDrop, size_of};

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC,
        },
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::WindowsAndMessaging::{HTCLOSE, HTMAXBUTTON, HTMINBUTTON},
    },
    core::{Interface, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::{
    colors::{Rgb, ink, paper},
    document::{Raster, Theme},
};

use super::{
    Grid, Sheet,
    flow::{self, FlowLayout},
    opposite,
};

pub(super) struct Scene<'a> {
    pub sheet: &'a Sheet,
    pub name: &'a str,
    pub center: f32,
    pub active: bool,
    pub hover: Option<i32>,
    pub pressed: bool,
    pub show_title: bool,
    pub open_hover: bool,
    pub maximized: bool,
    pub scroll: f32,
}

pub(super) struct Painter {
    factory: ID2D1Factory,
    text: IDWriteFactory,
    label: IDWriteTextFormat,
    body: IDWriteTextFormat,
    moon: ID2D1PathGeometry,
    rounded: ID2D1StrokeStyle,
    target: Option<Target>,
    flow: Option<(f32, FlowLayout)>,
}

struct Target {
    hwnd: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    layer: ID2D1Layer,
    pdf: Option<[ID2D1Bitmap; 2]>,
    size: D2D_SIZE_U,
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let text: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let moon = moon_geometry(&factory)?;
            let rounded = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    miterLimit: 1.0,
                    ..Default::default()
                },
                None,
            )?;
            Ok(Self {
                factory,
                label: text_format(&text, 12.0)?,
                body: text_format(&text, 14.0)?,
                text,
                moon,
                rounded,
                target: None,
                flow: None,
            })
        }
    }

    pub fn reset_document(&mut self) {
        self.flow = None;
        if let Some(target) = self.target.as_mut() {
            target.pdf = None;
        }
    }

    pub fn reset_target(&mut self) {
        self.target = None;
    }

    pub fn notice(&self, index: usize, content: &str) -> Result<super::settings::Expanded> {
        unsafe {
            let content = content.replace("\r\n", "\n");
            let mut text = Vec::new();
            let mut breaks = Vec::new();
            for (index, paragraph) in content.trim_end().split("\n\n").enumerate() {
                if index > 0 {
                    text.push(u16::from(b'\n'));
                    breaks.push(DWRITE_TEXT_RANGE {
                        startPosition: text.len() as u32,
                        length: 1,
                    });
                    text.push(u16::from(b'\n'));
                }
                text.extend(paragraph.encode_utf16());
            }
            let layout = self
                .text
                .CreateTextLayout(&text, &self.body, 436.0, 1_000_000.0)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            for gap in breaks {
                layout.SetFontSize(9.0, gap)?;
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            Ok(super::settings::Expanded {
                index,
                layout,
                height: metrics.height,
                text,
                selection: None,
            })
        }
    }

    pub fn settings_choices(
        &self,
        panel: &super::settings::Panel,
    ) -> Vec<super::settings::SettingWord> {
        super::settings::choice_words(panel, |label, selected| {
            word_layout(&self.text, &self.body, label, 464.0, selected)
                .map_or(0.0, |(_, width)| width)
        })
    }

    pub fn paint(
        &mut self,
        hwnd: HWND,
        grid: Grid,
        scene: Scene<'_>,
        theme: Theme,
        phase: f32,
    ) -> Result<f32> {
        let width = grid.dip(grid.width);
        let flow_width = (width - 2.0 * flow_margin(grid)).max(1.0);
        if let Sheet::Flow(doc, _) = scene.sheet
            && self
                .flow
                .as_ref()
                .is_none_or(|(width, _)| *width != flow_width)
        {
            self.flow = Some((flow_width, flow::layout(&self.text, doc, flow_width)?));
        }
        unsafe {
            let size = D2D_SIZE_U {
                width: grid.width as u32,
                height: grid.height as u32,
            };
            if self.target.is_none() {
                self.target = Some(Target::new(&self.factory, hwnd, size)?);
            }
            let target = self.target.as_mut().unwrap();
            if target.size != size {
                target.hwnd.Resize(&size)?;
                target.size = size;
            }
            target.hwnd.SetDpi(grid.dpi as f32, grid.dpi as f32);
            if target.pdf.is_none() {
                target.pdf = bitmaps(&target.hwnd, scene.sheet)?;
            }
            let target = self.target.as_ref().unwrap();
            let surface = Surface {
                device: &target.hwnd,
                brush: &target.brush,
                layer: &target.layer,
                pdf: target.pdf.as_ref(),
            };
            self.render(surface, grid, scene, theme, phase)
        }
    }

    #[cfg(test)]
    pub fn print(
        &self,
        dc: HDC,
        grid: Grid,
        scene: Scene<'_>,
        theme: Theme,
        phase: f32,
    ) -> Result<()> {
        unsafe {
            let device = self
                .factory
                .CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: grid.dpi as f32,
                    dpiY: grid.dpi as f32,
                    ..Default::default()
                })?;
            device.BindDC(
                dc,
                &RECT {
                    right: grid.width,
                    bottom: grid.height,
                    ..Default::default()
                },
            )?;
            let brush = device.CreateSolidColorBrush(&color(paper(theme)), None)?;
            let layer = device.CreateLayer(None)?;
            let pdf = bitmaps(&device, scene.sheet)?;
            self.render(
                Surface {
                    device: &device,
                    brush: &brush,
                    layer: &layer,
                    pdf: pdf.as_ref(),
                },
                grid,
                scene,
                theme,
                phase,
            )?;
        }
        Ok(())
    }

    fn render(
        &self,
        surface: Surface<'_>,
        grid: Grid,
        mut scene: Scene<'_>,
        theme: Theme,
        phase: f32,
    ) -> Result<f32> {
        let bounds = rect(0.0, 0.0, grid.dip(grid.width), grid.dip(grid.height));
        let flow = self.flow.as_ref().map(|(_, flow)| flow);
        let content_height = match scene.sheet {
            Sheet::Pdf(page) => grid.snap(bounds.right * page.ratio),
            Sheet::Flow(..) => flow.map_or(0.0, |flow| flow.height + 128.0),
            _ => 0.0,
        };
        let max_scroll = (content_height - (bounds.bottom - grid.snap(32.0))).max(0.0);
        scene.scroll = scene.scroll.min(max_scroll);
        let paper = SheetPaint {
            device: surface.device,
            brush: surface.brush,
            pdf: surface.pdf,
            text: &self.text,
            label: &self.label,
            body: &self.body,
            moon: &self.moon,
            rounded: &self.rounded,
            grid,
            bounds,
            flow,
            flow_margin: flow_margin(grid),
            max_scroll,
        };
        paper.frame(&self.factory, surface.layer, &scene, theme, phase)?;
        Ok(max_scroll)
    }
}

impl Target {
    unsafe fn new(factory: &ID2D1Factory, hwnd: HWND, size: D2D_SIZE_U) -> Result<Self> {
        unsafe {
            let hwnd = factory.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: size,
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                },
            )?;
            Ok(Self {
                brush: hwnd.CreateSolidColorBrush(&color(Rgb(0, 0, 0)), None)?,
                layer: hwnd.CreateLayer(None)?,
                hwnd,
                pdf: None,
                size,
            })
        }
    }
}

fn flow_margin(grid: Grid) -> f32 {
    grid.snap(((grid.dip(grid.width) - 576.0) * 0.5).clamp(24.0, 92.0))
}

fn bitmaps(device: &ID2D1RenderTarget, sheet: &Sheet) -> Result<Option<[ID2D1Bitmap; 2]>> {
    match sheet {
        Sheet::Pdf(page) => Ok(Some([
            upload(device, &page.light)?,
            upload(device, &page.dark)?,
        ])),
        _ => Ok(None),
    }
}

fn upload(device: &ID2D1RenderTarget, raster: &Raster) -> Result<ID2D1Bitmap> {
    let mut bgra = raster.rgba.clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    unsafe {
        device.CreateBitmap(
            D2D_SIZE_U {
                width: raster.width as u32,
                height: raster.height as u32,
            },
            Some(bgra.as_ptr().cast()),
            raster.width as u32 * 4,
            &D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            },
        )
    }
}

struct Surface<'a> {
    device: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    layer: &'a ID2D1Layer,
    pdf: Option<&'a [ID2D1Bitmap; 2]>,
}

struct SheetPaint<'a> {
    device: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    pdf: Option<&'a [ID2D1Bitmap; 2]>,
    text: &'a IDWriteFactory,
    label: &'a IDWriteTextFormat,
    body: &'a IDWriteTextFormat,
    moon: &'a ID2D1PathGeometry,
    rounded: &'a ID2D1StrokeStyle,
    grid: Grid,
    bounds: D2D_RECT_F,
    flow: Option<&'a FlowLayout>,
    flow_margin: f32,
    max_scroll: f32,
}

impl SheetPaint<'_> {
    fn frame(
        &self,
        factory: &ID2D1Factory,
        layer: &ID2D1Layer,
        scene: &Scene<'_>,
        theme: Theme,
        phase: f32,
    ) -> Result<()> {
        unsafe {
            let mask = if phase > 0.0 && phase < 1.0 {
                Some(
                    factory
                        .CreateEllipseGeometry(&ellipse(
                            self.grid.snap(scene.center),
                            self.grid.snap(16.0),
                            self.grid.radius(scene.center, phase),
                        ))?
                        .cast::<ID2D1Geometry>()?,
                )
            } else {
                None
            };
            self.device.BeginDraw();
            self.device
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let base = if phase >= 1.0 { opposite(theme) } else { theme };
            self.draw(scene, base);
            if let Some(mask) = mask {
                let mut parameters = D2D1_LAYER_PARAMETERS {
                    contentBounds: self.bounds,
                    geometricMask: ManuallyDrop::new(Some(mask)),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    ..Default::default()
                };
                self.device.PushLayer(&parameters, layer);
                self.draw(scene, opposite(theme));
                self.device.PopLayer();
                ManuallyDrop::drop(&mut parameters.geometricMask);
            }
            self.device.EndDraw(None, None)
        }
    }

    unsafe fn draw(&self, scene: &Scene<'_>, theme: Theme) {
        unsafe {
            self.fill(self.bounds, paper(theme));
            if let Sheet::Panel(panel) = scene.sheet {
                self.draw_panel(scene, panel, theme);
                return;
            }
            let secondary = gray(theme, 0x6B, 0x9A);
            let icons = if scene.active {
                gray(theme, 0x48, 0xC0)
            } else {
                gray(theme, 0x9A, 0x6E)
            };
            let strip = self.grid.snap(32.0);
            match scene.sheet {
                Sheet::Empty => {
                    let label = "Open a document";
                    let left = self.grid.snap(56.0);
                    let top = self.grid.snap(88.0);
                    let line = self.grid.snap(20.0);
                    if let Ok(layout) = self.text.CreateTextLayout(
                        &label.encode_utf16().collect::<Vec<_>>(),
                        self.body,
                        (self.bounds.right - left).max(1.0),
                        line,
                    ) {
                        let _ = layout.SetUnderline(
                            true,
                            DWRITE_TEXT_RANGE {
                                startPosition: 0,
                                length: label.len() as u32,
                            },
                        );
                        let mut metrics = DWRITE_TEXT_METRICS::default();
                        let _ = layout.GetMetrics(&mut metrics);
                        self.set(if scene.open_hover {
                            secondary
                        } else {
                            ink(theme)
                        });
                        self.device.DrawTextLayout(
                            point(left, top),
                            &layout,
                            self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        self.text(
                            "Ctrl+O",
                            self.body,
                            rect(
                                self.grid.snap(left + metrics.width + 12.0),
                                top,
                                self.bounds.right,
                                top + line,
                            ),
                            secondary,
                        );
                    }
                }
                Sheet::Pdf(page) => {
                    if let Some(bitmaps) = self.pdf {
                        let top = strip - self.grid.snap(scene.scroll);
                        let height = self.grid.snap(self.bounds.right * page.ratio);
                        self.clip_paper(strip);
                        self.device.DrawBitmap(
                            &bitmaps[usize::from(theme == Theme::Dark)],
                            Some(&rect(0.0, top, self.bounds.right, top + height)),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        self.device.PopAxisAlignedClip();
                    }
                }
                Sheet::Flow(..) => {
                    if let Some(flow) = self.flow {
                        self.clip_paper(strip);
                        self.set(ink(theme));
                        let top = strip + 64.0 - self.grid.snap(scene.scroll);
                        for paragraph in &flow.paragraphs {
                            let y = top + paragraph.y;
                            if y + paragraph.height >= strip && y < self.bounds.bottom {
                                self.device.DrawTextLayout(
                                    point(
                                        self.grid.snap(self.flow_margin + paragraph.x),
                                        self.grid.snap(y),
                                    ),
                                    &paragraph.layout,
                                    self.brush,
                                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                                );
                            }
                        }
                        self.device.PopAxisAlignedClip();
                    }
                }
                Sheet::Unreadable => self.text(
                    "This document can’t be read.",
                    self.body,
                    rect(56.0, 88.0, self.bounds.right, 108.0),
                    ink(theme),
                ),
                Sheet::Panel(_) => unreachable!(),
            }
            if scene.center == 56.0 {
                self.sidebar_icon(icons, paper(theme));
            }
            self.theme_icon(scene.center, theme, icons);
            self.caption(scene, theme, false);
            if scene.show_title {
                let name = if scene.name.is_empty() {
                    "Griffo"
                } else {
                    scene.name
                };
                let left = if scene.center == 56.0 { 84.0 } else { 56.0 };
                let position_right = self.bounds.right - self.grid.snap(166.0);
                let right = if matches!(scene.sheet, Sheet::Pdf(_) | Sheet::Flow(..)) {
                    position_right - 110.0
                } else {
                    self.grid.button_bounds(3).0 - 12.0
                };
                if right > left {
                    self.text(
                        name,
                        self.label,
                        rect(
                            self.grid.snap(left),
                            self.grid.snap(8.0),
                            right,
                            self.grid.snap(24.0),
                        ),
                        ink(theme),
                    );
                }
                if let Sheet::Pdf(page) = scene.sheet {
                    self.status(&format!("1 of {}", page.count), position_right, secondary);
                } else if matches!(scene.sheet, Sheet::Flow(..)) {
                    let percent = if self.max_scroll == 0.0 {
                        100.0
                    } else {
                        scene.scroll / self.max_scroll * 100.0
                    };
                    self.status(&format!("{percent:.0}%"), position_right, secondary);
                }
            }
        }
    }

    unsafe fn clip_paper(&self, strip: f32) {
        unsafe {
            self.device.PushAxisAlignedClip(
                &rect(0.0, strip, self.bounds.right, self.bounds.bottom),
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
        }
    }

    unsafe fn theme_icon(&self, center: f32, theme: Theme, icons: Rgb) {
        unsafe {
            let x = self.grid.snap(center);
            let y = self.grid.snap(16.0);
            self.set(icons);
            if theme == Theme::Light {
                self.device.SetTransform(&Matrix3x2::translation(x, y));
                self.device
                    .FillGeometry(self.moon, self.brush, None::<&ID2D1Brush>);
                self.device.SetTransform(&Matrix3x2::identity());
            } else {
                self.device.FillEllipse(&ellipse(x, y, 3.84), self.brush);
                for i in 0..8 {
                    let (dy, dx) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                    self.device.DrawLine(
                        point(x + 5.8 * dx, y + 5.8 * dy),
                        point(x + 7.4 * dx, y + 7.4 * dy),
                        self.brush,
                        1.4,
                        self.rounded,
                    );
                }
            }
        }
    }

    unsafe fn sidebar_icon(&self, icons: Rgb, background: Rgb) {
        let snap = |v| self.grid.snap(v);
        let radius = 2.2;
        let border = self.grid.stroke(1.0);
        let shape = |x, y, right, bottom, radius| D2D1_ROUNDED_RECT {
            rect: rect(x, y, right, bottom),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.set(icons);
            self.device.FillRoundedRectangle(
                &shape(snap(21.0), snap(10.0), snap(35.0), snap(22.0), radius),
                self.brush,
            );
            self.set(background);
            self.device.FillRoundedRectangle(
                &shape(
                    snap(26.0),
                    snap(10.0) + border,
                    snap(35.0) - border,
                    snap(22.0) - border,
                    1.0,
                ),
                self.brush,
            );
        }
    }

    unsafe fn caption(&self, scene: &Scene<'_>, theme: Theme, only_close: bool) {
        let weight = self.grid.stroke(1.0);
        let snap = |x| self.grid.snap(x);
        let low = |x| snap(x) + weight / 2.0;
        let high = |x| snap(x) - weight / 2.0;
        let icons = if scene.active {
            gray(theme, 0x1B, 0xE6)
        } else {
            gray(theme, 0x9A, 0x6E)
        };
        for (button, code) in [(1, HTCLOSE), (2, HTMAXBUTTON), (3, HTMINBUTTON)] {
            if only_close && code != HTCLOSE {
                continue;
            }
            let (left, right) = self.grid.button_bounds(button);
            let x = (left + right) / 2.0;
            let hover = scene.hover == Some(code as i32) && scene.active;
            unsafe {
                if hover {
                    let bg = if code == HTCLOSE {
                        if scene.pressed {
                            Rgb(200, 61, 47)
                        } else {
                            Rgb(196, 43, 28)
                        }
                    } else {
                        gray(theme, 0xF5, 0x28)
                    };
                    self.fill(rect(left, 0.0, right, snap(32.0)), bg);
                }
                self.set(if hover && code == HTCLOSE {
                    Rgb(255, 255, 255)
                } else {
                    icons
                });
                match code {
                    HTMINBUTTON => self.line(
                        point(snap(x - 5.0), low(16.0)),
                        point(snap(x + 5.0), low(16.0)),
                        weight,
                    ),
                    HTMAXBUTTON => {
                        let square = |dx: f32, dy: f32| D2D1_ROUNDED_RECT {
                            rect: rect(
                                low(x - 5.0 + dx),
                                low(11.0 + dy),
                                high(x + 5.0 + dx),
                                high(21.0 + dy),
                            ),
                            radiusX: 1.5,
                            radiusY: 1.5,
                        };
                        if scene.maximized {
                            self.device.DrawRoundedRectangle(
                                &square(2.0, -2.0),
                                self.brush,
                                weight,
                                None::<&ID2D1StrokeStyle>,
                            );
                            self.fill(
                                square(0.0, 0.0).rect,
                                if hover {
                                    gray(theme, 0xF5, 0x28)
                                } else {
                                    paper(theme)
                                },
                            );
                            self.set(icons);
                        }
                        self.device.DrawRoundedRectangle(
                            &square(0.0, 0.0),
                            self.brush,
                            weight,
                            None::<&ID2D1StrokeStyle>,
                        );
                    }
                    _ => {
                        self.line(
                            point(low(x - 5.0), low(11.0)),
                            point(high(x + 5.0), high(21.0)),
                            weight,
                        );
                        self.line(
                            point(low(x - 5.0), high(21.0)),
                            point(high(x + 5.0), low(11.0)),
                            weight,
                        );
                    }
                }
            }
        }
    }

    unsafe fn text(&self, text: &str, format: &IDWriteTextFormat, bounds: D2D_RECT_F, rgb: Rgb) {
        unsafe {
            self.set(rgb);
            self.device.DrawText(
                &text.encode_utf16().collect::<Vec<_>>(),
                format,
                &bounds,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    unsafe fn status(&self, text: &str, right: f32, rgb: Rgb) {
        unsafe {
            if let Ok(layout) = self.text.CreateTextLayout(
                &text.encode_utf16().collect::<Vec<_>>(),
                self.label,
                120.0,
                16.0,
            ) {
                let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.set(rgb);
                self.device.DrawTextLayout(
                    point(right - 120.0, self.grid.snap(8.0)),
                    &layout,
                    self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    }

    unsafe fn set(&self, rgb: Rgb) {
        unsafe { self.brush.SetColor(&color(rgb)) }
    }

    unsafe fn fill(&self, bounds: D2D_RECT_F, rgb: Rgb) {
        unsafe {
            self.set(rgb);
            self.device.FillRectangle(&bounds, self.brush);
        }
    }

    unsafe fn line(&self, start: Vector2, end: Vector2, weight: f32) {
        unsafe {
            self.device
                .DrawLine(start, end, self.brush, weight, None::<&ID2D1StrokeStyle>);
        }
    }
}

fn moon_geometry(factory: &ID2D1Factory) -> Result<ID2D1PathGeometry> {
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let start = point(-0.395, -6.188);
        sink.BeginFigure(start, D2D1_FIGURE_BEGIN_FILLED);
        for (end, radius, size, sweep) in [
            (
                point(6.161, 0.710),
                6.2,
                D2D1_ARC_SIZE_LARGE,
                D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            ),
            (
                start,
                5.0,
                D2D1_ARC_SIZE_SMALL,
                D2D1_SWEEP_DIRECTION_CLOCKWISE,
            ),
        ] {
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: end,
                size: D2D_SIZE_F {
                    width: radius,
                    height: radius,
                },
                rotationAngle: 0.0,
                sweepDirection: sweep,
                arcSize: size,
            });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(path)
    }
}

pub(super) fn system_dark() -> bool {
    let mut light = 1u32;
    let mut len = size_of::<u32>() as u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut light).cast()),
            Some(&mut len),
        );
    }
    light == 0
}

fn word_layout(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    text: &str,
    width: f32,
    bold: bool,
) -> Result<(IDWriteTextLayout, f32)> {
    let text: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let layout = factory.CreateTextLayout(&text, format, width.max(1.0), 20.0)?;
        if bold {
            layout.SetFontWeight(
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: text.len() as u32,
                },
            )?;
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        Ok((layout, metrics.width))
    }
}

unsafe fn text_format(factory: &IDWriteFactory, size: f32) -> Result<IDWriteTextFormat> {
    unsafe {
        let format = factory.CreateTextFormat(
            w!("Segoe UI Variable Text"),
            None::<&IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(format)
    }
}

fn gray(theme: Theme, light: u8, dark: u8) -> Rgb {
    let v = if theme == Theme::Light { light } else { dark };
    Rgb(v, v, v)
}

fn color(Rgb(r, g, b): Rgb) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn ellipse(x: f32, y: f32, radius: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point: point(x, y),
        radiusX: radius,
        radiusY: radius,
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, HDC, HGDIOBJ, SelectObject,
        },
    };

    #[test]
    #[ignore = "requires a Windows desktop slot, locked notices, and synthetic fixtures"]
    fn windows_client_capture() {
        use super::super::settings::{Control, Page, Panel};
        use super::super::{State, create_window, resize_window};
        use std::{cell::RefCell, path::PathBuf};
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

        let directory = PathBuf::from(
            std::env::var_os("GRIFFO_NATIVE_FIXTURES")
                .expect("set GRIFFO_NATIVE_FIXTURES to the synthetic fixture directory"),
        );
        let state = RefCell::new(State::new().unwrap());
        let hwnd = create_window(&state).unwrap();
        for &theme in &[Theme::Light, Theme::Dark] {
            let (w, h) = state.borrow().initial_size();
            resize_window(hwnd, Grid::read(hwnd), w, h);
            let grid = Grid::read(hwnd);
            let canvas = Canvas::new(grid);
            state.borrow_mut().theme = theme;
            state.borrow().print(canvas.dc, grid, false).unwrap();
            std::fs::write(
                directory.join(format!("empty-{theme:?}.bmp")),
                path_bmp(canvas.pixels((grid.width * grid.height) as usize), grid),
            )
            .unwrap();
        }
        for suffix in ["pdf", "docx", "rtf", "md", "txt"] {
            let grid = Grid::read(hwnd);
            state
                .borrow_mut()
                .load(&directory.join(format!("Sample.{suffix}")), grid);
            assert!(
                matches!(state.borrow().sheet, Sheet::Pdf(_) | Sheet::Flow(..)),
                "{suffix} did not load"
            );
            let (w, h) = state.borrow().initial_size();
            resize_window(hwnd, grid, w, h);
            let grid = Grid::read(hwnd);
            let canvas = Canvas::new(grid);
            let themes: &[Theme] = if matches!(suffix, "pdf" | "docx") {
                &[Theme::Light, Theme::Dark]
            } else {
                &[Theme::Light]
            };
            for &theme in themes {
                state.borrow_mut().theme = theme;
                state.borrow_mut().paint(hwnd, grid, false);
                state.borrow().print(canvas.dc, grid, false).unwrap();
                let pixels = canvas.pixels((grid.width * grid.height) as usize);
                let background = match theme {
                    Theme::Light => 0xFFFFFF,
                    Theme::Dark => 0x1A1A1A,
                };
                assert_eq!(
                    pixels[(grid.px(56.0) * grid.width + 40) as usize] & 0xFFFFFF,
                    background
                );
                let mut ink = 0;
                for y in grid.px(90.0)..grid.px(320.0) {
                    for x in grid.px(55.0)..grid.width - 16 {
                        ink += usize::from(
                            pixels[(y * grid.width + x) as usize] & 0xFFFFFF != background,
                        );
                    }
                }
                assert!(ink > 200, "{suffix} {theme:?} has no text: {ink} pixels");
                if matches!(suffix, "pdf" | "docx") {
                    let path = directory.join(format!("{suffix}-{theme:?}.bmp"));
                    let bytes = path_bmp(pixels, grid);
                    std::fs::write(path, bytes).unwrap();
                }
                if suffix == "pdf" {
                    for (name, hover, pressed, active) in [
                        ("caption-maximize", Some(HTMAXBUTTON as i32), false, true),
                        ("caption-close-hover", Some(HTCLOSE as i32), false, true),
                        ("caption-close-pressed", Some(HTCLOSE as i32), true, true),
                        ("caption-inactive", None, false, false),
                    ] {
                        {
                            let mut state = state.borrow_mut();
                            state.hover = hover;
                            state.pressed = pressed;
                            state.active = active;
                            state.show_title = hover.is_some();
                        }
                        state.borrow().print(canvas.dc, grid, false).unwrap();
                        std::fs::write(
                            directory.join(format!("{name}-{theme:?}.bmp")),
                            path_bmp(canvas.pixels((grid.width * grid.height) as usize), grid),
                        )
                        .unwrap();
                    }
                    let mut state = state.borrow_mut();
                    state.active = true;
                    state.hover = None;
                    state.pressed = false;
                }
                println!(
                    "{suffix} {theme:?}: {}x{} at {} DPI, {ink} distinct pixels",
                    grid.width, grid.height, grid.dpi
                );
            }
        }
        let mut panel = Panel::new(0, false);
        assert!(panel.notices.len() > 50);
        assert_eq!(panel.notices[0].name, "Griffo");
        assert!(panel.notices.iter().any(|notice| notice.name == "windows"));
        assert!(!panel.notices.iter().any(|notice| notice.name == "objc2"));
        for &theme in &[Theme::Light, Theme::Dark] {
            for (name, page) in [
                ("settings", Page::Settings),
                ("settings-motion", Page::Settings),
                ("about", Page::About),
                ("licenses", Page::Licenses),
                ("license-open", Page::Licenses),
                ("license-arrayvec", Page::Licenses),
            ] {
                panel.page(page);
                panel.reduce_motion = name == "settings-motion";
                if name == "license-open" {
                    let content = panel.notice_text(0).unwrap();
                    assert!(content.contains("Permission is hereby granted"));
                    panel.expanded = Some(state.borrow().painter.notice(0, &content).unwrap());
                }
                if name == "license-arrayvec" {
                    let index = panel
                        .notices
                        .iter()
                        .position(|notice| notice.name == "arrayvec")
                        .unwrap();
                    let content = panel.notice_text(index).unwrap();
                    panel.expanded = Some(state.borrow().painter.notice(index, &content).unwrap());
                    panel.focus = Some(Control::Notice(index));
                }
                resize_window(hwnd, Grid::read(hwnd), 492.0, panel.height());
                let grid = Grid::read(hwnd);
                let canvas = Canvas::new(grid);
                {
                    let mut state = state.borrow_mut();
                    state.theme = theme;
                    state.sheet = Sheet::Panel(panel);
                    state.print(canvas.dc, grid, false).unwrap();
                    let Sheet::Panel(returned) = std::mem::replace(&mut state.sheet, Sheet::Empty)
                    else {
                        unreachable!();
                    };
                    panel = returned;
                }
                let pixels = canvas.pixels((grid.width * grid.height) as usize);
                assert!(pixels.windows(2).any(|pair| pair[0] != pair[1]));
                std::fs::write(
                    directory.join(format!("{name}-{theme:?}.bmp")),
                    path_bmp(pixels, grid),
                )
                .unwrap();
            }
        }
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    fn path_bmp(pixels: &[u32], grid: Grid) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(54 + pixels.len() * 4);
        bytes.extend(b"BM");
        for value in [
            (54 + pixels.len() * 4) as i32,
            0,
            54,
            40,
            grid.width,
            -grid.height,
        ] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(32u16.to_le_bytes());
        bytes.extend([0u8; 24]);
        for pixel in pixels {
            bytes.extend((pixel | 0xFF000000).to_le_bytes());
        }
        bytes
    }

    struct Canvas {
        dc: HDC,
        bitmap: HGDIOBJ,
        previous: HGDIOBJ,
        bits: *const u32,
    }

    impl Canvas {
        fn new(grid: Grid) -> Self {
            unsafe {
                let dc = CreateCompatibleDC(None);
                assert!(!dc.is_invalid());
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: grid.width,
                        biHeight: -grid.height,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                    .unwrap()
                    .into();
                let previous = SelectObject(dc, bitmap);
                assert!(!previous.is_invalid());
                Self {
                    dc,
                    bitmap,
                    previous,
                    bits: bits.cast(),
                }
            }
        }

        fn pixels(&self, len: usize) -> &[u32] {
            unsafe {
                let _ = GdiFlush();
                std::slice::from_raw_parts(self.bits, len)
            }
        }
    }

    impl Drop for Canvas {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, self.previous);
                let _ = DeleteObject(self.bitmap);
                let _ = DeleteDC(self.dc);
            }
        }
    }

    #[test]
    fn windows_reveal_preserves_pixels_on_both_sides_of_the_circle() {
        let painter = Painter::new().unwrap();
        for dpi in [96, 120, 144, 192] {
            let grid = Grid {
                width: 680 * dpi as i32 / 96,
                height: 912 * dpi as i32 / 96,
                dpi,
            };
            let canvas = Canvas::new(grid);
            let bounds = rect(0.0, 0.0, 680.0, 912.0);
            let center = 28.0;
            let scene = Scene {
                sheet: &Sheet::Empty,
                name: "",
                center,
                active: true,
                hover: None,
                pressed: false,
                show_title: false,
                open_hover: false,
                maximized: false,
                scroll: 0.0,
            };
            let device = unsafe {
                let device = painter
                    .factory
                    .CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_IGNORE,
                        },
                        dpiX: dpi as f32,
                        dpiY: dpi as f32,
                        ..Default::default()
                    })
                    .unwrap();
                device
                    .BindDC(
                        canvas.dc,
                        &RECT {
                            right: grid.width,
                            bottom: grid.height,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                device
            };
            let (brush, layer) = unsafe {
                (
                    device
                        .CreateSolidColorBrush(&color(paper(Theme::Light)), None)
                        .unwrap(),
                    device.CreateLayer(None).unwrap(),
                )
            };
            let frame = SheetPaint {
                device: &device,
                brush: &brush,
                pdf: None,
                text: &painter.text,
                label: &painter.label,
                body: &painter.body,
                moon: &painter.moon,
                rounded: &painter.rounded,
                grid,
                bounds,
                flow: None,
                flow_margin: 0.0,
                max_scroll: 0.0,
            };
            let width = grid.width as usize;
            let len = width * grid.height as usize;
            let render = |theme, fraction| {
                frame
                    .frame(&painter.factory, &layer, &scene, theme, fraction)
                    .unwrap();
                canvas.pixels(len)
            };
            for theme in [Theme::Light, Theme::Dark] {
                let old = render(theme, 0.0).to_vec();
                let new = render(theme, 1.0).to_vec();
                for fraction in [0.10, 0.25, 0.50, 0.75, 0.90, 0.98] {
                    let pixels = render(theme, fraction);
                    let radius = grid.radius(center, fraction) * grid.scale();
                    let inner = (radius - 2.0).powi(2);
                    let outer = (radius + 2.0).powi(2);
                    let mut samples = [0; 2];
                    for (index, &pixel) in pixels.iter().enumerate() {
                        let (x, y) = (index % width, index / width);
                        let distance = (x as f32 + 0.5 - grid.px(center) as f32).powi(2)
                            + (y as f32 + 0.5 - grid.px(16.0) as f32).powi(2);
                        let side = if distance > outer {
                            0
                        } else if distance < inner {
                            1
                        } else {
                            continue;
                        };
                        let before = old[index] & 0x00FF_FFFF;
                        let after = new[index] & 0x00FF_FFFF;
                        samples[side] += usize::from(before != after);
                        assert_eq!(
                            pixel & 0x00FF_FFFF,
                            if side == 0 { before } else { after },
                            "{theme:?} dpi={dpi}, phase={fraction}, pixel ({x},{y})"
                        );
                    }
                    assert!(samples.iter().all(|count| *count > 0));
                }
            }
        }
    }
}
mod panel;
