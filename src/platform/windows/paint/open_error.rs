use super::*;
use crate::platform::windows::opening::{Failure, Paper};
use windows::Win32::Foundation::POINT;

const LEFT: f32 = 56.0;
const TOP: f32 = 88.0;

impl Painter {
    pub fn failure_link(&self, failure: &Failure, name: &str, grid: Grid, at: POINT) -> bool {
        let x = grid.dip(at.x);
        let y = grid.dip(at.y);
        if x < LEFT || y < TOP + 32.0 || failure.action.is_none() {
            return false;
        }
        FailureText::new(&self.text, &self.body, grid, failure, name)
            .ok()
            .and_then(|text| text.link.map(|link| (text.link_y, link)))
            .is_some_and(|(top, link)| {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                unsafe { link.GetMetrics(&mut metrics) }.is_ok()
                    && x < LEFT + metrics.width
                    && (top..top + metrics.height).contains(&y)
            })
    }
}

impl SheetPaint<'_> {
    pub(super) unsafe fn draw_failure(
        &self,
        factory: &ID2D1Factory,
        scene: &Scene<'_>,
        failure: &Failure,
        theme: Theme,
    ) {
        unsafe {
            if failure.paper != Paper::Plain {
                self.fill(self.bounds, self.tone(theme, Role::Disabled, 0xCF, 0x4F));
                let face = self.paper(theme);
                let reverse = self.tone(theme, Role::Text, 0xEB, 0x33);
                match failure.paper {
                    Paper::Torn => {
                        self.failure_shape(factory, TORN_BACK, reverse);
                        self.failure_shape(factory, TORN_FRONT, face);
                    }
                    Paper::Folded => {
                        let bottom = self.bounds.bottom * 372.0 / 653.0;
                        self.fill(rect(0.0, 0.0, self.bounds.right, bottom), face);
                        self.failure_shape(factory, FOLD, reverse);
                    }
                    Paper::Plain => {}
                }
            }
            if let Ok(text) = FailureText::new(self.text, self.body, self.grid, failure, scene.name)
            {
                let draw = |layout: &IDWriteTextLayout, y: f32, color| {
                    self.set(color);
                    self.device.DrawTextLayout(
                        point(self.grid.snap(LEFT), self.grid.snap(y)),
                        layout,
                        self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                };
                let secondary = self.tone(theme, Role::Text, 0x6B, 0x9A);
                draw(&text.name, TOP, self.ink(theme));
                draw(&text.detail, text.detail_y, secondary);
                if let Some(link) = text.link {
                    draw(
                        &link,
                        text.link_y,
                        if scene.open_hover {
                            secondary
                        } else {
                            self.ink(theme)
                        },
                    );
                }
            }
        }
    }

    unsafe fn failure_shape(&self, factory: &ID2D1Factory, points: &[(f32, f32)], color: Rgb) {
        let draw = || -> Result<()> {
            unsafe {
                let shape = factory.CreatePathGeometry()?;
                let sink = shape.Open()?;
                let scale = |(x, y)| {
                    point(
                        x * self.bounds.right / 480.0,
                        y * self.bounds.bottom / 653.0,
                    )
                };
                sink.BeginFigure(scale(points[0]), D2D1_FIGURE_BEGIN_FILLED);
                for &pair in &points[1..] {
                    sink.AddLine(scale(pair));
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                self.set(color);
                self.device
                    .FillGeometry(&shape, self.brush, None::<&ID2D1Brush>);
                Ok(())
            }
        };
        let _ = draw();
    }
}

struct FailureText {
    name: IDWriteTextLayout,
    detail: IDWriteTextLayout,
    detail_y: f32,
    link: Option<IDWriteTextLayout>,
    link_y: f32,
}

impl FailureText {
    fn new(
        factory: &IDWriteFactory,
        format: &IDWriteTextFormat,
        grid: Grid,
        failure: &Failure,
        name: &str,
    ) -> Result<Self> {
        let width = (grid.dip(grid.width) - LEFT * 2.0).max(1.0);
        let layout = |text: &str| -> Result<_> {
            let text = text.encode_utf16().collect::<Vec<_>>();
            unsafe {
                let layout = factory.CreateTextLayout(&text, format, width, 4096.0)?;
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 20.0, 15.0)?;
                Ok((
                    layout,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: text.len() as u32,
                    },
                ))
            }
        };
        let height = |layout: &IDWriteTextLayout| -> Result<f32> {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe {
                layout.GetMetrics(&mut metrics)?;
            }
            Ok(metrics.height)
        };
        let (name, name_range) = layout(name)?;
        if name_range.length != 0 {
            unsafe {
                name.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, name_range)?;
            }
        }
        let detail_y = TOP
            + if name_range.length == 0 {
                0.0
            } else {
                height(&name)?
            };
        let (detail, _) = layout(&failure.detail)?;
        let link_y = detail_y + height(&detail)? + 12.0;
        let link = if let Some(action) = &failure.action {
            let (link, range) = layout(&action.label())?;
            unsafe {
                link.SetUnderline(true, range)?;
            }
            Some(link)
        } else {
            None
        };
        Ok(Self {
            name,
            detail,
            detail_y,
            link,
            link_y,
        })
    }
}

const FOLD: &[(f32, f32)] = &[(0.0, 246.0), (480.0, 232.0), (480.0, 372.0), (0.0, 372.0)];

