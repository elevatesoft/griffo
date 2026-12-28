use std::{fs::File, io::Read, path::Path};

use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, SoftMask,
        font::{Glyph as PdfGlyph, GlyphRun},
        hayro_cmap::BfString,
        interpret_page,
        util::TransformExt,
    },
    hayro_syntax::{DecryptionError, LoadPdfError, Pdf},
    kurbo::{BezPath, Point, Rect, Shape},
    vello_cpu::color::{AlphaColor, Srgb, palette::css::WHITE},
};

use super::{Glyph, OpenError, Page, Raster, Theme};

const FILE_LIMIT: u64 = 256 * 1024 * 1024;
const PAGE_LIMIT: usize = 20_000;
const MAX_EDGE: f64 = 8192.0;
const MAX_PIXELS: f64 = 12_000_000.0;
const GLYPH_LIMIT: usize = 40_000;

pub(crate) struct FixedPdf {
    pdf: Pdf,
    pages: Vec<Page>,
}

impl FixedPdf {
    pub fn open(path: &Path, password: Option<&str>) -> Result<Self, OpenError> {
        let file = File::open(path).map_err(OpenError::Io)?;
        let meta = file.metadata().map_err(OpenError::Io)?;
        if !meta.is_file() {
            return Err(OpenError::Unsupported);
        }
        if meta.len() > FILE_LIMIT {
            return Err(OpenError::TooLarge);
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(OpenError::Io)?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(OpenError::TooLarge);
        }
        Self::from_bytes(bytes, password)
    }

    fn from_bytes(bytes: Vec<u8>, password: Option<&str>) -> Result<Self, OpenError> {
        if !bytes[..bytes.len().min(1024)]
            .windows(5)
            .any(|prefix| prefix == b"%PDF-")
        {
            return Err(OpenError::Unsupported);
        }
        let pdf =
            Pdf::new_with_password(bytes, password.unwrap_or_default()).map_err(
                |error| match error {
                    LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
                        if password.is_some() {
                            OpenError::WrongPassword
                        } else {
                            OpenError::Password
                        }
                    }
                    LoadPdfError::Decryption(DecryptionError::UnsupportedAlgorithm) => {
                        OpenError::Unsupported
                    }
                    _ => OpenError::Damaged,
                },
            )?;
        if pdf.pages().is_empty() {
            return Err(OpenError::Damaged);
        }
        if pdf.pages().len() > PAGE_LIMIT {
            return Err(OpenError::TooLarge);
        }
        let pages = pdf
            .pages()
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let (width, height) = page.render_dimensions();
                let (width, height) = (f64::from(width), f64::from(height));
                if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                    return Err(OpenError::Damaged);
                }
                if width.max(height) / width.min(height) > MAX_EDGE {
                    return Err(OpenError::Unsupported);
                }
                Ok(Page {
                    index,
                    width,
                    height,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { pdf, pages })
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    pub fn render(
        &self,
        index: usize,
        pixel_width: u32,
        theme: Theme,
    ) -> Result<Raster, OpenError> {
        let page = self.pages.get(index).ok_or(OpenError::Damaged)?;
        let (x_scale, y_scale) = raster_scales(*page, pixel_width);
        let pixmap = hayro::render(
            &self.pdf.pages()[index],
            &RenderCache::new(),
            &Default::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale,
                y_scale,
                bg_color: paper(theme),
            },
        );
        let (width, height) = (usize::from(pixmap.width()), usize::from(pixmap.height()));
        if width == 0 || height == 0 {
            return Err(OpenError::Damaged);
        }
        Ok(Raster {
            width,
            height,
            rgba: pixmap.data_as_u8_slice().to_vec(),
        })
    }

    pub fn glyphs(&self, index: usize) -> Vec<Glyph> {
        let Some(page) = self.pages.get(index) else {
            return Vec::new();
        };
        let source = &self.pdf.pages()[index];
        let bounds = Rect::new(0.0, 0.0, page.width, page.height);
        let mut text = PageText {
            bounds,
            glyphs: Vec::new(),
            previous: None,
        };
        let cache = InterpreterCache::new();
        let mut context = Context::new(
            source.initial_transform(true).to_kurbo(),
            bounds,
            &cache,
            self.pdf.xref(),
            Default::default(),
        );
        interpret_page(source, &mut context, &mut text);
        text.glyphs
    }
}

fn raster_scale(page: Page, width: u32) -> f64 {
    (f64::from(width.max(1)) / page.width)
        .min(MAX_EDGE / page.width.max(page.height))
        .min((MAX_PIXELS / (page.width * page.height)).sqrt())
}

fn raster_scales(page: Page, width: u32) -> (f32, f32) {
    let scale = raster_scale(page, width);
    let minimum = |extent: f64| f64::from((1.0_f32 / extent as f32).next_up());
    (
        scale.max(minimum(page.width)) as f32,
        scale.max(minimum(page.height)) as f32,
    )
}

pub(crate) fn raster_bytes(page: Page, width: u32) -> usize {
    let (x, y) = raster_scales(page, width);
    (page.width as f32 * x) as usize * (page.height as f32 * y) as usize * 4
}

