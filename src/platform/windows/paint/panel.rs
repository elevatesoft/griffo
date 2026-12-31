use std::io::Cursor;

use super::*;
use crate::platform::windows::settings::{Control, Page, Panel, choice_words};

impl SheetPaint<'_> {
    pub(super) unsafe fn draw_panel(&self, scene: &Scene<'_>, panel: &Panel, theme: Theme) {
        let ink = ink(theme);
        let sub = gray(theme, 0x6B, 0x9A);
        unsafe {
            self.caption(scene, theme, true);
            self.text(panel.title(), self.label, rect(24.0, 8.0, 190.0, 24.0), ink);
            let corner = Control::Corner;
            let color = if panel.hover == Some(corner) || panel.focus == Some(corner) {
                ink
            } else {
                sub
            };
            self.status(panel.corner(), self.bounds.right - 62.0, color);
            if panel.focus == Some(corner) {
                self.focus(
                    rect(
                        self.bounds.right - 119.0,
                        5.0,
                        self.bounds.right - 57.0,
                        27.0,
                    ),
                    ink,
                );
            }
            match panel.page {
                Page::Settings => {
                    for (name, y) in [
                        ("Appearance", 58.0),
                        ("Reduce motion", 98.0),
                        ("Page margins", 138.0),
                        ("Accent color", 178.0),
                        ("Select color", 218.0),
                        ("Interface font", 258.0),
                    ] {
                        self.word(name, 24.0, y, if y < 120.0 { ink } else { sub });
                    }
                    for word in choice_words(panel, |label, selected| {
                        word_layout(self.text, self.body, label, 464.0, selected)
                            .map_or(0.0, |(_, width)| width)
                    }) {
                        let color = if word.selected || panel.hover == Some(word.control) {
                            ink
                        } else {
                            sub
                        };
                        self.write(word.label, word.x, word.y, color, word.selected);
                        if panel.focus == Some(word.control) {
                            self.focus(
                                rect(
                                    word.x - 4.0,
                                    word.y - 2.0,
                                    word.x + word.width + 4.0,
                                    word.y + 22.0,
                                ),
                                ink,
                            );
                        }
                    }
                    self.word("Original", 152.0, 138.0, sub);
                    self.word("System font", 152.0, 258.0, sub);
                }
                Page::About => {
                    if let Ok(icon) = about_icon(self.device, theme, self.grid.dpi) {
                        let size = icon.GetSize();
                        let margin = (size.width * 4.0 / 96.0).round();
                        self.device.DrawBitmap(
                            &icon,
                            Some(&rect(24.0, 56.0, 120.0, 152.0)),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&rect(
                                margin,
                                margin,
                                size.width - margin,
                                size.height - margin,
                            )),
                        );
                    }
                    self.write("Griffo", 152.0, 74.0, ink, true);
                    self.word(
                        concat!("Version ", env!("CARGO_PKG_VERSION")),
                        152.0,
                        94.0,
                        sub,
                    );
                    self.word("MIT License, © 2026 Elevatesoft", 152.0, 114.0, sub);
                    for (label, text, top, action) in [
                        ("GitHub", "elevatesoft/griffo", 178.0, Control::GitHub),
                        ("Problems", "Report a problem", 218.0, Control::Problems),
                        (
                            "Licenses",
                            "Griffo and open-source libraries",
                            258.0,
                            Control::Notices,
                        ),
                    ] {
                        self.word(label, 24.0, top, ink);
                        let color = if panel.pressed == Some(action) {
                            sub
                        } else {
                            ink
                        };
                        let width = self.write(text, 152.0, top, color, false);
                        let weight = self.grid.stroke(if panel.hover == Some(action) {
                            2.0
                        } else {
                            1.0
                        });
                        let y = self.grid.snap(top + 18.0);
                        self.fill(rect(152.0, y, 152.0 + width, y + weight), color);
                        if panel.focus == Some(action) {
                            self.focus(rect(148.0, top - 2.0, 156.0 + width, top + 22.0), ink);
                        }
                    }
                }
                Page::Licenses => {
                    self.clip_paper(self.grid.snap(32.0));
                    if panel.notices.is_empty() {
                        self.word(
                            "License notices are not bundled in this development build.",
                            24.0,
                            48.0,
                            sub,
                        );
                    }
                    for (index, notice) in panel.notices.iter().enumerate() {
                        let top = panel.row_top(index);
                        if (32.0 - 28.0..self.bounds.bottom).contains(&top) {
                            let action = Control::Notice(index);
                            if [panel.hover, panel.focus].contains(&Some(action)) {
                                self.set(gray(theme, 0xD4, 0x4F));
                                self.device.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: rect(16.0, top, 476.0, top + 28.0),
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    self.brush,
                                );
                            }
                            self.word(&notice.name, 24.0, top + 4.0, ink);
                            self.word(&notice.license, 316.0, top + 4.0, sub);
                        }
                        if let Some(row) = &panel.expanded
                            && row.index == index
                        {
                            if let Some((start, end)) = row.selection {
                                for mark in super::super::text_hit::rects(
                                    &row.layout,
                                    start.min(end)..start.max(end),
                                    24.0,
                                    top + 36.0,
                                ) {
                                    self.fill(
                                        rect(
                                            mark.left,
                                            mark.top,
                                            mark.left + mark.width,
                                            mark.top + mark.height,
                                        ),
                                        gray(theme, 0xD4, 0x4F),
                                    );
                                }
                            }
                            self.set(ink);
                            self.device.DrawTextLayout(
                                point(24.0, top + 36.0),
                                &row.layout,
                                self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                    }
                    let view = self.bounds.bottom - 48.0;
                    let max = panel.max_scroll(self.bounds.bottom);
                    if max > 0.0 && view > 0.0 {
                        let height = (if panel.expanded.is_some() {
                            104.0_f32
                        } else {
                            112.0
                        })
                        .min(view);
                        let top = 40.0 + (view - height) * panel.scroll / max;
                        self.set(gray(theme, 0x8A, 0x8C));
                        self.device.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: rect(482.0, top, 488.0, top + height),
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            self.brush,
                        );
                    }
                    self.device.PopAxisAlignedClip();
                }
            }
        }
    }

    unsafe fn word(&self, text: &str, x: f32, y: f32, rgb: Rgb) {
        unsafe {
            self.text(
                text,
                self.body,
                rect(
                    self.grid.snap(x),
                    self.grid.snap(y),
                    self.bounds.right - 16.0,
                    self.grid.snap(y + 20.0),
                ),
                rgb,
            )
        }
    }

    unsafe fn write(&self, text: &str, x: f32, y: f32, rgb: Rgb, bold: bool) -> f32 {
        unsafe {
            let Ok((layout, width)) = word_layout(
                self.text,
                self.body,
                text,
                self.bounds.right - x - 16.0,
                bold,
            ) else {
                return 0.0;
            };
            self.set(rgb);
            self.device.DrawTextLayout(
                point(self.grid.snap(x), self.grid.snap(y)),
                &layout,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
            width
        }
    }

    unsafe fn focus(&self, bounds: D2D_RECT_F, rgb: Rgb) {
        unsafe {
            self.set(rgb);
            self.device.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: bounds,
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                self.brush,
                self.grid.stroke(2.0),
                None::<&ID2D1StrokeStyle>,
            );
        }
    }
}

fn about_icon(device: &ID2D1RenderTarget, theme: Theme, dpi: u32) -> Result<ID2D1Bitmap> {
    use windows::Win32::Foundation::E_FAIL;
    use windows::core::Error;
    let bytes: &[u8] = match (theme, dpi <= 96) {
        (Theme::Light, true) => include_bytes!("../../../../windows/griffo-light-96.png"),
        (Theme::Dark, true) => include_bytes!("../../../../windows/griffo-dark-96.png"),
        (Theme::Light, false) => include_bytes!("../../../../windows/griffo-light-256.png"),
        (Theme::Dark, false) => include_bytes!("../../../../windows/griffo-dark-256.png"),
    };
    let mut reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .map_err(|_| Error::from_hresult(E_FAIL))?;
    let mut data = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?
    ];
    let info = reader
        .next_frame(&mut data)
        .map_err(|_| Error::from_hresult(E_FAIL))?;
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    unsafe {
        device.CreateBitmap(
            D2D_SIZE_U {
                width: info.width,
                height: info.height,
            },
            Some(data.as_ptr().cast()),
            info.width * 4,
            &D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            },
        )
    }
}
