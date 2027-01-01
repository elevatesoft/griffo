use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(target_os = "macos")]
mod apple;
mod content_bounds;
#[cfg(any(not(target_os = "macos"), test))]
mod copy_check;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod file_save;
#[cfg(windows)]
#[path = "pdf/file_save_windows.rs"]
pub(crate) mod file_save;
#[cfg(any(not(target_os = "macos"), test))]
mod portable_outline;
mod search;
mod write_pdf;

use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, InterpreterSettings, InterpreterWarning, SoftMask,
        font::{Glyph as PdfGlyph, GlyphRun},
        hayro_cmap::BfString,
        interpret_page,
        util::TransformExt,
    },
    hayro_syntax::{
        DecryptionError, LoadPdfError, Pdf,
        object::{Object, Stream},
        page::Page as SourcePage,
    },
    kurbo::{BezPath, Point, Rect, Shape},
    vello_cpu::color::{AlphaColor, palette::css::WHITE},
};

use super::{Glyph, OpenError, OutlineEntry, Page, Raster, SaveError, SaveGate, SearchHit, Theme};

const FILE_LIMIT: u64 = 256 * 1024 * 1024;
const PAGE_LIMIT: usize = 20_000;
const MAX_EDGE: f64 = 8192.0;
const MAX_PIXELS: f64 = 12_000_000.0;
const GLYPH_LIMIT: usize = 40_000;

pub(crate) struct FixedPdf {
    pdf: Pdf,
    pages: Vec<Page>,
    failed_geometry: Vec<usize>,
    outline: std::sync::OnceLock<Vec<OutlineEntry>>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    source: Option<file_save::Source>,
}

#[cfg(any(not(target_os = "macos"), test))]
pub(crate) struct VerifiedCopy {
    original: hayro::hayro_syntax::PdfData,
    copy: Vec<u8>,
}

#[cfg(any(not(target_os = "macos"), test))]
impl VerifiedCopy {
    pub fn original(&self) -> &[u8] {
        self.original.as_ref()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.copy
    }
}

fn has_header(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(1024)]
        .windows(5)
        .any(|prefix| prefix == b"%PDF-")
}