fn paper(theme: Theme) -> AlphaColor<Srgb> {
    match theme {
        Theme::Light | Theme::Dark => WHITE,
    }
}

struct PageText {
    bounds: Rect,
    glyphs: Vec<Glyph>,
    previous: Option<(Point, Point, bool)>,
}

impl Device<'_> for PageText {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn pop_clip(&mut self) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn pop_transparency_group(&mut self) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        for glyph in run.glyphs() {
            if self.glyphs.len() == GLYPH_LIMIT {
                break;
            }
            let (text, advance, outline) = match (&**glyph, glyph.as_unicode()) {
                (_, None) => continue,
                (kind, Some(value)) => {
                    let text = match value {
                        BfString::Char(ch) => ch.to_string(),
                        BfString::String(text) => text,
                    };
                    let (advance, outline) = match kind {
                        PdfGlyph::Outline(g) => {
                            (g.advance_width(), Some(g.outline().bounding_box()))
                        }
                        PdfGlyph::Type3(g) => (g.advance_width(), None),
                    };
                    (text, advance.unwrap_or(500.0) as f64, outline)
                }
            };
            let transform = props.transform * glyph.transform();
            let start = transform * Point::ZERO;
            let end = transform * Point::new(advance, 0.0);
            let bounds = outline.filter(|r| r.area() > 0.0).unwrap_or(Rect::new(
                0.0,
                -160.0,
                advance.max(1.0),
                750.0,
            ));
            let bounds = transform.transform_rect_bbox(bounds).intersect(self.bounds);
            if !bounds.is_finite() || bounds.area() <= 0.0 {
                continue;
            }
            let unit = transform * Point::new(0.0, 1000.0) - start;
            let em = unit.hypot().max(1.0);
            let spaced = text.chars().all(char::is_whitespace);
            let separator = self
                .previous
                .map_or("", |(prev_start, prev_end, prev_space)| {
                    let along = prev_end - prev_start;
                    if along.hypot() == 0.0 {
                        return "";
                    }
                    let along = along.normalize();
                    let delta = start - prev_end;
                    if delta.cross(along).abs() > em * 0.62 {
                        "\n"
                    } else if !spaced && !prev_space && delta.dot(along) > em * 0.20 {
                        " "
                    } else {
                        ""
                    }
                });
            self.previous = Some((start, end, spaced));
            self.glyphs.push(Glyph {
                text,
                separator,
                x: bounds.x0,
                y: bounds.y0,
                width: bounds.width(),
                height: bounds.height(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(rotation: i32) -> Vec<u8> {
        let stream = "BT /F1 24 Tf 50 55 Td (Hello Griffo) Tj ET\n";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /CropBox [20 30 320 180] /Rotate {rotation} /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
            ),
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut xref = String::from("0000000000 65535 f \n");
        for (i, object) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let start = pdf.len();
        pdf += &format!(
            "xref\n0 6\n{xref}trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n{start}\n%%EOF\n"
        );
        pdf.into_bytes()
    }

    #[test]
    fn crop_and_rotation_determine_page_dimensions() {
        for (rotation, width, height) in [
            (0, 300., 150.),
            (90, 150., 300.),
            (180, 300., 150.),
            (270, 150., 300.),
        ] {
            let doc = FixedPdf::from_bytes(sample(rotation), None).unwrap();
            assert_eq!(
                doc.pages(),
                &[Page {
                    index: 0,
                    width,
                    height
                }]
            );
            let raster = doc.render(0, width as u32 * 2, Theme::Light).unwrap();
            assert_eq!(
                (raster.width, raster.height),
                (width as usize * 2, height as usize * 2)
            );
            let glyphs = doc.glyphs(0);
            assert_eq!(
                glyphs.iter().map(|g| g.text.as_str()).collect::<String>(),
                "Hello Griffo"
            );
            assert!(glyphs.iter().all(|g| g.x >= 0.0
                && g.y >= 0.0
                && g.x + g.width <= width
                && g.y + g.height <= height));
        }
    }

    #[test]
    fn opens_a_file_and_distinguishes_invalid_inputs() {
        let path =
            std::env::temp_dir().join(format!("griffo-load-test-{}.pdf", std::process::id()));
        std::fs::write(&path, sample(0)).unwrap();
        let loaded = FixedPdf::open(&path, None);
        std::fs::remove_file(path).unwrap();
        assert_eq!(loaded.unwrap().pages().len(), 1);
        assert!(matches!(
            FixedPdf::from_bytes(b"plain text".to_vec(), None),
            Err(OpenError::Unsupported)
        ));
        assert!(matches!(
            FixedPdf::from_bytes(b"%PDF-1.7\nbroken".to_vec(), None),
            Err(OpenError::Damaged)
        ));
    }

    #[test]
    fn limits_extreme_retina_rasters() {
        let page = Page {
            index: 0,
            width: 80.,
            height: 6000.,
        };
        let scale = raster_scale(page, u32::MAX);
        assert!(page.height * scale <= MAX_EDGE);
        let square = Page {
            height: 80.,
            ..page
        };
        assert!(raster_scale(square, u32::MAX).powi(2) * 80. * 80. <= MAX_PIXELS);
    }
}
