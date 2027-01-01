use super::{Image, Picture};
use std::{io::Read, sync::Arc};

const MAX_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_ARCHIVED: u64 = 32 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u32 = 16_000_000;
pub(super) const MAX_DOCUMENT_PIXELS: u64 = 48_000_000;
#[cfg(test)]
pub(super) const PNG_1X1: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\0\0\0\0\x3a\x7e\x9b\x55\0\0\0\x0aIDAT\x78\x9c\x63\x60\0\0\0\x02\0\x01\x48\xaf\xa4\x71\0\0\0\0IEND\xae\x42\x60\x82";

pub(super) fn embedded(data: Vec<u8>) -> Option<(Image, u64)> {
    if data.len() > MAX_BYTES {
        return None;
    }
    let (w, h) = dimensions(&data)?;
    let pixels = w.checked_mul(h)?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || pixels > MAX_PIXELS {
        return None;
    }
    Some((
        Image {
            data: Picture::Memory(Arc::from(data)),
            width: f64::from(w) * 0.75,
            height: f64::from(h) * 0.75,
            alt: None,
        },
        u64::from(pixels),
    ))
}

impl Picture {
    pub(super) fn held(&self) -> usize {
        match self {
            Self::Memory(data) => data.len(),
            Self::Archived(..) => 0,
        }
    }

    pub(crate) fn key(&self) -> (usize, usize) {
        match self {
            Self::Memory(data) => (data.as_ptr() as usize, usize::MAX),
            Self::Archived(archive, index) => (Arc::as_ptr(archive) as usize, *index),
        }
    }

    pub(crate) fn load(&self) -> Option<Arc<[u8]>> {
        match self {
            Self::Memory(data) => Some(data.clone()),
            Self::Archived(archive, index) => {
                let mut zip = archive.lock().ok()?;
                let mut data = Vec::new();
                zip.by_index(*index)
                    .ok()?
                    .take(MAX_ARCHIVED + 1)
                    .read_to_end(&mut data)
                    .ok()?;
                (data.len() as u64 <= MAX_ARCHIVED && size(&data).is_some()).then(|| data.into())
            }
        }
    }
}

pub(super) fn size(head: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = if head.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        (
            u32::from_be_bytes(head.get(16..20)?.try_into().ok()?),
            u32::from_be_bytes(head.get(20..24)?.try_into().ok()?),
        )
    } else {
        let mut rest = head.strip_prefix(b"\xff\xd8")?;
        loop {
            rest = rest.strip_prefix(b"\xff")?;
            let (&marker, tail) = rest.split_first()?;
            if marker == 0xff {
                continue;
            }
            if matches!(marker, 0x00 | 0xd8..=0xda) {
                return None;
            }
            let length = u16::from_be_bytes(tail.get(..2)?.try_into().ok()?) as usize;
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                let side = |at: usize| {
                    Some(u32::from(u16::from_be_bytes(
                        tail.get(at..at + 2)?.try_into().ok()?,
                    )))
                };
                break (side(5)?, side(3)?);
            }
            rest = tail.get(length.max(2)..)?;
        }
    };
    (w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE && w * h <= MAX_PIXELS).then_some((w, h))
}

fn dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
        let mut chunks = b.get(33..)?;
        let mut data = false;
        while let Some(header) = chunks.get(..8) {
            let size = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
            chunks = chunks.get(size.checked_add(12)?..)?;
            match &header[4..] {
                b"acTL" | b"fcTL" | b"fdAT" | b"IHDR" => return None,
                b"IEND" => return (size == 0 && data && chunks.is_empty()).then_some((w, h)),
                b"IDAT" => data |= size != 0,
                _ => {}
            }
        }
        return None;
    }
    if !b.ends_with(b"\xff\xd9") {
        return None;
    }
    let mut b = b.strip_prefix(b"\xff\xd8")?;
    let mut dimensions = None;
    while let Some(rest) = b.strip_prefix(b"\xff") {
        b = rest;
        let (&marker, rest) = b.split_first()?;
        b = rest;
        if marker == 0xff {
            continue;
        }
        if matches!(marker, 0x00 | 0xd8 | 0xd9) {
            return None;
        }
        let len = u16::from_be_bytes(b.get(..2)?.try_into().ok()?) as usize;
        if len < 2 {
            return None;
        }
        let segment = b.get(..len)?;
        if marker == 0xda {
            return dimensions;
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if dimensions.is_some() {
                return None;
            }
            let h = u16::from_be_bytes(segment.get(3..5)?.try_into().ok()?);
            let w = u16::from_be_bytes(segment.get(5..7)?.try_into().ok()?);
            dimensions = Some((u32::from(w), u32::from(h)));
        }
        b = b.get(len..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncation_and_excessive_dimensions() {
        assert!(embedded(b"\xff\xd8\xff\xc0\0\x02".to_vec()).is_none());
        let mut png = PNG_1X1.to_vec();
        png[16..20].fill(0xff);
        assert!(embedded(png).is_none());
        assert_eq!(dimensions(PNG_1X1), Some((1, 1)));
        assert_eq!(
            dimensions(b"\xff\xd8\xff\xc0\0\x07\x08\0\x02\0\x03\xff\xda\0\x02\xff\xd9"),
            Some((3, 2))
        );
    }
}
