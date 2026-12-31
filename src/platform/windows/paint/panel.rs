use std::io::Cursor;

use super::*;
use crate::{
    colors::{Choice, by_theme},
    platform::windows::settings::{
        ColorRow, Control, FONT_ROW, FONT_TOP, HUES, Page, Panel, SYSTEM_FONT, choice_words,
        field_point,
    },
};

impl SheetPaint<'_> {
    pub(super) unsafe fn draw_panel(&self, scene: &Scene<'_>, panel: &Panel, theme: Theme) {
        let ink = self.ink(theme);
        let sub = self.tone(theme, Role::Text, 0x6B, 0x9A);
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
                Page::Settings => self.draw_settings(panel, theme),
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
                            self.marks(&panel.values.colors, theme).accent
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
                            let lit = [panel.hover, panel.focus].contains(&Some(action));
                            let tint = |normal| {
                                if lit {
                                    self.on_highlight(normal)
                                } else {
                                    normal
                                }
                            };
                            if lit {
                                self.set(self.tone(theme, Role::Highlight, 0xD4, 0x4F));
                                self.device.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: rect(16.0, top, 476.0, top + 28.0),
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    self.brush,
                                );
                            }
                            self.word(&notice.name, 24.0, top + 4.0, tint(ink));
                            self.word(&notice.license, 316.0, top + 4.0, tint(sub));
                        }
                        if let Some(row) = &panel.expanded
                            && row.index == index
                        {
                            self.set(ink);
                            self.device.DrawTextLayout(
                                point(24.0, top + 36.0),
                                &row.layout,
                                self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                            if let Some((start, end)) = row.selection {
                                self.selected_text(
                                    &row.layout,
                                    start.min(end)..start.max(end),
                                    (24.0, top + 36.0),
                                    self.marks(&panel.values.colors, theme),
                                );
                            }
                        }
                    }
                    let max = panel.max_scroll(self.bounds.bottom);
                    self.scroll_thumb(
                        40.0,
                        self.bounds.bottom - 8.0,
                        if panel.expanded.is_some() {
                            104.0
                        } else {
                            112.0
                        },
                        panel.scroll,
                        max,
                        theme,
                    );
                    self.device.PopAxisAlignedClip();
                }
            }
        }
    }

    unsafe fn draw_settings(&self, panel: &Panel, theme: Theme) {
        let ink = self.ink(theme);
        let sub = self.tone(theme, Role::Text, 0x6B, 0x9A);
        let line = self.tone(theme, Role::Text, 0xC8, 0x3D);
        let marks = self.marks(&panel.values.colors, theme);
        unsafe {
            for (label, y) in [
                ("Appearance", 58.0),
                ("Reduce motion", 98.0),
                ("Page margins", 138.0),
                ("Accent color", panel.color_top(ColorRow::Accent)),
                ("Select color", panel.color_top(ColorRow::Select)),
                ("Interface font", panel.font_top()),
            ] {
                self.word(label, 24.0, y, ink);
            }
            for word in choice_words(panel, |label, selected| {
                word_layout(self.text, self.body, label, 464.0, selected)
                    .map_or(0.0, |(_, width)| width)
            }) {
                let rgb = if word.selected || panel.hover == Some(word.control) {
                    ink
                } else {
                    sub
                };
                self.write(word.label, word.left, word.top, rgb, word.selected);
                if panel.focus == Some(word.control) {
                    self.focus(
                        rect(
                            word.left - 4.0,
                            word.top - 2.0,
                            word.right + 4.0,
                            word.top + 22.0,
                        ),
                        marks.accent,
                    );
                }
            }
            for row in [ColorRow::Accent, ColorRow::Select] {
                let top = panel.color_top(row);
                let pick = row.pick(&panel.values.colors);
                let palette = row.presets();
                for (index, &pair) in palette.iter().enumerate() {
                    let center = 160.0 + 32.0 * index as f32;
                    let control = Control::Color(row, Choice::Preset(index));
                    self.set(by_theme(pair, theme));
                    self.device
                        .FillEllipse(&ellipse(center, top + 10.0, 8.0), self.brush);
                    if pick.choice == Choice::Preset(index) || panel.focus == Some(control) {
                        self.ring(center, top + 10.0, 11.0, ink, 2.0);
                    }
                }
                if let Some(custom) = pick.custom {
                    self.set(custom);
                    self.device
                        .FillEllipse(&ellipse(364.0, top + 10.0, 8.0), self.brush);
                } else {
                    self.ring(364.0, top + 10.0, 7.5, sub, 1.0);
                }
                if pick.choice == Choice::Custom
                    || panel.focus == Some(Control::Color(row, Choice::Custom))
                {
                    self.ring(364.0, top + 10.0, 11.0, ink, 2.0);
                }
                let edit = panel.hex_input.as_ref().filter(|(kind, _)| *kind == row);
                let value = edit.map_or_else(
                    || pick.typed(palette, theme).to_string(),
                    |(_, text)| text.clone(),
                );
                self.word(&value, 392.0, top, ink);
                let focused = edit.is_some() || panel.focus == Some(Control::Hex(row));
                self.fill(
                    rect(
                        392.0,
                        top + 21.0,
                        468.0,
                        top + if focused { 23.0 } else { 22.0 },
                    ),
                    if focused { marks.accent } else { line },
                );
                if panel.picker == Some(row) {
                    self.color_field(
                        top + 34.0,
                        pick.custom.unwrap_or_else(|| pick.typed(palette, theme)),
                    );
                }
            }
            let top = panel.font_top();
            let family = if panel.values.font.is_empty() {
                SYSTEM_FONT
            } else {
                &panel.values.font
            };
            let query = panel
                .font_menu
                .as_ref()
                .map(|menu| menu.query.as_str())
                .filter(|query| !query.is_empty())
                .unwrap_or(family);
            self.word(query, 152.0, top, ink);
            let expanded = panel.font_menu.is_some();
            self.fill(
                rect(
                    152.0,
                    top + 21.0,
                    468.0,
                    top + if expanded { 23.0 } else { 22.0 },
                ),
                if expanded || panel.focus == Some(Control::FontField) {
                    marks.accent
                } else {
                    line
                },
            );
            if let Some(menu) = &panel.font_menu {
                self.device.PushAxisAlignedClip(
                    &rect(144.0, FONT_TOP, 476.0, 512.0),
                    D2D1_ANTIALIAS_MODE_ALIASED,
                );
                for (index, name) in menu
                    .visible
                    .iter()
                    .enumerate()
                    .skip((menu.scroll / FONT_ROW) as usize)
                {
                    let top = FONT_TOP + index as f32 * FONT_ROW - menu.scroll;
                    if top >= 512.0 {
                        break;
                    }
                    let selected =
                        index == menu.active || panel.hover == Some(Control::FontItem(index));
                    if selected {
                        self.set(marks.select);
                        self.device.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: rect(144.0, top, 476.0, top + FONT_ROW),
                                radiusX: 4.0,
                                radiusY: 4.0,
                            },
                            self.brush,
                        );
                    }
                    let preview = if name == SYSTEM_FONT {
                        Ok(self.body.clone())
                    } else {
                        font_format(self.text, 14.0, name)
                    };
                    if let Ok(preview) = preview {
                        self.text(
                            name,
                            &preview,
                            rect(152.0, top + 4.0, 468.0, top + 24.0),
                            if selected { marks.select_ink } else { ink },
                        );
                    }
                }
                self.device.PopAxisAlignedClip();
                self.scroll_thumb(318.0, 512.0, 32.0, menu.scroll, menu.limit(), theme);
            }
        }
    }

    unsafe fn color_field(&self, y: f32, rgb: Rgb) {
        unsafe {
            let fill = |stops: &[D2D1_GRADIENT_STOP], start, end| {
                if let Ok(stops) = self.device.CreateGradientStopCollection(
                    stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                ) && let Ok(brush) = self.device.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: start,
                        endPoint: end,
                    },
                    None,
                    &stops,
                ) {
                    self.device
                        .FillRectangle(&rect(152.0, y, 468.0, y + 80.0), &brush);
                }
            };
            let hue = std::array::from_fn::<_, 7, _>(|i| D2D1_GRADIENT_STOP {
                position: i as f32 / 6.0,
                color: color(HUES[i]),
            });
            fill(&hue, point(152.0, y), point(468.0, y));
            let shade = [
                (0.0, 1.0, 1.0),
                (0.5, 1.0, 0.0),
                (0.5, 0.0, 0.0),
                (1.0, 0.0, 1.0),
            ]
            .map(|(position, level, a)| D2D1_GRADIENT_STOP {
                position,
                color: D2D1_COLOR_F {
                    r: level,
                    g: level,
                    b: level,
                    a,
                },
            });
            fill(&shade, point(152.0, y), point(152.0, y + 80.0));
            let (x, dy) = field_point(rgb);
            let (x, y) = (152.0 + 316.0 * x, y + 80.0 * dy);
            self.ring(x, y, 7.5, Rgb(0, 0, 0), 1.0);
            self.ring(x, y, 6.0, Rgb(255, 255, 255), 2.0);
        }
    }

    unsafe fn ring(&self, x: f32, y: f32, radius: f32, rgb: Rgb, stroke: f32) {
        unsafe {
            self.set(rgb);
            self.device.DrawEllipse(
                &ellipse(x, y, radius),
                self.brush,
                self.grid.stroke(stroke),
                None::<&ID2D1StrokeStyle>,
            );
        }
    }

    unsafe fn scroll_thumb(
        &self,
        top: f32,
        bottom: f32,
        length: f32,
        scroll: f32,
        max: f32,
        theme: Theme,
    ) {
        if max <= 0.0 || bottom - top < length {
            return;
        }
        let y = top + (bottom - top - length) * scroll / max;
        unsafe {
            self.set(self.tone(theme, Role::Text, 0x8A, 0x8C));
            self.device.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect(482.0, y, 488.0, y + length),
                    radiusX: 3.0,
                    radiusY: 3.0,
                },
                self.brush,
            );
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

    pub(super) unsafe fn write(&self, text: &str, x: f32, y: f32, rgb: Rgb, bold: bool) -> f32 {
        unsafe { self.write_as(self.body, text, x, y, rgb, bold) }
    }

    pub(super) unsafe fn write_as(
        &self,
        format: &IDWriteTextFormat,
        text: &str,
        x: f32,
        y: f32,
        rgb: Rgb,
        bold: bool,
    ) -> f32 {
        unsafe {
            let Ok((layout, width)) =
                word_layout(self.text, format, text, self.bounds.right - x - 16.0, bold)
            else {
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

    pub(super) unsafe fn focus(&self, bounds: D2D_RECT_F, rgb: Rgb) {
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