impl FixedPdf {
    pub fn open(path: &Path, password: Option<&str>) -> Result<Self, OpenError> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let (requested, resolved) = {
            let requested = std::path::absolute(path).map_err(OpenError::Io)?;
            let resolved = std::fs::canonicalize(&requested).map_err(OpenError::Io)?;
            (requested, resolved)
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let path = resolved.as_path();
        let mut file = File::open(path).map_err(OpenError::Io)?;
        let meta = file.metadata().map_err(OpenError::Io)?;
        if !meta.is_file() {
            return Err(OpenError::Unsupported);
        }
        if meta.len() > FILE_LIMIT {
            return Err(OpenError::TooLarge);
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        (&mut file)
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(OpenError::Io)?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(OpenError::TooLarge);
        }
        if !has_header(&bytes)
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        {
            return Err(OpenError::Damaged);
        }
        #[cfg(target_os = "macos")]
        {
            let source = file_save::Source::for_open(requested, resolved, &meta);
            source.check().map_err(|_| OpenError::Damaged)?;
            let mut document = Self::from_bytes(bytes, password)?;
            document.source = Some(source);
            Ok(document)
        }
        #[cfg(target_os = "linux")]
        {
            let source = file_save::Source::for_open(requested, resolved, &meta);
            let mut document = Self::from_bytes(bytes, password)?;
            document.source = Some(source).filter(|source| source.check().is_ok());
            Ok(document)
        }
        #[cfg(windows)]
        {
            let mut document = Self::from_bytes(bytes, password)?;
            document.source = file_save::Source::for_open(path, &file)
                .ok()
                .filter(|source| source.check().is_ok());
            Ok(document)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        Self::from_bytes(bytes, password)
    }

    fn from_bytes(bytes: Vec<u8>, password: Option<&str>) -> Result<Self, OpenError> {
        if !has_header(&bytes) {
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
        let mut failed_geometry = Vec::new();
        let pages: Vec<Page> = pdf
            .pages()
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let (width, height) = page.render_dimensions();
                let (width, height) = (f64::from(width), f64::from(height));
                let (width, height) = if !width.is_finite()
                    || !height.is_finite()
                    || width <= 0.0
                    || height <= 0.0
                    || width.max(height) / width.min(height) > MAX_EDGE
                {
                    failed_geometry.push(index);
                    (612.0, 792.0)
                } else {
                    (width, height)
                };
                Page {
                    index,
                    width,
                    height,
                }
            })
            .collect();
        if failed_geometry.len() == pages.len() {
            return Err(OpenError::Unsupported);
        }
        #[cfg(target_os = "macos")]
        let outline = match password {
            Some(password) => {
                apple::outline(pdf.data().as_ref(), pages.len(), Some(password)).into()
            }
            None => Default::default(),
        };
        #[cfg(not(target_os = "macos"))]
        let outline = Default::default();
        Ok(Self {
            pdf,
            pages,
            failed_geometry,
            outline,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            source: None,
        })
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    #[cfg(target_os = "macos")]
    pub fn outline(&self) -> &[OutlineEntry] {
        self.outline
            .get_or_init(|| apple::outline(self.pdf.data().as_ref(), self.pages.len(), None))
    }

    #[cfg(not(target_os = "macos"))]
    pub fn outline(&self) -> &[OutlineEntry] {
        self.outline
            .get_or_init(|| portable_outline::read(&self.pdf))
    }

    pub fn search_page(&self, index: usize, query: &str) -> Vec<SearchHit> {
        if query.trim().is_empty() {
            return Vec::new();
        }
        search::find(&self.glyphs(index), query)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    pub fn check_editability(&self) -> Result<(), SaveError> {
        Err(SaveError::Unsupported)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    pub fn save_copy(&self, _path: &Path, _keep: &[usize]) -> Result<(), SaveError> {
        Err(SaveError::Unsupported)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    pub fn replace_original(&self, _keep: &[usize], _gate: &SaveGate) -> Result<(), SaveError> {
        Err(SaveError::Unsupported)
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    pub fn check_editability(&self) -> Result<(), SaveError> {
        self.check_editability_inner()
    }

    fn check_editability_inner(&self) -> Result<(), SaveError> {
        use hayro::hayro_syntax::object::{Array, Dict, FromBytes, Name};

        if self.pages.len() == 1 {
            return Err(SaveError::OnePage);
        }
        let xref = self.pdf.xref();
        for bytes in xref.raw_trailers().ok_or(SaveError::Damaged)? {
            let trailer = Dict::from_bytes(bytes).ok_or(SaveError::Damaged)?;
            if trailer.contains_key(b"Encrypt") {
                return Err(SaveError::Encrypted);
            }
        }
        let root = xref
            .get::<Dict<'_>>(xref.root_id())
            .ok_or(SaveError::Damaged)?;
        if root.contains_key(b"Perms") {
            return Err(SaveError::Signed);
        }
        let Some(form) = root.get::<Dict<'_>>(b"AcroForm") else {
            return Ok(());
        };
        if form.contains_key(b"XFA") {
            return Err(SaveError::Xfa);
        }
        if form
            .get::<i32>(b"SigFlags")
            .is_some_and(|flags| flags & 1 != 0)
        {
            return Err(SaveError::Signed);
        }
        let mut pending: Vec<_> = form.get::<Array<'_>>(b"Fields").into_iter().collect();
        let mut remaining = 8192usize;
        while let Some(fields) = pending.pop() {
            for field in fields.filter_iter::<Dict<'_>>() {
                remaining = remaining.checked_sub(1).ok_or(SaveError::Unsupported)?;
                if field
                    .get::<Name<'_>>(b"FT")
                    .is_some_and(|kind| kind.as_ref() == b"Sig")
                {
                    return Err(SaveError::Signed);
                }
                if let Some(kids) = field.get::<Array<'_>>(b"Kids") {
                    pending.push(kids);
                }
            }
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn save_copy(&self, path: &Path, keep: &[usize]) -> Result<(), SaveError> {
        self.check_save(keep)?;
        file_save::check_destination(path)?;
        let bytes = self.rewrite(keep)?;
        let mode = self
            .source
            .as_ref()
            .map_or(0o600, file_save::Source::copy_mode);
        file_save::publish_copy(path, &bytes, mode)
    }

    #[cfg(target_os = "macos")]
    pub fn replace_original(&self, keep: &[usize], gate: &SaveGate) -> Result<(), SaveError> {
        let source = self.source.as_ref().ok_or(SaveError::Unsupported)?;
        source.check()?;
        self.check_save(keep)?;
        let original = self.pdf.data().as_ref();
        let bytes = self.rewrite(keep)?;
        source.replace(original, &bytes, gate)
    }

    #[cfg(target_os = "linux")]
    pub fn save_copy(&self, path: &Path, keep: &[usize]) -> Result<(), SaveError> {
        file_save::check_destination(path)?;
        let copy = self.verified_copy(keep)?;
        let mode = self
            .source
            .as_ref()
            .map_or(0o600, file_save::Source::copy_mode);
        file_save::publish_copy(path, copy.bytes(), mode | 0o200)
    }

    #[cfg(target_os = "linux")]
    pub fn replace_original(&self, keep: &[usize], gate: &SaveGate) -> Result<(), SaveError> {
        let source = self.source.as_ref().ok_or(SaveError::SourceChanged)?;
        source.check()?;
        let copy = self.verified_copy(keep)?;
        source.replace(copy.original(), copy.bytes(), gate)
    }

    #[cfg(windows)]
    pub fn save_copy(&self, path: &Path, keep: &[usize]) -> Result<(), SaveError> {
        file_save::check_destination(path)?;
        file_save::publish_copy(path, &self.verified_copy(keep)?)
    }

    #[cfg(windows)]
    pub fn replace_original(&self, keep: &[usize], gate: &SaveGate) -> Result<(), SaveError> {
        let source = self.source.as_ref().ok_or(SaveError::SourceChanged)?;
        source.check()?;
        let copy = self.verified_copy(keep)?;
        source.replace(&copy, gate)
    }

    #[cfg(test)]
    pub fn save_in_place(&self, keep: &[usize]) -> Result<(), SaveError> {
        self.replace_original(keep, &SaveGate::default())
    }

    #[cfg(any(not(target_os = "macos"), test))]
    pub fn verified_copy(&self, keep: &[usize]) -> Result<VerifiedCopy, SaveError> {
        self.check_save(keep)?;
        Ok(VerifiedCopy {
            original: self.pdf.data().clone(),
            copy: self.rewrite_and_validate(keep, copy_check::validate)?,
        })
    }

    #[cfg(target_os = "macos")]
    fn rewrite(&self, keep: &[usize]) -> Result<Vec<u8>, SaveError> {
        self.rewrite_and_validate(keep, apple::validate_copy)
    }

    fn rewrite_and_validate(
        &self,
        keep: &[usize],
        validate_copy: fn(&Self, &Self, &[usize]) -> Result<(), SaveError>,
    ) -> Result<Vec<u8>, SaveError> {
        let bytes = write_pdf::delete(&self.pdf, keep)?;
        let original = self.pdf.data().as_ref();
        if bytes.len() as u64 > FILE_LIMIT
            || bytes.len() > original.len() + (original.len() / 100).max(4096)
        {
            return Err(SaveError::TooLarge);
        }
        let copy = Self::from_bytes(bytes, None).map_err(|_| SaveError::Damaged)?;
        if copy.pages().len() != keep.len() {
            return Err(SaveError::Damaged);
        }
        self.validate_rasters(&copy, keep)?;
        validate_copy(self, &copy, keep)?;
        Ok(copy.pdf.data().as_ref().to_vec())
    }

    fn validate_rasters(&self, copy: &Self, keep: &[usize]) -> Result<(), SaveError> {
        let check = |start: usize, pages: &[usize]| -> Result<(), SaveError> {
            for (new, &old) in (start..).zip(pages) {
                if copy.pages[new].width != self.pages[old].width
                    || copy.pages[new].height != self.pages[old].height
                {
                    return Err(SaveError::Fidelity);
                }
                let before = self
                    .render(old, 240, Theme::Light)
                    .map_err(|_| SaveError::Fidelity)?;
                let after = copy
                    .render(new, 240, Theme::Light)
                    .map_err(|_| SaveError::Fidelity)?;
                if before.rgba != after.rgba {
                    return Err(SaveError::Fidelity);
                }
            }
            Ok(())
        };
        let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(4));
        let chunk_size = keep.len().div_ceil(workers).max(16);
        if keep.len() <= chunk_size {
            return check(0, keep);
        }
        std::thread::scope(|scope| {
            let (first, rest) = keep.split_at(chunk_size);
            let jobs: Vec<_> = rest
                .chunks(chunk_size)
                .enumerate()
                .map(|(i, chunk)| scope.spawn(move || check((i + 1) * chunk_size, chunk)))
                .collect();
            let mut result = check(0, first);
            for job in jobs {
                let outcome = job.join().unwrap_or(Err(SaveError::Damaged));
                result = result.and(outcome);
            }
            result
        })
    }

    fn check_save(&self, keep: &[usize]) -> Result<(), SaveError> {
        if keep.is_empty()
            || keep.last().is_some_and(|&page| page >= self.pages.len())
            || keep.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(SaveError::InvalidPages);
        }
        self.check_editability_inner()?;
        for object in self.pdf.objects() {
            let dict = match &object {
                Object::Dict(dict) => dict,
                Object::Stream(stream) => stream.dict(),
                _ => continue,
            };
            use hayro::hayro_syntax::object::Name;
            if dict
                .get::<Name<'_>>(b"Type")
                .is_some_and(|name| matches!(name.as_ref(), b"Sig" | b"DocTimeStamp"))
                || dict
                    .get::<Name<'_>>(b"FT")
                    .is_some_and(|name| name.as_ref() == b"Sig")
                || dict.contains_key(b"ByteRange")
                || dict.contains_key(b"Perms")
            {
                return Err(SaveError::Signed);
            }
            if dict.contains_key(b"XFA") {
                return Err(SaveError::Xfa);
            }
        }
        if keep
            .iter()
            .any(|&index| self.failed_geometry.contains(&index))
        {
            return Err(SaveError::Damaged);
        }
        Ok(())
    }

    pub fn render(
        &self,
        index: usize,
        pixel_width: u32,
        theme: Theme,
    ) -> Result<Raster, OpenError> {
        let page = self.pages.get(index).ok_or(OpenError::Damaged)?;
        let source = &self.pdf.pages()[index];
        if self.failed_geometry.binary_search(&index).is_ok() || !readable_contents(source) {
            return Err(OpenError::Damaged);
        }
        let (x_scale, y_scale) = raster_scales(*page, pixel_width);
        let bg_color = match theme {
            Theme::Light => WHITE,
            Theme::Dark => AlphaColor::from_rgba8(26, 26, 26, 255),
        };
        let image_failed = Arc::new(AtomicBool::new(false));
        let failure = image_failed.clone();
        let pixmap = hayro::render(
            source,
            &RenderCache::new(),
            &InterpreterSettings {
                warning_sink: Arc::new(move |warning| {
                    if matches!(warning, InterpreterWarning::ImageDecodeFailure) {
                        failure.store(true, Ordering::Relaxed);
                    }
                }),
                ..Default::default()
            },
            &RenderSettings {
                paint_transform: (theme == Theme::Dark).then_some(dark_paint),
                ..RenderSettings::default()
            },
            &PixmapSettings {
                x_scale,
                y_scale,
                bg_color,
            },
        );
        let (width, height) = (usize::from(pixmap.width()), usize::from(pixmap.height()));
        if width == 0 || height == 0 || image_failed.load(Ordering::Relaxed) {
            return Err(OpenError::Damaged);
        }
        Ok(Raster {
            width,
            height,
            rgba: pixmap.data_as_u8_slice().to_vec(),
        })
    }

    pub fn glyphs(&self, index: usize) -> Vec<Glyph> {
        if self.failed_geometry.binary_search(&index).is_ok() {
            return Vec::new();
        }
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

fn split_ligatures(text: String) -> String {
    const LETTERS: [&str; 7] = ["ff", "fi", "fl", "ffi", "ffl", "st", "st"];
    if !text.contains(|c| ('\u{fb00}'..='\u{fb06}').contains(&c)) {
        return text;
    }
    let mut split = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{fb00}'..='\u{fb06}' => split.push_str(LETTERS[c as usize - 0xfb00]),
            _ => split.push(c),
        }
    }
    split
}

fn readable_contents(page: &SourcePage<'_>) -> bool {
    let raw = page.raw();
    match raw.get::<Object<'_>>(b"Contents") {
        Some(Object::Null(_)) => true,
        Some(Object::Stream(_)) => page.page_stream().is_some(),
        Some(Object::Array(streams)) => {
            streams
                .filter_iter::<Stream<'_>>()
                .filter(|stream| stream.decoded_data().is_ok())
                .count()
                == streams.raw_iter().count()
        }
        None => !raw.contains_key(b"Contents"),
        _ => false,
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

fn dark_paint([r, g, b, alpha]: [u8; 4]) -> [u8; 4] {
    let low = u32::from(r.min(g).min(b));
    let high = u32::from(r.max(g).max(b));
    let span = high - low;
    if span == 0 {
        let gray = (230 - (low * 204 + 127) / 255) as u8;
        return [gray, gray, gray, alpha];
    }
    let mid_twice = 460 - ((low + high) * 204 + 127) / 255;
    let new_span = span.min(mid_twice).min(510 - mid_twice);
    let new_low = (mid_twice - new_span).div_ceil(2);
    let map = |component| {
        let offset = (u32::from(component) - low) * new_span + span / 2;
        (new_low + offset / span) as u8
    };
    [map(r), map(g), map(b), alpha]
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
                    let text = split_ligatures(text);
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
                    } else if !spaced && !prev_space && delta.dot(along) > em * 0.18 {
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
    fn only_a_file_named_pdf_is_damaged_without_a_pdf_header() {
        for (name, damaged) in [("page.pdf", true), ("page.PDF", true), ("page.pptx", false)] {
            let path = std::env::temp_dir().join(format!("griffo-{}-{name}", std::process::id()));
            std::fs::write(&path, "<html>Sign in to download</html>").unwrap();
            let error = FixedPdf::open(&path, None).err();
            std::fs::remove_file(path).unwrap();
            assert_eq!(matches!(error, Some(OpenError::Damaged)), damaged);
            assert_eq!(matches!(error, Some(OpenError::Unsupported)), !damaged);
        }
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

    #[test]
    fn dark_paper_keeps_dimensions_and_contrasts_with_ink() {
        let doc = FixedPdf::from_bytes(sample(90), None).unwrap();
        let light = doc.render(0, 300, Theme::Light).unwrap();
        let dark = doc.render(0, 300, Theme::Dark).unwrap();
        assert_eq!((light.width, light.height), (dark.width, dark.height));
        assert_eq!(&light.rgba[..4], &[255; 4]);
        assert_eq!(&dark.rgba[..4], &[26, 26, 26, 255]);
        assert!(dark.rgba.as_chunks::<4>().0.contains(&[230, 230, 230, 255]));

        assert_eq!(dark_paint([180, 120, 60, 255]), [194, 134, 74, 255]);
    }

    #[test]
    fn ligatures_are_found_and_copied_as_letters() {
        assert_eq!(split_ligatures("\u{fb01}rst".into()), "first");
        assert_eq!(split_ligatures("o\u{fb03}ce".into()), "office");
        assert_eq!(split_ligatures("\u{fb06}\u{e9}".into()), "st\u{e9}");
    }

    #[test]
    fn search_uses_the_same_rotated_coordinates_as_selection() {
        let doc = FixedPdf::from_bytes(sample(270), None).unwrap();
        let hits = doc.search_page(0, "  hELLO\t\n   GriFFo ");
        assert_eq!(hits.len(), 1);
        let glyphs = doc.glyphs(0);
        let rects = &hits[0].rects;
        assert_eq!(rects.len(), "HelloGriffo".len());
        assert_eq!((rects[0].x, rects[0].y), (glyphs[0].x, glyphs[0].y));
        for query in ["", " \n", "hello mystery"] {
            assert!(doc.search_page(0, query).is_empty());
        }
        assert!(doc.search_page(1, "hello").is_empty());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod engine_tests;
