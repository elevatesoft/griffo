use super::*;
use crate::platform::windows::menu::{Commands, INSET, Menu, ROW, ZOOM};

impl SheetPaint<'_> {
    pub(super) unsafe fn draw_menu(
        &self,
        menu: &Menu,
        commands: &Commands,
        sheet: &Sheet,
        title_left: f32,
        theme: Theme,
    ) {
        let (x, y) = menu.origin(self.grid, title_left);
        let (width, height) = menu.size();
        let snap = |value| self.grid.snap(value);
        let edge = self.grid.stroke(1.0);
        let shape = |inset: f32, drop: f32, radius: f32| D2D1_ROUNDED_RECT {
            rect: rect(
                x + inset,
                y + drop + inset,
                snap(x + width) - inset,
                snap(y + height) + drop - inset,
            ),
            radiusX: radius,
            radiusY: radius,
        };
        let secondary = self.tone(theme, Role::Text, 0x6B, 0x9A);
        let off = self.tone(theme, Role::Disabled, 0xA3, 0x6A);
        unsafe {
            self.set(Rgb(0, 0, 0));
            let shadow = if self.contrast.is_none() {
                -10..24
            } else {
                0..0
            };
            for step in shadow {
                let grow = step as f32 + 0.5;
                self.brush
                    .SetOpacity(0.141 / (1.0 + (1.7 * grow / 8.0).exp()));
                self.device.DrawRoundedRectangle(
                    &shape(-grow, 8.0, (8.0 + grow).max(0.0)),
                    self.brush,
                    1.0,
                    None::<&ID2D1StrokeStyle>,
                );
            }
            self.brush.SetOpacity(1.0);
            self.set(self.tone(theme, Role::Text, 0xDC, 0x47));
            self.device
                .FillRoundedRectangle(&shape(0.0, 0.0, 8.0), self.brush);
            self.set(self.tone(theme, Role::Paper, 0xFF, 0x26));
            self.device
                .FillRoundedRectangle(&shape(edge, 0.0, 8.0 - edge), self.brush);
            for top in [137.0, 210.0].into_iter().filter(|_| menu.commands()) {
                let top = snap(y + top);
                self.fill(
                    rect(x + edge, top, snap(x + width) - edge, top + edge),
                    self.tone(theme, Role::Text, 0xDA, 0x3D),
                );
            }
            for (index, (label, shortcut, top)) in menu.rows().into_iter().enumerate() {
                let on = menu.on(index, commands);
                let top = y + top;
                let left = x + INSET;
                if menu.selected == Some(index) {
                    self.set(self.tone(theme, Role::Highlight, 0xED, 0x38));
                    self.device.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: rect(
                                snap(left),
                                snap(top),
                                snap(x + width - INSET),
                                snap(top + ROW),
                            ),
                            radiusX: 4.0,
                            radiusY: 4.0,
                        },
                        self.brush,
                    );
                }
                let tint = |normal| match (on, menu.selected == Some(index)) {
                    (false, _) => off,
                    (true, true) => self.on_highlight(normal),
                    (true, false) => normal,
                };
                let words = tint(self.ink(theme));
                self.write(label, left + 12.0, top + 6.0, words, false);
                self.right_text(
                    shortcut,
                    snap(left + 242.0),
                    tint(secondary),
                    self.body,
                    top + 6.0,
                    20.0,
                );
                if index == ZOOM {
                    let percent = match sheet {
                        Sheet::Pdf(pdf) => format!("{:.0}%", pdf.zoom() * 100.0),
                        _ => "100%".into(),
                    };
                    let width = word_layout(self.text, self.body, &percent, 56.0, false)
                        .map_or(0.0, |(_, width)| width);
                    self.write(
                        &percent,
                        left + 190.0 - width * 0.5,
                        top + 6.0,
                        words,
                        false,
                    );
                    self.set(tint(self.tone(theme, Role::Text, 0x48, 0xC0)));
                    let middle = snap(top + 16.0);
                    for center in [144.0, 236.0] {
                        let center = snap(left + center);
                        self.line(
                            point(center - 4.5, middle),
                            point(center + 4.5, middle),
                            1.4,
                        );
                    }
                    let center = snap(left + 236.0);
                    self.line(
                        point(center, middle - 4.5),
                        point(center, middle + 4.5),
                        1.4,
                    );
                }
            }
        }
    }
}
