use std::{
    cell::RefCell,
    mem::{ManuallyDrop, size_of},
};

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
    core::{IUnknown, Interface, PCWSTR, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::{
    colors::{Marks, Prefs, Rgb, ink, paper},
    document::{PageRect, Raster, Theme, flow::Token},
    reader::{selection::line_rects, worker::RenderKey},
};

use super::{
    Grid, Sheet,
    contrast::{Contrast, Role},
    find,
    flow::{self, FlowLayout},
    menu::{Commands, Menu},
    opposite,
    sidebar::{Hit, Sidebar, Tab},
    text_hit,
};

mod commands;
mod math;
mod open_error;
mod picture;

pub(super) struct Scene<'a> {
    pub sheet: &'a Sheet,
    pub name: &'a str,
    pub note: &'a str,
    pub unsaved: bool,
    pub commands: Commands,
    pub center: f32,
    pub active: bool,
    pub hover: Option<i32>,
    pub pressed: bool,
    pub open_hover: bool,
    pub maximized: bool,
    pub scroll: f32,
    pub sidebar: &'a Sidebar,
    pub find: Option<&'a find::Bar>,
    pub menu: Option<&'a Menu>,
    pub selection: Option<&'a super::selection::Selection>,
    pub colors: Prefs,
    pub contrast: Option<Contrast>,
    pub keyboard_focus: Option<[f32; 4]>,
    pub title_alpha: f64,
    pub caption_alpha: Option<[f64; 3]>,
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
    code_font: Option<flow::CodeFont>,
    math_glyphs: RefCell<Vec<Option<ID2D1PathGeometry>>>,
}

struct Target {
    hwnd: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    layer: ID2D1Layer,
    pdf: Vec<(RenderKey, ID2D1Bitmap)>,
    thumbs: Vec<(RenderKey, ID2D1Bitmap)>,
    pictures: RefCell<picture::Cache>,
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
                code_font: None,
                math_glyphs: RefCell::default(),
            })
        }
    }

    pub fn reset_document(&mut self) {
        self.reset_flow();
        if let Some(target) = self.target.as_mut() {
            target.pdf.clear();
            target.thumbs.clear();
            *target.pictures.get_mut() = picture::Cache::default();
        }
    }

    pub fn reset_flow(&mut self) {
        self.flow = None;
    }

    pub fn reset_target(&mut self) {
        self.target = None;
    }

    pub fn title_width(&self, name: &str, note: &str, available: f32) -> f32 {
        let note = measure(&self.text, &self.label, note, false);
        shorten(&self.text, &self.label, name, available - ARROW - note).1 + ARROW + note
    }

    pub fn number_width(&self, slot: usize, bold: bool) -> f32 {
        measure(&self.text, &self.label, &(slot + 1).to_string(), bold)
    }

    pub fn find_ime_x(&self, bar: &find::Bar, (left, right): (f32, f32)) -> f32 {
        find_layout(&self.text, &self.body, bar, right - left)
            .map_or(left, |(_, offset, x)| left + x - offset)
    }

    pub fn choice_words(&self, panel: &super::settings::Panel) -> Vec<super::settings::ChoiceWord> {
        super::settings::choice_words(panel, |label, selected| {
            word_layout(&self.text, &self.body, label, 464.0, selected)
                .map_or(0.0, |(_, width)| width)
        })
    }

    pub fn set_ui_font(&mut self, family: &str) {
        let (label, body) = unsafe {
            (
                font_format(&self.text, 12.0, family),
                font_format(&self.text, 14.0, family),
            )
        };
        if let (Ok(label), Ok(body)) = (label, body) {
            self.label = label;
            self.body = body;
        }
    }

    pub fn font_names(&self) -> Vec<String> {
        unsafe {
            let mut collection = None;
            if self
                .text
                .GetSystemFontCollection(&mut collection, false)
                .is_err()
            {
                return Vec::new();
            }
            let Some(collection) = collection else {
                return Vec::new();
            };
            let mut names = (0..collection.GetFontFamilyCount())
                .filter_map(|index| {
                    let family = collection.GetFontFamily(index).ok()?;
                    let font = family
                        .GetFirstMatchingFont(
                            DWRITE_FONT_WEIGHT_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            DWRITE_FONT_STYLE_NORMAL,
                        )
                        .ok()?;
                    if !crate::fonts::needed().all(|ch| {
                        font.HasCharacter(ch as u32)
                            .is_ok_and(|result| result.as_bool())
                    }) {
                        return None;
                    }
                    let names = family.GetFamilyNames().ok()?;
                    let mut preferred = 0;
                    let mut exists = windows::core::BOOL(0);
                    let _ = names.FindLocaleName(w!("en-us"), &mut preferred, &mut exists);
                    if !exists.as_bool() {
                        preferred = 0;
                    }
                    let len = names.GetStringLength(preferred).ok()? as usize;
                    let mut name = vec![0; len + 1];
                    names.GetString(preferred, &mut name).ok()?;
                    String::from_utf16(&name[..len]).ok()
                })
                .collect::<Vec<_>>();
            names.sort_unstable_by_key(|name| name.to_lowercase());
            names.dedup();
            names
        }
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

    pub fn prepare_flow(&mut self, sheet: &Sheet, grid: Grid) -> Result<()> {
        if let Sheet::Flow(doc, _, kind) = sheet {
            let margin = if doc.code {
                grid.snap(flow::CODE_MARGIN)
            } else {
                flow_margin(grid)
            };
            let width = (grid.dip(grid.width) - 2.0 * margin).max(1.0);
            if self
                .flow
                .as_ref()
                .is_none_or(|(before, _)| *before != width)
            {
                if (doc.code || *kind == flow::Kind::Markdown) && self.code_font.is_none() {
                    self.code_font = flow::CodeFont::new(&self.text).ok();
                }
                self.flow = Some((
                    width,
                    flow::layout(&self.text, doc, width, self.code_font.as_ref(), *kind)?,
                ));
            }
        }
        Ok(())
    }

    pub fn flow(&self) -> Option<&FlowLayout> {
        self.flow.as_ref().map(|(_, flow)| flow)
    }

    pub fn find_caret(&self, bar: &find::Bar, (left, right): (f32, f32), x: f32) -> usize {
        let Ok((layout, offset, _)) = find_layout(&self.text, &self.body, bar, right - left) else {
            return bar.query.len();
        };
        let mut metric = DWRITE_HIT_TEST_METRICS::default();
        let mut trailing = windows::core::BOOL(0);
        let mut inside = windows::core::BOOL(0);
        unsafe {
            let _ = layout.HitTestPoint(
                x - left + offset,
                10.0,
                &mut trailing,
                &mut inside,
                &mut metric,
            );
        }
        (metric.textPosition + if trailing.as_bool() { metric.length } else { 0 }) as usize
    }

    pub fn prepare_outline(
        &self,
        sidebar: &mut Sidebar,
        grid: Grid,
        current: usize,
        pdf: bool,
        slot_of: impl Fn(usize) -> Option<usize>,
    ) {
        let _ = sidebar.prepare_outline(&self.text, &self.body, grid, current, pdf, slot_of);
    }

    pub fn paint(
        &mut self,
        hwnd: HWND,
        grid: Grid,
        scene: Scene<'_>,
        theme: Theme,
        phase: f32,
    ) -> Result<f32> {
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
            bitmaps(
                &target.hwnd,
                &scene,
                grid,
                &mut target.pdf,
                &mut target.thumbs,
            )?;
            let target = self.target.as_ref().unwrap();
            let surface = Surface {
                device: &target.hwnd,
                brush: &target.brush,
                layer: &target.layer,
                pdf: &target.pdf,
                thumbs: &target.thumbs,
                pictures: &target.pictures,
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
            let mut pdf = Vec::new();
            let mut thumbs = Vec::new();
            bitmaps(&device, &scene, grid, &mut pdf, &mut thumbs)?;
            self.render(
                Surface {
                    device: &device,
                    brush: &brush,
                    layer: &layer,
                    pdf: &pdf,
                    thumbs: &thumbs,
                    pictures: &RefCell::default(),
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
            Sheet::Pdf(pdf) => grid.snap(pdf.layout.height as f32),
            Sheet::Flow(..) => flow.map_or(0.0, |flow| flow.height + 2.0 * flow.padding()),
            _ => 0.0,
        };
        let max_scroll = (content_height - (bounds.bottom - grid.snap(32.0))).max(0.0);
        let max_scroll = flow.map_or(max_scroll, |flow| max_scroll.max(flow.last_destination()));
        scene.scroll = scene.scroll.min(max_scroll);
        let paper = SheetPaint {
            device: surface.device,
            brush: surface.brush,
            pdf: surface.pdf,
            thumbs: surface.thumbs,
            pictures: surface.pictures,
            text: &self.text,
            label: &self.label,
            body: &self.body,
            moon: &self.moon,
            rounded: &self.rounded,
            grid,
            contrast: scene.contrast,
            bounds,
            flow,
            math_glyphs: &self.math_glyphs,
            flow_margin: flow.map_or(0.0, |flow| flow.margin(scene.sidebar.body_grid(grid))),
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
                pdf: Vec::new(),
                thumbs: Vec::new(),
                pictures: RefCell::default(),
                size,
            })
        }
    }
}

fn find_layout(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    bar: &find::Bar,
    width: f32,
) -> Result<(IDWriteTextLayout, f32, f32)> {
    unsafe {
        let selection = bar.selection();
        let (query, caret) = if bar.composing.is_empty() {
            (std::borrow::Cow::Borrowed(bar.query.as_slice()), bar.caret)
        } else {
            let mut query = bar.query.clone();
            query.splice(selection.clone(), bar.composing.iter().copied());
            (
                std::borrow::Cow::Owned(query),
                selection.start + bar.composing.len(),
            )
        };
        let layout = factory.CreateTextLayout(&query, format, width.max(1.0), 20.0)?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        if !bar.composing.is_empty() {
            layout.SetUnderline(
                true,
                DWRITE_TEXT_RANGE {
                    startPosition: selection.start as u32,
                    length: bar.composing.len() as u32,
                },
            )?;
        }
        let mut x = 0.0;
        let mut y = 0.0;
        let _ = layout.HitTestTextPosition(
            caret as u32,
            false,
            &mut x,
            &mut y,
            &mut DWRITE_HIT_TEST_METRICS::default(),
        );
        Ok((layout, (x + 3.0 - width).max(0.0), x))
    }
}

pub(super) fn flow_margin(grid: Grid) -> f32 {
    grid.snap(((grid.dip(grid.width) - 576.0) * 0.5).clamp(24.0, 92.0))
}

fn bitmaps(
    device: &ID2D1RenderTarget,
    scene: &Scene<'_>,
    grid: Grid,
    bitmaps: &mut Vec<(RenderKey, ID2D1Bitmap)>,
    thumbs: &mut Vec<(RenderKey, ID2D1Bitmap)>,
) -> Result<()> {
    let Sheet::Pdf(pdf) = scene.sheet else {
        bitmaps.clear();
        thumbs.clear();
        return Ok(());
    };
    let sources = pdf.sources(scene.sidebar.body_grid(grid), scene.scroll);
    sync_bitmaps(device, sources, scene.contrast, bitmaps)?;
    let sources = scene
        .sidebar
        .thumbnails(grid, pdf.layout.len(), |slot| pdf.layout.page(slot));
    sync_bitmaps(device, sources, scene.contrast, thumbs)
}

fn sync_bitmaps(
    device: &ID2D1RenderTarget,
    sources: Vec<(RenderKey, &Raster)>,
    contrast: Option<Contrast>,
    bitmaps: &mut Vec<(RenderKey, ID2D1Bitmap)>,
) -> Result<()> {
    bitmaps.retain(|(key, _)| sources.iter().any(|(wanted, _)| key == wanted));
    for (key, raster) in sources {
        if !bitmaps.iter().any(|(existing, _)| *existing == key) {
            bitmaps.push((key, upload(device, raster, contrast)?));
        }
    }
    Ok(())
}