const TORN_BACK: &[(f32, f32)] = &[
    (0.0, 0.0),
    (480.0, 0.0),
    (480.0, 336.5),
    (474.6, 338.2),
    (469.5, 340.7),
    (464.0, 341.6),
    (458.1, 344.9),
    (452.5, 347.5),
    (446.5, 348.2),
    (441.1, 346.1),
    (435.6, 347.8),
    (430.4, 350.4),
    (425.0, 350.3),
    (419.8, 349.8),
    (414.3, 350.7),
    (408.3, 352.8),
    (402.8, 356.0),
    (397.3, 357.2),
    (391.8, 359.2),
    (386.1, 362.2),
    (380.4, 362.9),
    (375.1, 367.0),
    (369.7, 367.6),
    (363.6, 372.1),
    (357.8, 376.6),
    (351.9, 378.3),
    (346.1, 382.4),
    (340.3, 384.8),
    (334.2, 387.3),
    (328.5, 389.4),
    (322.5, 389.3),
    (316.9, 387.1),
    (311.5, 388.3),
    (305.8, 388.2),
    (300.0, 387.6),
    (295.0, 386.1),
    (290.2, 384.3),
    (285.5, 382.8),
    (281.1, 382.6),
    (276.2, 378.6),
    (271.1, 376.3),
    (266.1, 377.3),
    (261.0, 375.5),
    (256.3, 377.1),
    (251.4, 376.8),
    (246.4, 376.1),
    (241.8, 374.2),
    (237.5, 375.9),
    (233.3, 375.0),
    (228.7, 374.6),
    (224.1, 373.6),
    (219.5, 373.2),
    (215.0, 374.4),
    (210.0, 373.8),
    (205.3, 373.7),
    (200.7, 372.0),
    (195.9, 371.7),
    (191.2, 371.3),
    (186.3, 371.1),
    (182.0, 370.3),
    (177.2, 370.7),
    (172.2, 370.1),
    (167.4, 368.0),
    (162.7, 371.5),
    (158.3, 372.3),
    (153.9, 372.1),
    (150.0, 373.0),
    (144.8, 376.7),
    (140.0, 380.7),
    (135.3, 382.3),
    (130.3, 383.4),
    (125.8, 383.5),
    (121.1, 387.3),
    (116.3, 386.6),
    (111.2, 386.2),
    (106.2, 387.4),
    (101.6, 385.6),
    (96.7, 387.7),
    (91.8, 389.9),
    (87.1, 388.7),
    (82.1, 389.9),
    (77.4, 391.4),
    (72.5, 394.2),
    (68.3, 394.9),
    (63.9, 396.3),
    (59.1, 396.6),
    (54.5, 398.5),
    (50.4, 399.7),
    (45.8, 400.9),
    (41.3, 401.2),
    (36.3, 402.8),
    (31.5, 406.5),
    (26.7, 408.3),
    (22.2, 409.2),
    (17.7, 409.6),
    (13.6, 410.7),
    (9.2, 411.3),
    (4.6, 412.3),
    (0.0, 411.5),
];

const TORN_FRONT: &[(f32, f32)] = &[
    (0.0, 0.0),
    (480.0, 0.0),
    (480.0, 338.0),
    (474.6, 339.3),
    (469.5, 341.2),
    (464.0, 341.4),
    (458.1, 342.5),
    (452.5, 344.4),
    (446.5, 344.5),
    (441.1, 343.0),
    (435.6, 343.3),
    (430.4, 345.0),
    (425.0, 346.8),
    (419.8, 346.3),
    (414.3, 347.6),
    (408.3, 350.7),
    (402.8, 352.9),
    (397.3, 355.7),
    (391.8, 357.7),
    (386.1, 359.1),
    (380.4, 360.5),
    (375.1, 362.5),
    (369.7, 364.2),
    (363.6, 367.1),
    (357.8, 368.5),
    (351.9, 370.2),
    (346.1, 372.9),
    (340.3, 373.7),
    (334.2, 375.5),
    (328.5, 377.2),
    (322.5, 377.6),
    (316.9, 377.2),
    (311.5, 378.0),
    (305.8, 380.3),
    (300.0, 381.0),
    (295.0, 378.7),
    (290.2, 377.5),
    (285.5, 377.4),
    (281.1, 377.1),
    (276.2, 375.3),
    (271.1, 374.1),
    (266.1, 373.0),
    (261.0, 372.9),
    (256.3, 372.5),
    (251.4, 372.2),
    (246.4, 371.1),
    (241.8, 369.4),
    (237.5, 369.8),
    (233.3, 370.1),
    (228.7, 368.4),
    (224.1, 367.4),
    (219.5, 368.4),
    (215.0, 369.0),
    (210.0, 369.6),
    (205.3, 371.0),
    (200.7, 371.3),
    (195.9, 371.6),
    (191.2, 371.2),
    (186.3, 372.1),
    (182.0, 371.7),
    (177.2, 371.3),
    (172.2, 371.0),
    (167.4, 370.2),
    (162.7, 371.5),
    (158.3, 371.6),
    (153.9, 371.9),
    (150.0, 372.0),
    (144.8, 372.8),
    (140.0, 375.4),
    (135.3, 375.7),
    (130.3, 376.3),
    (125.8, 376.8),
    (121.1, 377.8),
    (116.3, 377.0),
    (111.2, 377.1),
    (106.2, 377.7),
    (101.6, 377.1),
    (96.7, 378.3),
    (91.8, 380.4),
    (87.1, 381.6),
    (82.1, 382.9),
    (77.4, 384.6),
    (72.5, 386.9),
    (68.3, 388.2),
    (63.9, 390.1),
    (59.1, 391.6),
    (54.5, 391.4),
    (50.4, 392.0),
    (45.8, 394.0),
    (41.3, 394.7),
    (36.3, 395.1),
    (31.5, 396.6),
    (26.7, 399.0),
    (22.2, 399.7),
    (17.7, 401.0),
    (13.6, 401.6),
    (9.2, 401.8),
    (4.6, 402.7),
    (0.0, 404.0),
];
