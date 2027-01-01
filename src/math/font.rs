use std::{io::Read, ops::Range, sync::OnceLock};

use flate2::read::ZlibDecoder;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    Move(f64, f64),
    Line(f64, f64),
    Curve([f64; 6]),
}

#[derive(Default)]
pub(super) struct Font {
    data: Vec<u8>,
    glyphs: Vec<Glyph>,
    characters: Vec<(char, u16)>,
    stretch: Vec<Stretch>,
}

pub(super) struct Glyph {
    pub advance: f64,
    pub italic: f64,
    pub attach: f64,
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    steps: Range<usize>,
    points: usize,
}

pub(super) struct Stretch {
    character: char,
    across: bool,
    pub forms: Vec<(u16, f64)>,
    pub parts: Vec<Part>,
}

pub(super) struct Part {
    pub glyph: u16,
    pub length: f64,
    pub start: f64,
    pub end: f64,
    pub repeats: bool,
}

pub(super) fn font() -> &'static Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    FONT.get_or_init(|| {
        let packed = include_bytes!("../../assets/fonts/STIXTwoMath.z").as_slice();
        let mut data = Vec::new();
        if ZlibDecoder::new(packed).read_to_end(&mut data).is_err() {
            return Font::default();
        }
        Font::read(data).unwrap_or_default()
    })
}

struct Reader<'a>(&'a [u8], usize);

impl Reader<'_> {
    fn unsigned(&mut self) -> Option<u32> {
        let mut value = 0;
        for shift in (0..28).step_by(7) {
            let byte = *self.0.get(self.1)?;
            self.1 += 1;
            value |= u32::from(byte & 127) << shift;
            if byte < 128 {
                return Some(value);
            }
        }
        None
    }

    fn signed(&mut self) -> Option<f64> {
        let value = self.unsigned()?;
        let half = f64::from(value.div_ceil(2));
        Some(if value % 2 == 0 { half } else { -half })
    }

    fn number(&mut self) -> Option<f64> {
        self.unsigned().map(f64::from)
    }

    fn step(&mut self, kind: u8, x: &mut f64, y: &mut f64) -> Option<Step> {
        Some(match kind {
            2 => {
                let mut points = [0.0; 6];
                for pair in points.chunks_exact_mut(2) {
                    *x += self.signed()?;
                    *y += self.signed()?;
                    pair.copy_from_slice(&[*x, *y]);
                }
                Step::Curve(points)
            }
            _ => {
                if kind != 3 {
                    *x += self.signed()?;
                }
                if kind != 4 {
                    *y += self.signed()?;
                }
                if kind == 0 {
                    Step::Move(*x, *y)
                } else {
                    Step::Line(*x, *y)
                }
            }
        })
    }
}

impl Font {
    fn read(data: Vec<u8>) -> Option<Self> {
        let mut input = Reader(&data, 0);
        let counts = [input.unsigned()?, input.unsigned()?, input.unsigned()?];
        let mut glyphs = Vec::new();
        let mut steps = 0;
        for _ in 0..counts[0] {
            let (advance, italic, attach) = (input.number()?, input.signed()?, input.signed()?);
            let (left, right, bottom, top) = (
                input.signed()?,
                input.signed()?,
                input.signed()?,
                input.signed()?,
            );
            let length = input.unsigned()? as usize;
            glyphs.push(Glyph {
                advance,
                italic,
                attach,
                left,
                right,
                bottom,
                top,
                steps: steps..steps + length,
                points: 0,
            });
            steps += length;
        }
        let first = input.1;
        input.1 += steps;
        for glyph in &mut glyphs {
            glyph.steps = glyph.steps.start + first..glyph.steps.end + first;
            glyph.points = input.1;
            for &kind in data.get(glyph.steps.clone())? {
                let coordinates = match kind {
                    0 | 1 => 2,
                    2 => 6,
                    3 | 4 => 1,
                    _ => return None,
                };
                for _ in 0..coordinates {
                    input.unsigned()?;
                }
            }
        }
        let mut characters = Vec::new();
        let mut code = 0;
        for _ in 0..counts[1] {
            code += input.unsigned()?;
            characters.push((char::from_u32(code)?, input.unsigned()? as u16));
        }
        let mut stretch = Vec::new();
        for _ in 0..counts[2] {
            let character = char::from_u32(input.unsigned()?)?;
            let across = input.unsigned()? == 1;
            let (forms, parts) = (input.unsigned()?, input.unsigned()?);
            stretch.push(Stretch {
                character,
                across,
                forms: (0..forms)
                    .map(|_| Some((input.unsigned()? as u16, input.number()?)))
                    .collect::<Option<_>>()?,
                parts: (0..parts)
                    .map(|_| {
                        Some(Part {
                            glyph: input.unsigned()? as u16,
                            length: input.number()?,
                            start: input.number()?,
                            end: input.number()?,
                            repeats: input.unsigned()? == 1,
                        })
                    })
                    .collect::<Option<_>>()?,
            });
        }
        Some(Self {
            data,
            glyphs,
            characters,
            stretch,
        })
    }

    pub(super) fn find(&self, character: char) -> Option<u16> {
        let at = self
            .characters
            .binary_search_by_key(&character, |&(c, _)| c)
            .ok()?;
        Some(self.characters[at].1)
    }

    pub(super) fn glyph(&self, glyph: u16) -> Option<&Glyph> {
        self.glyphs.get(usize::from(glyph))
    }

    pub(super) fn stretch(&self, character: char, across: bool) -> Option<&Stretch> {
        self.stretch
            .iter()
            .find(|s| s.character == character && s.across == across)
    }
}

pub(crate) fn outline(glyph: u16, mut draw: impl FnMut(Step)) {
    let font = font();
    let Some(glyph) = font.glyph(glyph) else {
        return;
    };
    let mut input = Reader(&font.data, glyph.points);
    let (mut x, mut y) = (0.0, 0.0);
    for &kind in &font.data[glyph.steps.clone()] {
        let Some(step) = input.step(kind, &mut x, &mut y) else {
            return;
        };
        draw(step);
    }
}