fn upload(
    device: &ID2D1RenderTarget,
    raster: &Raster,
    contrast: Option<Contrast>,
) -> Result<ID2D1Bitmap> {
    let mut bgra = raster.rgba.clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    if let Some(colors) = contrast {
        colors.recolor(&mut bgra);
    }
    upload_bgra(device, raster.width, raster.height, &bgra)
}

fn upload_bgra(
    device: &ID2D1RenderTarget,
    width: usize,
    height: usize,
    pixels: &[u8],
) -> Result<ID2D1Bitmap> {
    unsafe {
        device.CreateBitmap(
            D2D_SIZE_U {
                width: width as u32,
                height: height as u32,
            },
            Some(pixels.as_ptr().cast()),
            width as u32 * 4,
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
    pdf: &'a [(RenderKey, ID2D1Bitmap)],
    thumbs: &'a [(RenderKey, ID2D1Bitmap)],
    pictures: &'a RefCell<picture::Cache>,
}

struct SheetPaint<'a> {
    device: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    pdf: &'a [(RenderKey, ID2D1Bitmap)],
    thumbs: &'a [(RenderKey, ID2D1Bitmap)],
    pictures: &'a RefCell<picture::Cache>,
    text: &'a IDWriteFactory,
    label: &'a IDWriteTextFormat,
    body: &'a IDWriteTextFormat,
    moon: &'a ID2D1PathGeometry,
    rounded: &'a ID2D1StrokeStyle,
    grid: Grid,
    contrast: Option<Contrast>,
    bounds: D2D_RECT_F,
    flow: Option<&'a FlowLayout>,
    math_glyphs: &'a RefCell<Vec<Option<ID2D1PathGeometry>>>,
    flow_margin: f32,
    max_scroll: f32,
}

impl SheetPaint<'_> {
    fn paper(&self, theme: Theme) -> Rgb {
        self.contrast.map_or(paper(theme), |colors| colors.paper)
    }

    fn ink(&self, theme: Theme) -> Rgb {
        self.contrast.map_or(ink(theme), |colors| colors.text)
    }

    fn tone(&self, theme: Theme, role: Role, light: u8, dark: u8) -> Rgb {
        let value = if theme == Theme::Light { light } else { dark };
        self.contrast
            .map_or(Rgb(value, value, value), |colors| colors.role(role))
    }

    fn marks(&self, colors: &Prefs, theme: Theme) -> Marks {
        self.contrast
            .map_or_else(|| colors.marks(theme), |colors| colors.marks())
    }

    fn on_highlight(&self, normal: Rgb) -> Rgb {
        self.contrast.map_or(normal, |colors| colors.highlight_text)
    }

    unsafe fn selected_text(
        &self,
        layout: &IDWriteTextLayout,
        range: std::ops::Range<usize>,
        (x, y): (f32, f32),
        marks: Marks,
    ) {
        for mark in text_hit::rects(layout, range, x, y) {
            let bounds = rect(
                mark.left,
                mark.top,
                mark.left + mark.width,
                mark.top + mark.height,
            );
            unsafe {
                self.fill(bounds, marks.select);
                self.device
                    .PushAxisAlignedClip(&bounds, D2D1_ANTIALIAS_MODE_ALIASED);
                self.set(marks.select_ink);
                self.device.DrawTextLayout(
                    point(x, y),
                    layout,
                    self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                self.device.PopAxisAlignedClip();
            }
        }
    }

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
            self.draw(factory, scene, base);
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
                self.draw(factory, scene, opposite(theme));
                self.device.PopLayer();
                ManuallyDrop::drop(&mut parameters.geometricMask);
            }
            self.device.EndDraw(None, None)
        }
    }

    unsafe fn draw(&self, factory: &ID2D1Factory, scene: &Scene<'_>, theme: Theme) {
        unsafe {
            self.fill(self.bounds, self.paper(theme));
            if let Sheet::Panel(panel) = scene.sheet {
                self.draw_panel(scene, panel, theme);
                return;
            }
            let secondary = self.tone(theme, Role::Text, 0x6B, 0x9A);
            let icons = if scene.active {
                self.tone(theme, Role::Button, 0x48, 0xC0)
            } else {
                self.tone(theme, Role::Disabled, 0x9A, 0x6E)
            };
            let strip = self.grid.snap(32.0);
            let body_left = self.grid.snap(scene.sidebar.width(self.grid));
            let marks = self.marks(&scene.colors, theme);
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
                            self.ink(theme)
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
                Sheet::Pdf(pdf) => {
                    self.clip_paper(strip);
                    let offset = strip - scene.scroll;
                    let body = scene.sidebar.body_grid(self.grid);
                    let paper_left = body_left + pdf.horizontal_offset(body);
                    for slot in pdf.visible(body, scene.scroll) {
                        let frame = pdf.layout.frame(slot);
                        let top = self.grid.snap(offset + frame.y as f32);
                        let bottom = self.grid.snap(offset + (frame.y + frame.height) as f32);
                        let page = pdf.layout.page(slot).index;
                        let image = pdf.layout.image_frame(slot, true);
                        let scale = (image.width / pdf.layout.page(slot).width) as f32;
                        if let Some((key, bitmap)) = self
                            .pdf
                            .iter()
                            .find(|(key, _)| key.page == page && key.theme == theme)
                        {
                            let page_clip = rect(
                                body_left.max(paper_left),
                                top,
                                self.bounds.right.min(paper_left + pdf.layout.width as f32),
                                bottom,
                            );
                            let destination = rect(
                                self.grid.snap(paper_left + image.x as f32),
                                self.grid.snap(offset + image.y as f32),
                                self.grid.snap(paper_left + (image.x + image.width) as f32),
                                self.grid.snap(offset + (image.y + image.height) as f32),
                            );
                            self.device
                                .PushAxisAlignedClip(&page_clip, D2D1_ANTIALIAS_MODE_ALIASED);
                            self.device.DrawBitmap(
                                bitmap,
                                Some(&destination),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                            if (scene.find.is_some() || scene.selection.is_some())
                                && let Some(raster) = pdf.raster(*key)
                            {
                                let recolor = |mark: PageRect, active| {
                                    let left = destination.left + mark.x as f32 * scale;
                                    let y = destination.top + mark.y as f32 * scale;
                                    self.recolor_pdf(
                                        raster,
                                        destination,
                                        page_clip,
                                        rect(
                                            left - 1.0,
                                            y - 1.0,
                                            left + mark.width as f32 * scale + 1.0,
                                            y + mark.height as f32 * scale + 1.0,
                                        ),
                                        theme,
                                        marks,
                                        active,
                                    );
                                };
                                if let Some(selection) = scene.selection {
                                    for mark in selection.pdf_rects(page) {
                                        recolor(mark, false);
                                    }
                                }
                                if let Some(find) = scene.find.and_then(|bar| bar.pdf.as_ref()) {
                                    for (index, hit) in find.on_page(page).iter().enumerate() {
                                        for mark in line_rects(hit.rects.iter().copied()) {
                                            recolor(mark, find.current == Some((page, index)));
                                        }
                                    }
                                }
                            }
                            self.device.PopAxisAlignedClip();
                        }
                        if slot + 1 < pdf.layout.len() {
                            self.fill(
                                rect(
                                    body_left.max(paper_left),
                                    bottom,
                                    self.bounds.right.min(paper_left + pdf.layout.width as f32),
                                    bottom + self.grid.stroke(1.0),
                                ),
                                self.tone(theme, Role::Text, 0xE6, 0x33),
                            );
                        }
                    }
                    self.device.PopAxisAlignedClip();
                }
                Sheet::Flow(..) => {
                    if let Some(flow) = self.flow {
                        let markdown = flow.kind == flow::Kind::Markdown;
                        let palette = if self.contrast.is_none() && (flow.code || markdown) {
                            [
                                Token::Text,
                                Token::Comment,
                                Token::String,
                                Token::Number,
                                Token::Keyword,
                                Token::Name,
                            ]
                            .into_iter()
                            .map(|token| {
                                self.device.CreateSolidColorBrush(
                                    &color(crate::colors::code(token, theme)),
                                    None,
                                )
                            })
                            .collect::<Result<Vec<_>>>()
                            .ok()
                        } else {
                            None
                        };
                        let muted = if markdown {
                            self.device
                                .CreateSolidColorBrush(&color(secondary), None)
                                .ok()
                        } else {
                            None
                        };
                        self.clip_paper(strip);
                        let top = strip + flow.padding() - self.grid.snap(scene.scroll);
                        let origin = body_left + self.flow_margin;
                        if !flow.cells.is_empty() {
                            self.set(self.tone(theme, Role::Text, 0xD4, 0x4F));
                            for cell in &flow.cells {
                                let (y, bottom) = (top + cell.y, top + cell.y + cell.height);
                                if bottom >= strip && y < self.bounds.bottom {
                                    let x = origin + cell.x;
                                    self.device.DrawRectangle(
                                        &rect(x, y, x + cell.width, bottom),
                                        self.brush,
                                        self.grid.stroke(1.0),
                                        None::<&ID2D1StrokeStyle>,
                                    );
                                }
                            }
                        }
                        for index in flow.visible(strip - top, self.bounds.bottom - top) {
                            let paragraph = &flow.paragraphs[index];
                            let y = top + paragraph.y;
                            if y + paragraph.height < strip {
                                continue;
                            }
                            let x = self.grid.snap(origin + paragraph.x);
                            let y = self.grid.snap(y);
                            let normal = if palette.is_some() && paragraph.code {
                                crate::colors::code(Token::Text, theme)
                            } else {
                                self.ink(theme)
                            };
                            self.set(normal);
                            if let Some(brushes) = &palette {
                                for &(range, token) in &paragraph.tokens {
                                    let _ = paragraph
                                        .layout
                                        .SetDrawingEffect(&brushes[token as usize], range);
                                }
                            }
                            if let Some(brush) = &muted {
                                for &range in &paragraph.muted {
                                    let _ = paragraph.layout.SetDrawingEffect(brush, range);
                                }
                            }
                            self.device.DrawTextLayout(
                                point(x, y),
                                &paragraph.layout,
                                self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                            for formula in &paragraph.formulas {
                                self.draw_formula(factory, formula, x, y, theme, None);
                            }
                            for picture in &paragraph.pictures {
                                let left = x + picture.x;
                                let top = y + picture.y;
                                let bounds =
                                    rect(left, top, left + picture.width, top + picture.height);
                                if bounds.bottom <= strip
                                    || top >= self.bounds.bottom
                                    || bounds.right <= body_left
                                    || left >= self.bounds.right
                                {
                                    continue;
                                }
                                if let Some(bitmap) = self.pictures.borrow_mut().get(
                                    self.device,
                                    picture,
                                    self.grid.scale(),
                                ) {
                                    self.device.DrawBitmap(
                                        &bitmap,
                                        Some(&bounds),
                                        1.0,
                                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                        None,
                                    );
                                } else {
                                    self.set(secondary);
                                    self.device.DrawText(
                                        &paragraph.text[picture.source.clone()],
                                        self.body,
                                        &bounds,
                                        self.brush,
                                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                        DWRITE_MEASURING_MODE_NATURAL,
                                    );
                                }
                            }
                            if !paragraph.tokens.is_empty() || !paragraph.muted.is_empty() {
                                let _ = paragraph.layout.SetDrawingEffect(
                                    None::<&IUnknown>,
                                    DWRITE_TEXT_RANGE {
                                        startPosition: 0,
                                        length: paragraph.display_length(),
                                    },
                                );
                            }
                            let recolor = |range: std::ops::Range<usize>, current| {
                                for mark in paragraph.rects(range.clone(), x, y) {
                                    let bounds = rect(
                                        mark.left,
                                        mark.top,
                                        mark.left + mark.width,
                                        mark.top + mark.height,
                                    );
                                    let back = if current { marks.accent } else { marks.select };
                                    let fore = if current {
                                        self.paper(theme)
                                    } else if paragraph.code && palette.is_some() {
                                        normal
                                    } else {
                                        marks.select_ink
                                    };
                                    if !mark.isText.as_bool() && !paragraph.pictures.is_empty() {
                                        self.brush.SetOpacity(0.38);
                                        self.fill(bounds, back);
                                        self.brush.SetOpacity(1.0);
                                    } else {
                                        self.fill(bounds, back);
                                    }
                                    self.device
                                        .PushAxisAlignedClip(&bounds, D2D1_ANTIALIAS_MODE_ALIASED);
                                    self.set(fore);
                                    self.device.DrawTextLayout(
                                        point(x, y),
                                        &paragraph.layout,
                                        self.brush,
                                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                                    );
                                    for formula in paragraph.formulas.iter().filter(|formula| {
                                        range.start < formula.source.end
                                            && formula.source.start < range.end
                                    }) {
                                        self.draw_formula(
                                            factory,
                                            formula,
                                            x,
                                            y,
                                            theme,
                                            Some(fore),
                                        );
                                    }
                                    self.device.PopAxisAlignedClip();
                                }
                                self.set(normal);
                            };
                            if let Some(range) = scene.selection.and_then(|selection| {
                                selection.flow_range(index, paragraph.text.len())
                            }) {
                                recolor(range, false);
                            }
                            if let Some(find) = scene.find.and_then(|bar| bar.flow.as_ref()) {
                                let first = find.hits.partition_point(|hit| hit.paragraph < index);
                                for (hit_index, hit) in find
                                    .hits
                                    .iter()
                                    .enumerate()
                                    .skip(first)
                                    .take_while(|(_, hit)| hit.paragraph == index)
                                {
                                    recolor(hit.start..hit.end, hit_index == find.current);
                                }
                            }
                        }
                        self.device.PopAxisAlignedClip();
                    }
                }
                Sheet::Unreadable(failure) => self.draw_failure(factory, scene, failure, theme),
                Sheet::Loading => self.text(
                    "Opening…",
                    self.body,
                    rect(56.0, 88.0, self.bounds.right, 108.0),
                    secondary,
                ),
                Sheet::Panel(_) => unreachable!(),
            }
            if scene.sidebar.tab.is_some() {
                self.draw_sidebar(scene, theme, body_left);
            }
            if scene.center == 56.0 {
                self.sidebar_icon(icons, self.paper(theme));
            }
            self.theme_icon(scene.center, theme, icons);
            self.caption(scene, theme, false);
            if scene.unsaved {
                self.set(self.ink(theme));
                self.device.FillEllipse(
                    &ellipse(
                        self.bounds.right - self.grid.snap(153.0) + 3.0,
                        self.grid.snap(13.0) + 3.0,
                        3.0,
                    ),
                    self.brush,
                );
            }
            if let Some(bar) = scene.find {
                let field = find::field(self.grid, body_left);
                self.draw_find(bar, field, scene.active, theme, marks);
            } else if scene.title_alpha > 0.0 {
                let name = if scene.name.is_empty() {
                    "Griffo"
                } else {
                    scene.name
                };
                let left = title_left(scene.center, body_left);
                let position_right = self.bounds.right - self.grid.snap(166.0);
                let right = title_right(
                    self.grid,
                    matches!(scene.sheet, Sheet::Pdf(_) | Sheet::Flow(..)),
                );
                if right - left > ARROW {
                    let note_width = measure(self.text, self.label, scene.note, false);
                    let (name, width) = shorten(
                        self.text,
                        self.label,
                        name,
                        right - left - ARROW - note_width,
                    );
                    let left = self.grid.snap(left);
                    self.text(
                        scene.note,
                        self.label,
                        rect(
                            left + width,
                            self.grid.snap(8.0),
                            right,
                            self.grid.snap(24.0),
                        ),
                        blend(self.paper(theme), secondary, scene.title_alpha),
                    );
                    self.text(
                        &name,
                        self.label,
                        rect(left, self.grid.snap(8.0), right, self.grid.snap(24.0)),
                        blend(self.paper(theme), self.ink(theme), scene.title_alpha),
                    );
                    let x = left + width + note_width + 6.0;
                    let y = self.grid.snap(12.0);
                    for start in [point(x + 1.0, y + 2.5), point(x + 7.0, y + 2.5)] {
                        self.device.DrawLine(
                            start,
                            point(x + 4.0, y + 5.5),
                            self.brush,
                            1.2,
                            self.rounded,
                        );
                    }
                }
                if let Sheet::Pdf(pdf) = scene.sheet {
                    let page = pdf
                        .layout
                        .anchor(f64::from(scene.scroll))
                        .map_or(1, |(slot, _)| slot + 1);
                    self.status(
                        &format!("{page} of {}", pdf.layout.len()),
                        position_right,
                        blend(self.paper(theme), secondary, scene.title_alpha),
                    );
                } else if matches!(scene.sheet, Sheet::Flow(..)) {
                    let percent = if self.max_scroll == 0.0 {
                        100.0
                    } else {
                        scene.scroll / self.max_scroll * 100.0
                    };
                    self.status(
                        &format!("{percent:.0}%"),
                        position_right,
                        blend(self.paper(theme), secondary, scene.title_alpha),
                    );
                }
            }
            if let Some([l, t, r, b]) = scene.keyboard_focus {
                self.focus(rect(l + 1.0, t + 1.0, r - 1.0, b - 1.0), self.ink(theme));
            }
            if let Some(menu) = scene.menu {
                self.draw_menu(
                    menu,
                    &scene.commands,
                    scene.sheet,
                    title_left(scene.center, body_left),
                    theme,
                );
            }
        }
    }

    unsafe fn recolor_pdf(
        &self,
        raster: &Raster,
        image: D2D_RECT_F,
        clip: D2D_RECT_F,
        mark: D2D_RECT_F,
        theme: Theme,
        colors: Marks,
        current: bool,
    ) {
        let bounds = rect(
            mark.left.max(clip.left),
            mark.top.max(clip.top).max(32.0),
            mark.right.min(clip.right),
            mark.bottom.min(clip.bottom).min(self.bounds.bottom),
        );
        if bounds.left >= bounds.right || bounds.top >= bounds.bottom {
            return;
        }
        let sx = raster.width as f32 / (image.right - image.left).max(1.0);
        let sy = raster.height as f32 / (image.bottom - image.top).max(1.0);
        let edge = |at: f32, limit: usize| (at.round() as usize).min(limit);
        let left = edge((bounds.left - image.left) * sx, raster.width);
        let right = edge((bounds.right - image.left) * sx, raster.width);
        let top = edge((bounds.top - image.top) * sy, raster.height);
        let bottom = edge((bounds.bottom - image.top) * sy, raster.height);
        if left >= right || top >= bottom {
            return;
        }
        let paper = paper(theme);
        let back = if current {
            colors.accent
        } else {
            colors.select
        };
        let fore = if current {
            self.paper(theme)
        } else {
            colors.select_ink
        };
        let luminance = |r: u8, g: u8, b: u8| {
            (54 * i32::from(r) + 183 * i32::from(g) + 19 * i32::from(b)) / 256
        };
        let blank = luminance(paper.0, paper.1, paper.2);
        let ink = ink(theme);
        let delta = luminance(ink.0, ink.1, ink.2) - blank;
        let mut pixels = Vec::with_capacity((right - left) * (bottom - top) * 4);
        for y in top..bottom {
            let at = 4 * (y * raster.width + left);
            for &[r, g, b, _] in raster.rgba[at..at + (right - left) * 4].as_chunks::<4>().0 {
                let amount = ((luminance(r, g, b) - blank) * 256 / delta).clamp(0, 256);
                let blend = |low, high| {
                    (i32::from(low) + (i32::from(high) - i32::from(low)) * amount / 256) as u8
                };
                pixels.extend([
                    blend(back.2, fore.2),
                    blend(back.1, fore.1),
                    blend(back.0, fore.0),
                    255,
                ]);
            }
        }
        unsafe {
            if let Ok(bitmap) = upload_bgra(self.device, right - left, bottom - top, &pixels) {
                self.device.DrawBitmap(
                    &bitmap,
                    Some(&rect(
                        image.left + left as f32 / sx,
                        image.top + top as f32 / sy,
                        image.left + right as f32 / sx,
                        image.top + bottom as f32 / sy,
                    )),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
                if current && colors.outline_current {
                    self.set(ink);
                    self.device.DrawRectangle(
                        &bounds,
                        self.brush,
                        self.grid.stroke(2.0),
                        None::<&ID2D1StrokeStyle>,
                    );
                }
            }
        }
    }

    unsafe fn draw_find(
        &self,
        bar: &find::Bar,
        field: (f32, f32),
        active: bool,
        theme: Theme,
        marks: Marks,
    ) {
        unsafe {
            let left = self.grid.snap(field.0);
            let right = self.grid.snap(field.1);
            let top = self.grid.snap(6.0);
            let bottom = self.grid.snap(26.0);
            let secondary = self.tone(theme, Role::Text, 0x6B, 0x9A);
            self.device
                .PushAxisAlignedClip(&rect(left, top, right, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
            if let Ok((layout, offset, caret)) =
                find_layout(self.text, self.body, bar, right - left)
            {
                if bar.query.is_empty() && bar.composing.is_empty() {
                    self.text(
                        "Find",
                        self.body,
                        rect(left + 2.0, top, right, bottom),
                        secondary,
                    );
                } else {
                    self.set(self.ink(theme));
                    self.device.DrawTextLayout(
                        point(left - offset, top),
                        &layout,
                        self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
                if bar.focused && active && bar.composing.is_empty() {
                    self.selected_text(&layout, bar.selection(), (left - offset, top), marks);
                }
                if bar.focused
                    && active
                    && (bar.selection().is_empty() || !bar.composing.is_empty())
                {
                    let x = self.grid.snap(left - offset + caret) + self.grid.stroke(1.0);
                    self.fill(
                        rect(x, top + 1.0, x + self.grid.stroke(1.0), bottom - 1.0),
                        self.ink(theme),
                    );
                }
            }
            self.device.PopAxisAlignedClip();
            self.right_text(
                &bar.status,
                self.bounds.right - self.grid.snap(166.0),
                secondary,
                self.body,
                6.0,
                20.0,
            );
        }
    }

    unsafe fn draw_sidebar(&self, scene: &Scene<'_>, theme: Theme, visible: f32) {
        if visible <= 0.0 {
            return;
        }
        let sidebar = scene.sidebar;
        let width = self.grid.snap(sidebar.content_width(self.grid));
        let accent = self.contrast.map_or_else(
            || scene.colors.marks(theme).accent,
            |colors| colors.highlight,
        );
        let pdf = matches!(scene.sheet, Sheet::Pdf(_));
        let ink = self.ink(theme);
        let muted = self.tone(theme, Role::Text, 0x6B, 0x9A);
        let divider = self.tone(theme, Role::Text, 0xDA, 0x3D);
        let outline = self.tone(theme, Role::Text, 0xC8, 0x56);
        let bottom = self.bounds.bottom - self.grid.snap(sidebar.footer_height());
        unsafe {
            let edge = self.grid.stroke(1.0);
            self.fill(
                rect(visible - edge, 0.0, visible, self.bounds.bottom),
                divider,
            );
            self.device.PushAxisAlignedClip(
                &rect(0.0, 32.0, (visible - edge).max(0.0), self.bounds.bottom),
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            self.device
                .SetTransform(&Matrix3x2::translation(visible - width, 0.0));
            if pdf {
                for (label, tab, x) in [
                    ("Pages", Tab::Pages, 20.0),
                    ("Contents", Tab::Contents, 74.0),
                ] {
                    if tab == Tab::Pages || sidebar.has_outline() {
                        self.write(
                            label,
                            x,
                            40.0,
                            if sidebar.tab == Some(tab) { ink } else { muted },
                            sidebar.tab == Some(tab),
                        );
                    }
                }
            }
            match (sidebar.tab, scene.sheet) {
                (Some(Tab::Pages), Sheet::Pdf(pdf)) => {
                    self.device.PushAxisAlignedClip(
                        &rect(0.0, 64.0, width - edge, bottom.max(64.0)),
                        D2D1_ANTIALIAS_MODE_ALIASED,
                    );
                    for slot in sidebar.visible(self.grid, pdf.layout.len()) {
                        let page = pdf.layout.page(slot);
                        let (l, t, r, b) = sidebar.thumb_bounds(self.grid, slot, page);
                        let selected = sidebar.pages.selected.contains(&slot);
                        let current = sidebar.pages.current == slot;
                        let backing = if selected {
                            self.tone(theme, Role::Highlight, 0xD4, 0x4F)
                        } else {
                            self.paper(theme)
                        };
                        if selected {
                            self.set(backing);
                            self.device.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: rect(
                                        self.grid.snap(l - 8.0),
                                        self.grid.snap(t - 8.0),
                                        self.grid.snap(r + 8.0),
                                        self.grid.snap(b + 25.0),
                                    ),
                                    radiusX: 4.0,
                                    radiusY: 4.0,
                                },
                                self.brush,
                            );
                        }
                        if let Some((_, bitmap)) = self
                            .thumbs
                            .iter()
                            .find(|(key, _)| key.page == page.index && key.theme == theme)
                        {
                            self.device.DrawBitmap(
                                bitmap,
                                Some(&rect(l, t, r, b)),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        }
                        self.set(if current { accent } else { outline });
                        let stroke = self.grid.stroke(if current { 2.0 } else { 1.0 });
                        let half = stroke * 0.5;
                        self.device.DrawRectangle(
                            &rect(l + half, t + half, r - half, b - half),
                            self.brush,
                            stroke,
                            None,
                        );
                        let number = (slot + 1).to_string();
                        let count_width = measure(self.text, self.label, &number, current);
                        let shown = sidebar.icon_alpha(slot, pdf.layout.len()) as f32;
                        self.write_as(
                            self.label,
                            &number,
                            (width - count_width) * 0.5 - 13.0 * shown,
                            b + 5.0,
                            match (selected, current) {
                                (true, _) => self.on_highlight(ink),
                                (false, true) => ink,
                                (false, false) => muted,
                            },
                            current,
                        );
                        if shown > 0.0 {
                            let center = sidebar.icon_center(self.grid, slot, page, count_width);
                            self.draw_delete(sidebar, slot, center, backing, theme);
                        }
                    }
                    self.device.PopAxisAlignedClip();
                }
                (Some(Tab::Contents), _) => {
                    let top = Sidebar::contents_top(pdf);
                    self.device.PushAxisAlignedClip(
                        &rect(0.0, top, width - edge, bottom.max(top)),
                        D2D1_ANTIALIAS_MODE_ALIASED,
                    );
                    let start = sidebar
                        .rows
                        .partition_point(|row| row.y + row.height <= sidebar.outline_scroll);
                    for (index, row) in sidebar.rows.iter().enumerate().skip(start) {
                        let y = top + row.y - sidebar.outline_scroll + row.padding;
                        if y >= bottom {
                            break;
                        }
                        let hover = sidebar.hover_alpha(super::sidebar::Hit::Outline(index));
                        let mut color = if row.active {
                            ink
                        } else {
                            blend(muted, ink, hover)
                        };
                        if let Some(colors) = self.contrast
                            && hover > 0.0
                        {
                            self.set(blend(colors.paper, colors.highlight, hover));
                            self.device.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: rect(
                                        self.grid.snap(12.0),
                                        self.grid.snap(y - 3.0),
                                        self.grid.snap(width - 12.0),
                                        self.grid.snap(y - row.padding + row.height),
                                    ),
                                    radiusX: 4.0,
                                    radiusY: 4.0,
                                },
                                self.brush,
                            );
                            color = blend(color, colors.highlight_text, hover);
                        }
                        if let Some(number) = &row.number {
                            self.write(number, row.x, y, color, row.active);
                        }
                        self.set(color);
                        self.device.DrawTextLayout(
                            point(row.label_x, y),
                            &row.title,
                            self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                    self.device.PopAxisAlignedClip();
                }
                _ => {}
            }
            if bottom < self.bounds.bottom {
                self.write(
                    &super::access::deleted_label(sidebar.deleted),
                    20.0,
                    bottom + 14.0,
                    muted,
                    false,
                );
                let undo = self.write("Undo", 20.0, bottom + 34.0, ink, false);
                let line = self.grid.snap(bottom + 51.0);
                self.fill(rect(20.0, line, 20.0 + undo, line + edge), ink);
            }
            self.device.SetTransform(&Matrix3x2::identity());
            self.device.PopAxisAlignedClip();
        }
    }

    unsafe fn draw_delete(
        &self,
        sidebar: &Sidebar,
        slot: usize,
        (x, y): (f32, f32),
        backing: Rgb,
        theme: Theme,
    ) {
        let hovered = sidebar.hover == Some(Hit::Page(slot));
        let pressed = sidebar.pressed == Some((Some(slot), true));
        let (circle, glyph) = if hovered && pressed {
            (self.tone(theme, Role::Text, 0x6B, 0x9A), self.paper(theme))
        } else if hovered && sidebar.over && sidebar.pressed.is_none() {
            (self.ink(theme), self.paper(theme))
        } else {
            let circle = if sidebar.pages.selected.contains(&slot) {
                self.paper(theme)
            } else {
                self.tone(theme, Role::Paper, 0xEB, 0x33)
            };
            (circle, self.tone(theme, Role::Button, 0x48, 0xC0))
        };
        let shown = sidebar.hover_alpha(Hit::Page(slot));
        unsafe {
            self.set(blend(backing, circle, shown));
            self.device.FillEllipse(&ellipse(x, y, 10.0), self.brush);
            self.set(blend(backing, glyph, shown));
            for path in TRASH {
                for ends in path.windows(2) {
                    let at = |(dx, dy): (f32, f32)| point(x - 6.0 + dx, y - 6.0 + dy);
                    self.device
                        .DrawLine(at(ends[0]), at(ends[1]), self.brush, 1.1, self.rounded);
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
            self.tone(theme, Role::Text, 0x1B, 0xE6)
        } else {
            self.tone(theme, Role::Disabled, 0x9A, 0x6E)
        };
        for (button, code) in [(1, HTCLOSE), (2, HTMAXBUTTON), (3, HTMINBUTTON)] {
            if only_close && code != HTCLOSE {
                continue;
            }
            let (left, right) = self.grid.button_bounds(button);
            let x = (left + right) / 2.0;
            let hover = scene.hover == Some(code as i32) && scene.active;
            let amt = scene
                .caption_alpha
                .map_or(f64::from(u8::from(hover)), |alpha| {
                    alpha[button as usize - 1]
                });
            let glyph = self.on_highlight(if code == HTCLOSE {
                Rgb(255, 255, 255)
            } else {
                icons
            });
            let glyph = blend(icons, glyph, amt);
            let bg = if let Some(colors) = self.contrast {
                colors.highlight
            } else if code == HTCLOSE {
                if hover && scene.pressed {
                    Rgb(200, 61, 47)
                } else {
                    Rgb(196, 43, 28)
                }
            } else {
                self.tone(theme, Role::Highlight, 0xF5, 0x28)
            };
            let bg = blend(self.paper(theme), bg, amt);
            unsafe {
                if amt > 0.0 {
                    self.fill(rect(left, 0.0, right, snap(32.0)), bg);
                }
                self.set(glyph);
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
                            self.fill(square(0.0, 0.0).rect, bg);
                            self.set(glyph);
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
        unsafe { self.right_text(text, right, rgb, self.label, 8.0, 16.0) }
    }

    unsafe fn right_text(
        &self,
        text: &str,
        right: f32,
        rgb: Rgb,
        format: &IDWriteTextFormat,
        top: f32,
        height: f32,
    ) {
        unsafe {
            if let Ok(layout) = self.text.CreateTextLayout(
                &text.encode_utf16().collect::<Vec<_>>(),
                format,
                120.0,
                height,
            ) {
                let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                self.set(rgb);
                self.device.DrawTextLayout(
                    point(right - 120.0, self.grid.snap(top)),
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

const ARROW: f32 = 14.0;
const TRASH: [&[(f32, f32)]; 5] = [
    &[(1.6, 3.1), (10.4, 3.1)],
    &[(4.5, 3.1), (4.5, 1.7), (7.5, 1.7), (7.5, 3.1)],
    &[(2.6, 3.1), (3.1, 10.3), (8.9, 10.3), (9.4, 3.1)],
    &[(4.9, 5.2), (4.9, 8.3)],
    &[(7.1, 5.2), (7.1, 8.3)],
];

fn measure(factory: &IDWriteFactory, format: &IDWriteTextFormat, text: &str, bold: bool) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    word_layout(factory, format, text, 2_000.0, bold).map_or(0.0, |(layout, _)| {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let _ = unsafe { layout.GetMetrics(&mut metrics) };
        metrics.widthIncludingTrailingWhitespace
    })
}

pub(super) fn title_left(center: f32, sidebar: f32) -> f32 {
    (center + 28.0).max(sidebar + 20.0)
}

fn shorten(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    name: &str,
    available: f32,
) -> (String, f32) {
    let measure = |text: &str| {
        word_layout(factory, format, text, available, false).map_or(0.0, |(_, width)| width)
    };
    let width = measure(name);
    if width <= available {
        return (name.into(), width);
    }
    let chars: Vec<char> = name.chars().collect();
    let cut = |keep: usize| {
        let head = keep.div_ceil(2);
        chars[..head]
            .iter()
            .chain(&['…'])
            .chain(&chars[chars.len() - (keep - head)..])
            .collect::<String>()
    };
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let keep = (low + high).div_ceil(2);
        if measure(&cut(keep)) <= available {
            low = keep;
        } else {
            high = keep - 1;
        }
    }
    let name = cut(low);
    let width = measure(&name);
    (name, width)
}

pub(super) fn title_right(grid: Grid, document: bool) -> f32 {
    if document {
        grid.dip(grid.width) - grid.snap(166.0) - 110.0
    } else {
        grid.button_bounds(3).0 - 12.0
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

unsafe fn text_format(factory: &IDWriteFactory, size: f32) -> Result<IDWriteTextFormat> {
    unsafe { font_format(factory, size, "") }
}

unsafe fn font_format(
    factory: &IDWriteFactory,
    size: f32,
    family: &str,
) -> Result<IDWriteTextFormat> {
    let name = family.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe {
        let format = factory.CreateTextFormat(
            if family.is_empty() {
                w!("Segoe UI Variable Text")
            } else {
                PCWSTR(name.as_ptr())
            },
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

fn blend(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let channel = |a, b| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8;
    Rgb(channel(a.0, b.0), channel(a.1, b.1), channel(a.2, b.2))
}

fn word_layout(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    text: &str,
    width: f32,
    bold: bool,
) -> Result<(IDWriteTextLayout, f32)> {
    let word: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let layout = factory.CreateTextLayout(&word, format, width.max(1.0), 20.0)?;
        if bold {
            layout.SetFontWeight(
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: word.len() as u32,
                },
            )?;
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        Ok((layout, metrics.width))
    }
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

    fn test_window(state: &std::cell::RefCell<super::super::State>) -> HWND {
        static PROCESS_READY: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
        let mut ready = PROCESS_READY.lock().unwrap();
        if std::mem::replace(&mut *ready, true) {
            super::super::create_hwnd(state, None).unwrap()
        } else {
            super::super::create_window(state).unwrap()
        }
    }

    fn wait_for_reader(state: &std::cell::RefCell<super::super::State>, hwnd: HWND) {
        loop {
            let response = {
                let state = state.borrow();
                let reader = state.reader.as_ref().unwrap();
                if !reader.queue.working {
                    return;
                }
                reader
                    .responses
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap()
            };
            state.borrow_mut().receive(hwnd, response);
        }
    }

    #[test]
    #[ignore = "requires a Windows desktop slot and synthetic book fixtures"]
    fn windows_renders_only_visible_book_pictures() {
        use super::super::State;
        use std::path::PathBuf;
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

        let directory = PathBuf::from(std::env::var_os("GRIFFO_BOOK_FIXTURES").unwrap());
        let state = RefCell::new(State::new().unwrap());
        state.borrow_mut().reduce_motion = true;
        state.borrow_mut().contrast = None;
        let hwnd = test_window(&state);
        let grid = Grid {
            width: 1000,
            height: 912,
            dpi: 96,
        };
        state
            .borrow_mut()
            .load(hwnd, directory.join("Pictures.HTML"));
        wait_for_reader(&state, hwnd);
        state.borrow_mut().paint(hwnd, grid, false);
        let samples = {
            let state = state.borrow();
            let flow = state.painter.flow().unwrap();
            let usage = state
                .painter
                .target
                .as_ref()
                .unwrap()
                .pictures
                .borrow()
                .usage();
            assert_eq!(usage.0, 2, "the offscreen picture must not decode");
            flow.paragraphs
                .iter()
                .flat_map(|p| p.pictures.iter().map(move |image| (p, image)))
                .take(2)
                .map(|(p, image)| {
                    (
                        (flow.margin(grid) + p.x + image.x + image.width / 2.0) as usize,
                        (32.0 + flow.padding() + p.y + image.y + image.height / 2.0) as usize,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(samples.len(), 2);
        let canvas = Canvas::new(grid);
        let len = (grid.width * grid.height) as usize;
        for theme in [Theme::Light, Theme::Dark] {
            state.borrow_mut().theme = theme;
            state.borrow().print(canvas.dc, grid, false).unwrap();
            let pixels = canvas.pixels(len);
            for (&(x, y), expected) in samples.iter().zip([[211, 31, 59], [21, 124, 191]]) {
                let pixel = pixels[y * grid.width as usize + x];
                for (shift, value) in [16, 8, 0].into_iter().zip(expected) {
                    assert!((((pixel >> shift) & 255) as i32 - value).abs() <= 3);
                }
            }
            std::fs::write(
                directory.join(format!("pictures-{theme:?}.bmp")),
                path_bmp(pixels, grid),
            )
            .unwrap();
        }

        state
            .borrow_mut()
            .load(hwnd, directory.join("illustrated-128.epub"));
        wait_for_reader(&state, hwnd);
        for scroll in (0..12_000).step_by(220) {
            let mut state = state.borrow_mut();
            state.scroll = scroll as f32;
            state.paint(hwnd, grid, false);
            let (count, bytes) = state
                .painter
                .target
                .as_ref()
                .unwrap()
                .pictures
                .borrow()
                .usage();
            assert!(count <= 12 && bytes <= 16 * 1024 * 1024);
            assert!(
                count != 0 && bytes != 0,
                "must decode visible EPUB pictures"
            );
        }
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    #[test]
    #[ignore = "requires a Windows desktop slot and synthetic Paper reference files"]
    fn windows_captures_code_and_math_paper_states() {
        use super::super::State;
        use std::path::PathBuf;
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

        let directory = PathBuf::from(std::env::var_os("GRIFFO_BOOK_FIXTURES").unwrap());
        let state = RefCell::new(State::new().unwrap());
        {
            let mut state = state.borrow_mut();
            state.reduce_motion = true;
            state.contrast = None;
        }
        let hwnd = test_window(&state);
        let capture = |name: &str, width| {
            let grid = Grid {
                width,
                height: 912,
                dpi: 96,
            };
            let canvas = Canvas::new(grid);
            for theme in [Theme::Light, Theme::Dark] {
                let mut state = state.borrow_mut();
                state.theme = theme;
                state.paint(hwnd, grid, false);
                state.print(canvas.dc, grid, false).unwrap();
                let pixels = canvas.pixels((grid.width * grid.height) as usize);
                let background = pixels[(grid.width * 899 + grid.width - 10) as usize] & 0xFF_FFFF;
                assert_eq!(
                    background,
                    if theme == Theme::Light {
                        0xFF_FFFF
                    } else {
                        0x1A_1A1A
                    }
                );
                assert!(
                    pixels[(grid.width * 38) as usize..]
                        .iter()
                        .any(|&candidate| candidate & 0xFF_FFFF != background)
                );
                std::fs::write(
                    directory.join(format!("paper-{name}-{theme:?}.bmp")),
                    path_bmp(pixels, grid),
                )
                .unwrap();
            }
        };
        state
            .borrow_mut()
            .load(hwnd, directory.join("paper-lexer.rs"));
        wait_for_reader(&state, hwnd);
        capture("code", 760);
        state.borrow_mut().toggle_sidebar(hwnd);
        capture("code-names", 1000);
        {
            let mut state = state.borrow_mut();
            state.toggle_sidebar(hwnd);
            state.open_find(hwnd);
            state
                .find
                .as_mut()
                .unwrap()
                .replace("Iterator".encode_utf16());
            state.search(hwnd);
        }
        capture("code-find", 760);
        for (file, name) in [
            ("paper-heat.md", "math"),
            ("paper-complex.md", "math-complex"),
            ("paper-fallback.md", "math-fallback"),
        ] {
            state.borrow_mut().load(hwnd, directory.join(file));
            wait_for_reader(&state, hwnd);
            capture(name, 760);
        }
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    fn large_word_file(path: &std::path::Path, damaged: bool) -> Vec<String> {
        use std::io::Write;

        let options = zip::write::SimpleFileOptions::default();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zip.start_file("word/document.xml", options).unwrap();
        write!(zip, r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#).unwrap();
        let filler = "This made-up sentence makes the file large. ".repeat(10);
        let mut expected = Vec::new();
        for number in 1..=1200 {
            let (style, text) = if number % 20 == 1 {
                (
                    r#"<w:outlineLvl w:val="0"/>"#,
                    format!("Section {}", number / 20 + 1),
                )
            } else {
                (
                    r#"<w:spacing w:after="120"/>"#,
                    format!("Paragraph {number:04}. {filler}"),
                )
            };
            let section = if number == 1 {
                r#"<w:sectPr><w:pgSz w:w="12240"/></w:sectPr>"#
            } else {
                ""
            };
            write!(zip, r#"<w:p><w:pPr>{style}{section}</w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#).unwrap();
            expected.push(text);
        }
        if !damaged {
            write!(zip, "</w:body></w:document>").unwrap();
        }
        zip.finish().unwrap();
        expected
    }

    #[test]
    #[ignore = "requires a Windows desktop slot"]
    fn windows_opens_every_block_of_a_large_word_file() {
        use super::super::State;
        use super::super::selection::{Point, Selection};
        use std::{cell::RefCell, time::Duration};
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

        let folder = std::env::temp_dir().join(format!("griffo-large-word-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let (large, damaged) = (folder.join("Large.docx"), folder.join("Damaged.docx"));
        let expected = large_word_file(&large, false);
        large_word_file(&damaged, true);
        let small = folder.join("Small.txt");
        std::fs::write(&small, "A small file.").unwrap();

        let state = RefCell::new(State::new().unwrap());
        state.borrow_mut().reduce_motion = true;
        let hwnd = test_window(&state);
        let paint = || state.borrow_mut().paint(hwnd, Grid::read(hwnd), false);
        let blocks = || {
            let state = state.borrow();
            let flow = state.painter.flow().unwrap();
            flow.paragraphs
                .iter()
                .map(|paragraph| String::from_utf16(&paragraph.text).unwrap())
                .collect::<Vec<_>>()
        };
        let receive = || {
            let response = {
                let state = state.borrow();
                let reader = state.reader.as_ref().unwrap();
                reader
                    .responses
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
            };
            state.borrow_mut().receive(hwnd, response);
        };

        state.borrow_mut().load(hwnd, large.clone());
        wait_for_reader(&state, hwnd);
        state.borrow_mut().toggle_sidebar(hwnd);
        paint();
        if let Some(renders) = std::env::var_os("GRIFFO_NATIVE_FIXTURES") {
            let grid = Grid::read(hwnd);
            let canvas = Canvas::new(grid);
            state.borrow_mut().theme = Theme::Light;
            state.borrow().print(canvas.dc, grid, false).unwrap();
            let pixels = canvas.pixels((grid.width * grid.height) as usize);
            std::fs::write(
                std::path::Path::new(&renders).join("large-word.bmp"),
                path_bmp(pixels, grid),
            )
            .unwrap();
        }
        assert!(blocks() == expected, "first block: {}", blocks()[0]);
        assert_eq!(state.borrow().sidebar.rows.len(), 60);

        state.borrow_mut().load(hwnd, large.clone());
        receive();
        paint();
        let early = blocks();
        assert!(!early.is_empty() && early.len() < expected.len());
        assert!(early == expected[..early.len()]);
        {
            let mut state = state.borrow_mut();
            assert!(state.reader.as_ref().unwrap().queue.working);
            state.toggle_sidebar(hwnd);
            state.open_find(hwnd);
            let bar = state.find.as_mut().unwrap();
            bar.replace("paragraph 0".encode_utf16());
            state.search(hwnd);
            state.step_find(hwnd, true);
            assert_eq!(
                state.find.as_ref().unwrap().flow.as_ref().unwrap().current,
                1
            );
            let mut selection = Selection::new(Point::Flow(1, 0));
            selection.extend(Point::Flow(2, 15));
            state.selection = Some(selection);
            state.scroll = 120.0;
        }
        paint();
        wait_for_reader(&state, hwnd);
        paint();
        assert!(blocks() == expected);
        {
            let mut state = state.borrow_mut();
            assert_eq!(state.scroll, 120.0);
            assert_eq!(state.sidebar.rows.len(), 60);
            let find = state.find.as_ref().unwrap().flow.as_ref().unwrap();
            assert_eq!(find.current, 1);
            assert_eq!(
                find.hits.len(),
                expected[..999]
                    .iter()
                    .filter(|text| text.starts_with("Paragraph 0"))
                    .count()
            );
            let copied = |selection: &Selection| {
                String::from_utf16(&selection.payload(state.painter.flow()).unwrap()).unwrap()
            };
            assert_eq!(
                copied(state.selection.as_ref().unwrap()),
                format!("{}\n{}", expected[1], &expected[2][..15])
            );
            let mut all = Selection::new(Point::Flow(0, 0));
            all.extend(Point::Flow(expected.len() - 1, usize::MAX));
            assert!(copied(&all) == expected.join("\n"));
            state.selection = None;
        }

        state.borrow_mut().load(hwnd, damaged);
        receive();
        paint();
        assert!(blocks() == early);
        state.borrow_mut().toggle_sidebar(hwnd);
        state.borrow_mut().open_find(hwnd);
        wait_for_reader(&state, hwnd);
        paint();
        {
            let state = state.borrow();
            assert!(matches!(state.sheet, Sheet::Unreadable(_)));
            assert!(state.find.is_none() && state.sidebar.tab.is_none());
            assert!(state.painter.flow().is_none());
        }

        for shown in [false, true] {
            state.borrow_mut().load(hwnd, large.clone());
            if shown {
                receive();
                paint();
            }
            state.borrow_mut().load(hwnd, small.clone());
            wait_for_reader(&state, hwnd);
            paint();
            assert_eq!(state.borrow().name, "Small.txt");
            assert_eq!(blocks(), ["A small file."]);
        }
        unsafe {
            DestroyWindow(hwnd).unwrap();
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "requires a Windows desktop slot"]
    fn windows_text_fields_are_readable_by_screen_readers() {
        use super::super::State;
        use super::super::access::Listener;
        use super::super::settings::{ColorRow, Panel, Values};
        use std::cell::RefCell;
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

        let folder = std::env::temp_dir().join(format!("griffo-fields-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let large = folder.join("Large.docx");
        large_word_file(&large, false);
        let state = RefCell::new(State::new().unwrap());
        state.borrow_mut().reduce_motion = true;
        let hwnd = test_window(&state);
        let paint = || state.borrow_mut().paint(hwnd, Grid::read(hwnd), false);
        state.borrow_mut().load(hwnd, large);
        wait_for_reader(&state, hwnd);
        paint();
        let listener = Listener::new(hwnd, &state);
        let value = |name: &str| unsafe { listener.field(name).Value() }.unwrap().to_string();

        state.borrow_mut().open_find(hwnd);
        assert_eq!(listener.spoken(), None);
        assert_eq!(value("Find"), "");
        assert!(
            !unsafe { listener.field("Find").IsReadOnly() }
                .unwrap()
                .as_bool()
        );

        let typed = |text: &str| {
            let mut state = state.borrow_mut();
            let bar = state.find.as_mut().unwrap();
            bar.select_all();
            bar.replace(text.encode_utf16());
            state.search(hwnd);
        };
        typed("paragraph 004");
        assert_eq!(listener.values(), [(String::new(), "paragraph 004".into())]);
        assert_eq!(value("Find"), "paragraph 004");

        typed("paragraph 1199");
        let only = "1 of 1, in Section 60: Paragraph 1199. This made-up sentence makes the file";
        assert_eq!(listener.spoken().as_deref(), Some(only));
        assert_eq!(listener.spoken(), None);
        assert!(listener.has(only));

        typed("paragraph 002");
        let first = "1 of 9, in Section 1: Paragraph 0020. This made-up sentence makes the file";
        assert_eq!(listener.spoken().as_deref(), Some(first));
        state.borrow_mut().step_find(hwnd, true);
        assert!(
            listener
                .spoken()
                .unwrap()
                .starts_with("2 of 9, in Section 2: Paragraph 0022.")
        );

        typed("paragraph 120");
        assert!(
            listener
                .spoken()
                .unwrap()
                .starts_with("1 of 1, in Section 60: ")
        );
        typed("paragraph 1200");
        assert_eq!(listener.spoken(), None);

        typed("section 7");
        assert_eq!(listener.spoken().as_deref(), Some("1 of 1, Section 7"));
        typed("no such words");
        assert_eq!(listener.spoken().as_deref(), Some("Not found"));
        typed("");
        assert_eq!(listener.spoken(), None);
        assert!(!listener.has("Not found"));

        listener.enter("Find", "paragraph 1200").unwrap();
        assert!(
            listener
                .spoken()
                .unwrap()
                .starts_with("1 of 1, in Section 60: Paragraph 1200.")
        );
        assert_eq!(value("Find"), "paragraph 1200");

        {
            let mut state = state.borrow_mut();
            state.find = None;
            state.theme = Theme::Light;
            state.contrast = None;
            state.owner = Some(hwnd);
            let mut values = Values::default();
            values.colors.appearance = crate::colors::Appearance::Light;
            state.sheet = Sheet::Panel(Panel::new(values));
        }
        listener.spoken();
        assert_eq!(value("Accent hex color"), "#000000");
        assert_eq!(value("Selection hex color"), "#D4D4D4");
        if let Sheet::Panel(panel) = &mut state.borrow_mut().sheet {
            panel.hex_input = Some((ColorRow::Accent, "#0B".into()));
        }
        assert_eq!(listener.values(), [("#000000".into(), "#0B".into())]);
        assert_eq!(value("Accent hex color"), "#0B");
        assert!(listener.enter("Accent hex color", "blue").is_err());
        listener.enter("Accent hex color", "0b7a75").unwrap();
        listener.spoken();
        assert_eq!(value("Accent hex color"), "#0B7A75");
        assert_eq!(value("Selection hex color"), "#D4D4D4");

        state.borrow_mut().owner = None;
        unsafe {
            DestroyWindow(hwnd).unwrap();
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "requires a Windows desktop slot, locked notices, and synthetic fixtures"]
    fn windows_client_capture() {
        use super::super::SideHit;
        use super::super::settings::{Control, Page, Panel};
        use super::super::{State, resize_window};
        use std::{cell::RefCell, io::Write, path::PathBuf};
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

        let directory = PathBuf::from(
            std::env::var_os("GRIFFO_NATIVE_FIXTURES")
                .expect("set GRIFFO_NATIVE_FIXTURES to the synthetic fixture directory"),
        );
        let state = RefCell::new(State::new().unwrap());
        state.borrow_mut().reduce_motion = true;
        let hwnd = test_window(&state);
        super::super::access::assert_provider(hwnd, &state);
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
            state
                .borrow_mut()
                .load(hwnd, directory.join(format!("Sample.{suffix}")));
            wait_for_reader(&state, hwnd);
            assert!(
                matches!(state.borrow().sheet, Sheet::Pdf(_) | Sheet::Flow(..)),
                "{suffix} did not load"
            );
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
        state.borrow_mut().load(hwnd, directory.join("Pages.pdf"));
        wait_for_reader(&state, hwnd);
        let grid = Grid::read(hwnd);
        let first_height = {
            let state = state.borrow();
            let Sheet::Pdf(pdf) = &state.sheet else {
                panic!("multi-page PDF did not load");
            };
            assert_eq!(pdf.layout.len(), 3);
            pdf.layout.frame(1).y as f32
        };
        {
            let mut state = state.borrow_mut();
            state.paint(hwnd, grid, false);
            state.scroll_by(hwnd, first_height);
            assert_eq!(state.scroll, first_height);
            state.paint(hwnd, grid, false);
        }
        wait_for_reader(&state, hwnd);
        let canvas = Canvas::new(grid);
        for (theme, expected) in [(Theme::Light, 0x000000), (Theme::Dark, 0xE6E6E6)] {
            state.borrow_mut().theme = theme;
            state.borrow().print(canvas.dc, grid, false).unwrap();
            let pixels = canvas.pixels((grid.width * grid.height) as usize);
            let point = (grid.px(180.0) * grid.width + grid.px(85.0)) as usize;
            assert_eq!(pixels[point] & 0xFFFFFF, expected, "page 2 {theme:?}");
            std::fs::write(
                directory.join(format!("page-two-{theme:?}.bmp")),
                path_bmp(pixels, grid),
            )
            .unwrap();
        }
        let anchor = |state: &State| {
            let Sheet::Pdf(pdf) = &state.sheet else {
                panic!("resize replaced the PDF");
            };
            pdf.layout.anchor(f64::from(state.scroll)).unwrap()
        };
        state.borrow_mut().scroll_by(hwnd, 140.0);
        let before = anchor(&state.borrow());
        resize_window(hwnd, grid, 760.0, grid.dip(grid.height));
        state.borrow_mut().paint(hwnd, Grid::read(hwnd), false);
        let after = anchor(&state.borrow());
        assert_eq!((before.0, after.0), (1, 1));
        assert!((before.1 - after.1).abs() < 0.002);

        state.borrow_mut().load(hwnd, directory.join("Sample.pdf"));
        state.borrow_mut().load(hwnd, directory.join("Sample.docx"));
        wait_for_reader(&state, hwnd);
        assert_eq!(state.borrow().name, "Sample.docx");
        assert!(matches!(state.borrow().sheet, Sheet::Flow(..)));

        let capture = |name: &str, theme: Theme| {
            let grid = Grid::read(hwnd);
            let canvas = Canvas::new(grid);
            {
                let mut state = state.borrow_mut();
                state.theme = theme;
                state.show_title = name.starts_with("two-pages-deleted");
            }
            state.borrow().print(canvas.dc, grid, false).unwrap();
            let pixels = canvas.pixels((grid.width * grid.height) as usize);
            std::fs::write(
                directory.join(format!("{name}-{theme:?}.bmp")),
                path_bmp(pixels, grid),
            )
            .unwrap();
        };
        let errors = directory.join(format!("open-fixtures-{}", std::process::id()));
        std::fs::create_dir(&errors).unwrap();
        for (name, file, data, expected) in [
            (
                "damaged-open",
                "hott-letter.pdf",
                b"%PDF-1.7\n1 0 obj\n".as_slice(),
                super::super::opening::Paper::Torn,
            ),
            (
                "unsupported-open",
                "Slides.pptx",
                b"Not a PDF".as_slice(),
                super::super::opening::Paper::Folded,
            ),
        ] {
            let file = errors.join(file);
            std::fs::write(&file, data).unwrap();
            state.borrow_mut().load(hwnd, file.clone());
            wait_for_reader(&state, hwnd);
            let grid = Grid::read(hwnd);
            {
                let state = state.borrow();
                let Sheet::Unreadable(failure) = &state.sheet else {
                    panic!("expected an open failure");
                };
                assert!(failure.paper == expected && failure.action.is_some());
                let hit = |y| {
                    state.open_link(
                        grid,
                        windows::Win32::Foundation::POINT {
                            x: grid.px(60.0),
                            y: grid.px(y),
                        },
                    )
                };
                assert!(!hit(112.0));
                let first = (140..=180)
                    .find(|y| hit(*y as f32))
                    .unwrap_or_else(|| panic!("{name} has no action hit target"));
                assert_eq!(
                    first,
                    if name == "damaged-open" { 160 } else { 140 },
                    "{name} text rows"
                );
                assert!(hit(first as f32 + 10.0));
            }
            for theme in [Theme::Light, Theme::Dark] {
                capture(name, theme);
            }
            std::fs::remove_file(file).unwrap();
        }
        std::fs::remove_dir(errors).unwrap();
        state
            .borrow_mut()
            .load(hwnd, directory.join("hott-reference.pdf"));
        wait_for_reader(&state, hwnd);
        resize_window(hwnd, Grid::read(hwnd), 680.0, 912.0);
        {
            use super::super::dispatch;
            use windows::Win32::{
                Foundation::{LPARAM, WPARAM},
                UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
            };
            let grid = Grid::read(hwnd);
            {
                let mut state = state.borrow_mut();
                state.paint(hwnd, grid, false);
                state.jump_to(hwnd, 28);
            }
            let send = |msg, wp: usize, lp: isize| {
                let _ = dispatch(hwnd, msg, WPARAM(wp), LPARAM(lp), &state);
            };
            let click = |x: f32, y: f32| {
                let lp = (grid.px(y) << 16 | grid.px(x)) as isize;
                send(WM_LBUTTONDOWN, 1, lp);
                send(WM_LBUTTONUP, 0, lp);
            };
            let selected = || state.borrow().menu.as_ref().and_then(|menu| menu.selected);
            let zoom = || {
                let state = state.borrow();
                let Sheet::Pdf(pdf) = &state.sheet else {
                    panic!("the menu replaced the PDF");
                };
                pdf.zoom()
            };
            send(WM_SYSCOMMAND, SC_KEYMENU as usize, 0);
            assert_eq!(selected(), Some(0));
            for theme in [Theme::Light, Theme::Dark] {
                state.borrow_mut().theme = theme;
                state.borrow_mut().paint(hwnd, grid, false);
                wait_for_reader(&state, hwnd);
                capture("commands", theme);
            }
            for expected in [2, 3, 4, 5, 6, 0] {
                send(WM_KEYDOWN, VK_DOWN.0 as usize, 0);
                assert_eq!(selected(), Some(expected));
            }
            click(308.0, 222.0);
            assert_eq!(zoom(), 1.25);
            click(262.0, 222.0);
            assert_eq!(zoom(), 1.0);
            click(150.0, 85.0);
            assert!(state.borrow().menu.is_some());
            send(WM_KEYDOWN, VK_ESCAPE.0 as usize, 0);
            assert!(state.borrow().menu.is_none());
            click(90.0, 16.0);
            assert!(state.borrow().menu.is_some() && selected().is_none());
            click(500.0, 600.0);
            assert!(state.borrow().menu.is_none() && state.borrow().selection.is_none());
            click(90.0, 16.0);
            click(150.0, 190.0);
            assert!(state.borrow().menu.is_none() && state.borrow().find.is_some());
            state.borrow_mut().find = None;
            let before = zoom();
            send(WM_MOUSEWHEEL, 120 << 16 | 0x0008, 0);
            assert_eq!(zoom(), before * 1.25);
            state.borrow_mut().zoom(hwnd, None, None);
        }
        let mut window_before = RECT::default();
        let mut window_after = RECT::default();
        unsafe {
            super::super::GetWindowRect(hwnd, &mut window_before).unwrap();
        }
        state.borrow_mut().toggle_sidebar(hwnd);
        unsafe {
            super::super::GetWindowRect(hwnd, &mut window_after).unwrap();
        }
        let workspace = super::super::work_area(hwnd).unwrap();
        if window_before.left - workspace.left >= Grid::read(hwnd).px(240.0) {
            assert_eq!(window_after.right, window_before.right);
            assert_eq!(
                window_before.left - window_after.left,
                Grid::read(hwnd).px(240.0)
            );
        }
        let grid = Grid::read(hwnd);
        {
            let mut state = state.borrow_mut();
            state.paint(hwnd, grid, false);
            assert_eq!(grid.dip(grid.width), 920.0);
            assert_eq!(state.sidebar.width(grid), 240.0);
            assert!(state.pdf_count() > 30);
            println!("HoTT physical PDF pages: {}", state.pdf_count());
            state.follow_sidebar(hwnd, SideHit::Page(28));
            state.paint(hwnd, grid, false);
        }
        wait_for_reader(&state, hwnd);
        {
            let state = state.borrow();
            assert_eq!(state.sidebar.pages.current, 28);
            let Sheet::Pdf(pdf) = &state.sheet else {
                unreachable!()
            };
            let thumbs = state
                .sidebar
                .thumbnails(grid, pdf.layout.len(), |slot| pdf.layout.page(slot));
            assert_eq!(thumbs.iter().filter(|(key, _)| key.page == 28).count(), 2);
        }
        for theme in [Theme::Light, Theme::Dark] {
            capture("sidebar-pages", theme);
        }
        let live_outline = {
            let mut state = state.borrow_mut();
            let live = state.sidebar.has_outline();
            if !live {
                assert!(std::env::var_os("GRIFFO_REQUIRE_NATIVE_OUTLINE").is_none());
                println!(
                    "HoTT native outline unavailable on this base; exercising the Windows outline UI with synthetic entries"
                );
                state.sidebar.set_outline(vec![
                    crate::document::OutlineEntry {
                        title: "1 First chapter".into(),
                        page: Some(28),
                        depth: 0,
                    },
                    crate::document::OutlineEntry {
                        title: "1.1 A nested section".into(),
                        page: Some(29),
                        depth: 1,
                    },
                    crate::document::OutlineEntry {
                        title: "2 Second chapter".into(),
                        page: Some(31),
                        depth: 0,
                    },
                ]);
            }
            state.follow_sidebar(hwnd, SideHit::Tab(Tab::Contents));
            state.paint(hwnd, grid, false);
            assert!(
                state
                    .sidebar
                    .rows
                    .iter()
                    .any(|row| row.slot == Some(28) && row.active)
            );
            let index = state
                .sidebar
                .rows
                .iter()
                .position(|row| row.slot.is_some_and(|slot| slot > 28))
                .unwrap();
            let slot = state.sidebar.rows[index].slot.unwrap();
            state.follow_sidebar(hwnd, SideHit::Outline(index));
            assert!(
                (state.scroll
                    - match &state.sheet {
                        Sheet::Pdf(pdf) => pdf.layout.frame(slot).y as f32,
                        _ => unreachable!(),
                    })
                .abs()
                    < 1.0
            );
            state.jump_to(hwnd, 28);
            state.paint(hwnd, grid, false);
            live
        };
        wait_for_reader(&state, hwnd);
        for theme in [Theme::Light, Theme::Dark] {
            capture(
                if live_outline {
                    "sidebar-pdf-contents"
                } else {
                    "sidebar-pdf-contents-synthetic"
                },
                theme,
            );
        }
        {
            let mut state = state.borrow_mut();
            state.contrast = Some(super::super::contrast::NIGHT_SKY);
            state.painter.reset_target();
            state.paint(hwnd, grid, false);
        }
        wait_for_reader(&state, hwnd);
        super::super::menu::show(hwnd, &state, None, true);
        capture("high-contrast", Theme::Light);
        {
            let mut state = state.borrow_mut();
            state.menu = None;
            state.contrast = None;
            state.painter.reset_target();
        }
        let listener = super::super::access::Listener::new(hwnd, &state);
        {
            let mut state = state.borrow_mut();
            state.toggle_sidebar(hwnd);
            state.open_find(hwnd);
            state
                .find
                .as_mut()
                .unwrap()
                .replace("type theory".encode_utf16());
            state.search(hwnd);
        }
        assert_eq!(listener.spoken(), None);
        wait_for_reader(&state, hwnd);
        assert!(listener.spoken().unwrap().ends_with(", page 29"));
        {
            let mut state = state.borrow_mut();
            let bar = state.find.as_ref().unwrap();
            let find = bar.pdf.as_ref().unwrap();
            let first = find.current.unwrap();
            assert_eq!(first.0, 28);
            assert!(find.current_hit().is_some_and(|hit| !hit.rects.is_empty()));
            assert!(find.done());
            println!("HoTT search: {}", bar.status);
            state.step_find(hwnd, true);
            assert_ne!(
                state.find.as_ref().unwrap().pdf.as_ref().unwrap().current,
                Some(first)
            );
            state.step_find(hwnd, false);
            assert_eq!(
                state.find.as_ref().unwrap().pdf.as_ref().unwrap().current,
                Some(first)
            );
        }
        for theme in [Theme::Light, Theme::Dark] {
            capture("find-hott", theme);
        }
        {
            use super::super::selection::Selection;
            let grid = Grid::read(hwnd);
            let mut state = state.borrow_mut();
            let marks = &state
                .find
                .as_ref()
                .unwrap()
                .pdf
                .as_ref()
                .unwrap()
                .current_hit()
                .unwrap()
                .rects;
            let Sheet::Pdf(pdf) = &state.sheet else {
                unreachable!()
            };
            let image = pdf.layout.image_frame(28, true);
            let scale = image.width / pdf.layout.page(28).width;
            let point = |mark: &crate::document::PageRect| windows::Win32::Foundation::POINT {
                x: grid.px((image.x + (mark.x + mark.width * 0.5) * scale) as f32),
                y: grid.px(
                    32.0 + (image.y + (mark.y + mark.height * 0.5) * scale) as f32 - state.scroll,
                ),
            };
            let start = state
                .document_point(grid, point(marks.first().unwrap()), false)
                .unwrap();
            let end = state
                .document_point(grid, point(marks.last().unwrap()), true)
                .unwrap();
            let mut selection = Selection::new(end);
            selection.extend(start);
            state.selection = Some(selection);
            state.schedule_reader(grid);
        }
        wait_for_reader(&state, hwnd);
        {
            let state = state.borrow();
            let text = state.selection.as_ref().unwrap().payload(None).unwrap();
            assert_eq!(
                String::from_utf16(&text).unwrap().to_lowercase(),
                "type theory"
            );
        }
        state.borrow_mut().load(hwnd, directory.join("Sample.pdf"));
        wait_for_reader(&state, hwnd);
        let crop = |state: &State| {
            let Sheet::Pdf(pdf) = &state.sheet else {
                unreachable!()
            };
            pdf.layout.crop(0)
        };
        let original = crop(&state.borrow());
        for mode in [
            super::super::MarginMode::Vertical,
            super::super::MarginMode::All,
        ] {
            state.borrow_mut().change_margins(hwnd, mode);
            wait_for_reader(&state, hwnd);
            let cropped = crop(&state.borrow());
            assert!(cropped.height < original.height);
            if mode == super::super::MarginMode::Vertical {
                assert_eq!(cropped.width, original.width);
            } else {
                assert!(cropped.width < original.width);
            }
        }
        state
            .borrow_mut()
            .change_margins(hwnd, super::super::MarginMode::Original);
        wait_for_reader(&state, hwnd);
        assert_eq!(crop(&state.borrow()), original);

        state
            .borrow_mut()
            .load(hwnd, directory.join("hott-reference.pdf"));
        wait_for_reader(&state, hwnd);
        resize_window(hwnd, Grid::read(hwnd), 680.0, 912.0);
        state.borrow_mut().toggle_sidebar(hwnd);
        let grid = Grid::read(hwnd);
        {
            let mut state = state.borrow_mut();
            state.jump_to(hwnd, 28);
            state.paint(hwnd, grid, false);
            state.sidebar.page_scroll = 26.0 * 235.0;
            state.schedule_reader(grid);
        }
        wait_for_reader(&state, hwnd);
        println!(
            "HoTT can lose pages: {:?}",
            state.borrow().editable.as_ref()
        );
        state.borrow_mut().sidebar.deletable = true;
        let place = |x: f32, y: f32| windows::Win32::Foundation::POINT {
            x: grid.px(x),
            y: grid.px(y),
        };
        let hover = |x, y| {
            let mut state = state.borrow_mut();
            let hit = state.point_sidebar(grid, place(x, y));
            state.sidebar.set_hover(hit);
            state.advance_chrome(hwnd, f64::INFINITY);
        };
        let icon = {
            let state = state.borrow();
            let Sheet::Pdf(pdf) = &state.sheet else {
                unreachable!()
            };
            state.icon_center(grid, 26, pdf.layout.page(26))
        };
        let all = state.borrow().pdf_count();
        println!("delete icon center: {icon:?}");
        assert!((icon.0 - 130.0).abs() <= 1.0 && icon.1 == 281.0);
        for (selected, y, menu_at, names) in [
            (
                Vec::new(),
                0.0,
                170.0,
                [
                    "page-hovered",
                    "delete-icon-hovered",
                    "right-click-one-page",
                ],
            ),
            (
                vec![26, 27],
                235.0,
                400.0,
                [
                    "hovered-in-a-selection",
                    "delete-icon-hovered-in-a-selection",
                    "right-click-two-pages",
                ],
            ),
        ] {
            state.borrow_mut().sidebar.pages.selected = selected.into_iter().collect();
            for theme in [Theme::Light, Theme::Dark] {
                hover(149.0, 163.0 + y);
                capture(names[0], theme);
                {
                    let mut state = state.borrow_mut();
                    let slot = if y == 0.0 { 26 } else { 27 };
                    let label = state.sidebar.delete_label(slot, state.pdf_count()).unwrap();
                    let pages = state.sidebar.pages.targets(slot);
                    super::super::menu::show_delete(
                        hwnd,
                        &mut state,
                        place(150.0, menu_at),
                        label,
                        pages,
                    );
                }
                capture(names[2], theme);
                state.borrow_mut().menu = None;
                hover(icon.0, icon.1 + y);
                assert!(state.borrow().sidebar.over);
                capture(names[1], theme);
            }
        }
        {
            let mut state = state.borrow_mut();
            state.contrast = Some(super::super::contrast::NIGHT_SKY);
            state.painter.reset_target();
        }
        capture("high-contrast-delete", Theme::Light);
        {
            let mut state = state.borrow_mut();
            state.contrast = None;
            state.painter.reset_target();
            state.editable = Some(Ok(()));
            assert!(state.press_icon(grid, place(icon.0, icon.1 + 235.0)));
            state.sidebar.pressed = None;
            let pages = state.sidebar.pages.targets(27);
            state.delete_pages(hwnd, &pages);
            assert_eq!(state.pdf_count(), all - 2);
            assert!(state.unsaved() && state.sidebar.hover.is_none());
            state.sidebar.pointer = Some((icon.0, icon.1 + 235.0));
            assert!(
                state
                    .point_sidebar(grid, place(icon.0, icon.1 + 235.0))
                    .is_none()
            );
            state.advance_chrome(hwnd, f64::INFINITY);
            state.jump_to(hwnd, 26);
            state.paint(hwnd, grid, false);
            state.sidebar.page_scroll = 25.0 * 235.0;
            state.schedule_reader(grid);
        }
        wait_for_reader(&state, hwnd);
        for theme in [Theme::Light, Theme::Dark] {
            capture("two-pages-deleted", theme);
        }
        {
            let mut state = state.borrow_mut();
            assert!(state.sidebar_hit(grid, place(30.0, 912.0 - 30.0)) == Some(SideHit::Undo));
            state.follow_sidebar(hwnd, SideHit::Undo);
            assert_eq!(state.pdf_count(), all);
            assert!(!state.unsaved());
            state.toggle_sidebar(hwnd);
        }
        wait_for_reader(&state, hwnd);

        let folder = directory.join(format!("save-fixtures-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let made_up = folder.join("made up.pdf");
        std::fs::copy(directory.join("Pages.pdf"), &made_up).unwrap();
        let count = |path: &std::path::Path| {
            crate::document::FixedPdf::open(path, None)
                .unwrap()
                .pages()
                .len()
        };
        let remove_first = || {
            let mut state = state.borrow_mut();
            assert!(state.editable.as_ref().is_some_and(|result| result.is_ok()));
            state.delete_pages(hwnd, &std::collections::BTreeSet::from([0]));
        };
        state.borrow_mut().load(hwnd, made_up.clone());
        wait_for_reader(&state, hwnd);
        remove_first();
        assert_eq!(count(&made_up), 3);
        state.borrow_mut().save(hwnd);
        assert!(!state.borrow().commands()[1] && !state.borrow().commands()[2]);
        wait_for_reader(&state, hwnd);
        assert_eq!((count(&made_up), state.borrow().pdf_count()), (2, 2));
        assert!(!state.borrow().unsaved() && !state.borrow().busy());

        let copy = folder.join("copy.pdf");
        remove_first();
        for _ in 0..2 {
            state.borrow_mut().save_copy(hwnd, copy.clone());
            wait_for_reader(&state, hwnd);
            assert_eq!((count(&copy), count(&made_up)), (1, 2));
            assert_eq!(state.borrow().name, "copy.pdf");
            assert!(!state.borrow().unsaved());
            state.borrow_mut().load(hwnd, made_up.clone());
            wait_for_reader(&state, hwnd);
            remove_first();
        }
        let changed = std::fs::read(directory.join("Pages.pdf")).unwrap();
        std::fs::write(&made_up, &changed).unwrap();
        state.borrow_mut().save(hwnd);
        wait_for_reader(&state, hwnd);
        assert_eq!(std::fs::read(&made_up).unwrap(), changed);
        {
            let mut state = state.borrow_mut();
            assert!(state.unsaved() && !state.busy());
            assert_eq!(state.pdf_count(), 1);
            let (title, text) = state.alert.take().unwrap();
            assert_eq!(title, "The PDF wasn’t saved");
            assert!(text.starts_with("Another app changed this file"));
            state.saves.edits.clear();
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        std::fs::remove_dir_all(&folder).unwrap();

        let headed = directory.join("Headed.docx");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&headed).unwrap());
            zip.start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            write!(&mut zip, r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#).unwrap();
            for (level, title) in [
                (0, "Introduction"),
                (1, "1.1 Purpose and applicability"),
                (0, "2 The fundamentals"),
            ] {
                write!(&mut zip, r#"<w:p><w:pPr><w:outlineLvl w:val="{level}"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t>{title}</w:t></w:r></w:p>"#).unwrap();
                for _ in 0..34 {
                    write!(&mut zip, r#"<w:p><w:pPr><w:spacing w:after="240"/></w:pPr><w:r><w:t>A reader paragraph about layout and headings.</w:t></w:r></w:p>"#).unwrap();
                }
            }
            write!(&mut zip, "</w:body></w:document>").unwrap();
            zip.finish().unwrap();
        }
        state.borrow_mut().load(hwnd, headed);
        wait_for_reader(&state, hwnd);
        state.borrow_mut().toggle_sidebar(hwnd);
        let grid = Grid::read(hwnd);
        {
            let mut state = state.borrow_mut();
            state.paint(hwnd, grid, false);
            assert_eq!(grid.dip(grid.width), 1000.0);
            assert_eq!(state.sidebar.rows.len(), 3);
            assert!(state.sidebar.rows[1].x > state.sidebar.rows[0].x);
            let before = state.scroll;
            state.follow_sidebar(hwnd, SideHit::Outline(1));
            assert!(state.scroll > before + 912.0);
            state.paint(hwnd, grid, false);
            assert!(state.sidebar.rows[1].active);
            state.scroll = 0.0;
            state.paint(hwnd, grid, false);
        }
        for theme in [Theme::Light, Theme::Dark] {
            capture("sidebar-flow-contents", theme);
        }
        {
            let mut state = state.borrow_mut();
            state.open_find(hwnd);
            state
                .find
                .as_mut()
                .unwrap()
                .replace("READER PARAGRAPH".encode_utf16());
            state.search(hwnd);
            let bar = state.find.as_ref().unwrap();
            let find = bar.flow.as_ref().unwrap();
            assert_eq!(find.hits.len(), 102);
            let first = find.current;
            state.step_find(hwnd, true);
            assert_eq!(
                state.find.as_ref().unwrap().flow.as_ref().unwrap().current,
                (first + 1) % 102
            );
            state.step_find(hwnd, false);
            assert_eq!(
                state.find.as_ref().unwrap().flow.as_ref().unwrap().current,
                first
            );
            let mut selection = super::super::selection::Selection::new(
                super::super::selection::Point::Flow(0, 12),
            );
            selection.extend(super::super::selection::Point::Flow(0, 0));
            let text = selection.payload(state.painter.flow()).unwrap();
            assert_eq!(String::from_utf16(&text).unwrap(), "Introduction");
        }

        let mut panel = Panel::new(super::super::settings::Values::default());
        assert!(panel.notices.len() > 50);
        assert_eq!(panel.notices[0].name, "Griffo");
        assert!(panel.notices.iter().any(|notice| notice.name == "windows"));
        assert!(!panel.notices.iter().any(|notice| notice.name == "objc2"));
        let fonts = state.borrow().painter.font_names();
        assert!(fonts.iter().any(|name| name == "Arial"));
        for &theme in &[Theme::Light, Theme::Dark] {
            for (name, page) in [
                ("settings", Page::Settings),
                ("settings-motion", Page::Settings),
                ("settings-margins-vertical", Page::Settings),
                ("settings-margins-all", Page::Settings),
                ("settings-color", Page::Settings),
                ("settings-fonts", Page::Settings),
                ("about", Page::About),
                ("licenses", Page::Licenses),
                ("license-open", Page::Licenses),
                ("license-arrayvec", Page::Licenses),
            ] {
                panel.page(page);
                panel.values = super::super::settings::Values::default();
                panel.values.colors.reduce_motion = name == "settings-motion";
                if name == "settings-margins-vertical" {
                    panel.values.margins = super::super::MarginMode::Vertical;
                }
                if name == "settings-margins-all" {
                    panel.values.margins = super::super::MarginMode::All;
                }
                if name == "settings-color" {
                    let row = super::super::settings::ColorRow::Accent;
                    panel.picker = Some(row);
                    panel
                        .values
                        .colors
                        .accent
                        .enter(Rgb(0, 133, 126), row.presets(), theme);
                }
                if name == "settings-fonts" {
                    panel.font_menu =
                        Some(super::super::settings::FontMenu::new(fonts.clone(), ""));
                }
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
                if name == "licenses" || name == "license-arrayvec" {
                    let expected = if theme == Theme::Light {
                        0x8A8A8A
                    } else {
                        0x8C8C8C
                    };
                    let length = if name == "licenses" { 112.0 } else { 104.0 };
                    let sample =
                        |x, y| pixels[(grid.px(y) * grid.width + grid.px(x)) as usize] & 0xFFFFFF;
                    assert_eq!(sample(485.0, 41.0), expected);
                    assert_eq!(sample(485.0, 40.0 + length - 2.0), expected);
                    assert_ne!(sample(485.0, 40.0 + length + 1.0), expected);
                }
                std::fs::write(
                    directory.join(format!("{name}-{theme:?}.bmp")),
                    path_bmp(pixels, grid),
                )
                .unwrap();
            }
        }
        {
            use super::super::settings::{self, ColorRow};
            use windows::Win32::{
                Foundation::{LPARAM, WPARAM},
                UI::{
                    Input::KeyboardAndMouse::VK_RETURN,
                    WindowsAndMessaging::{WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP},
                },
            };
            let send = |message, key, param| {
                settings::input(hwnd, message, WPARAM(key), LPARAM(param), &state)
            };
            let click = |x, y| {
                let grid = Grid::read(hwnd);
                let point = ((grid.px(y) << 16) | grid.px(x)) as isize;
                send(WM_LBUTTONDOWN, 0, point);
                send(WM_LBUTTONUP, 0, point);
            };
            panel.page(Page::Settings);
            {
                let words = state.borrow().painter.choice_words(&panel);
                let appearance = &words[..3];
                assert!((appearance[1].left - appearance[0].right - 20.0).abs() < 0.01);
                assert!((appearance[2].left - appearance[1].right - 20.0).abs() < 0.01);
                resize_window(hwnd, Grid::read(hwnd), 492.0, panel.height());
                state.borrow_mut().sheet = Sheet::Panel(panel);
                click((words[6].left + words[6].right) * 0.5, words[6].top + 10.0);
            }
            assert!(state.borrow().values.margins == super::super::MarginMode::Vertical);
            click(364.0, 188.0);
            assert_eq!(Grid::read(hwnd).dip(Grid::read(hwnd).height), 400.0);
            click(307.0, 271.0);
            click(405.0, 188.0);
            for key in b"#00857E" {
                send(WM_CHAR, usize::from(*key), 0);
            }
            send(WM_KEYDOWN, VK_RETURN.0.into(), 0);
            assert_eq!(
                state.borrow().values.colors.accent.custom,
                Some(Rgb(0, 133, 126))
            );
            click(160.0, 320.0);
            assert!(state.borrow().values.colors.select.choice == crate::colors::Choice::Preset(0));
            click(170.0, 268.0);
            assert_eq!(Grid::read(hwnd).dip(Grid::read(hwnd).height), 520.0);
            for key in b"Arial" {
                send(WM_CHAR, usize::from(*key), 0);
            }
            send(WM_KEYDOWN, VK_RETURN.0.into(), 0);
            assert_eq!(state.borrow().values.font, "Arial");
            {
                let mut state = state.borrow_mut();
                let Sheet::Panel(panel) = &mut state.sheet else {
                    unreachable!()
                };
                panel.page(Page::Licenses);
                assert_eq!(panel.color_top(ColorRow::Select), 218.0);
                resize_window(hwnd, Grid::read(hwnd), 492.0, panel.height());
            }
            for key in b"arrayv" {
                send(WM_CHAR, usize::from(*key), 0);
            }
            send(WM_KEYDOWN, VK_RETURN.0.into(), 0);
            let (start, end) = {
                let state = state.borrow();
                let Sheet::Panel(panel) = &state.sheet else {
                    unreachable!()
                };
                let notice = panel.expanded.as_ref().unwrap();
                assert_eq!(panel.notices[notice.index].name, "arrayvec");
                assert!(
                    String::from_utf16(&notice.text)
                        .unwrap()
                        .contains("Permission is hereby granted")
                );
                let grid = Grid::read(hwnd);
                let point = |offset| {
                    let (mut x, mut y) = (0.0, 0.0);
                    let mut metric = DWRITE_HIT_TEST_METRICS::default();
                    unsafe {
                        notice
                            .layout
                            .HitTestTextPosition(offset, false, &mut x, &mut y, &mut metric)
                            .unwrap()
                    };
                    let y = panel.row_top(notice.index) + 36.0 + y + metric.height / 2.0;
                    ((grid.px(y) << 16) | grid.px(24.0 + x)) as isize
                };
                (point(0), point(9))
            };
            send(WM_LBUTTONDOWN, 0, start);
            send(WM_LBUTTONUP, 0, end);
            let state = state.borrow();
            let Sheet::Panel(panel) = &state.sheet else {
                unreachable!()
            };
            let text = panel.expanded.as_ref().unwrap().selected().unwrap();
            assert_eq!(String::from_utf16(text).unwrap(), "Copyright");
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
                keyboard_focus: None,
                title_alpha: 0.0,
                contrast: None,
                caption_alpha: None,
                sheet: &Sheet::Empty,
                name: "",
                note: "",
                unsaved: false,
                commands: [false; 7],
                center,
                active: true,
                hover: None,
                pressed: false,
                open_hover: false,
                maximized: false,
                scroll: 0.0,
                sidebar: &Sidebar::default(),
                find: None,
                menu: None,
                selection: None,
                colors: Prefs::default(),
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
                pdf: &[],
                thumbs: &[],
                pictures: &RefCell::default(),
                text: &painter.text,
                label: &painter.label,
                body: &painter.body,
                moon: &painter.moon,
                rounded: &painter.rounded,
                contrast: None,
                grid,
                bounds,
                flow: None,
                math_glyphs: &RefCell::default(),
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
