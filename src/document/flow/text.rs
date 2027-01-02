use super::{Block, FlowDoc, MAX_BLOCKS, OpenError, Paragraph, RunStyle};
use std::borrow::Cow;

pub(super) fn decode(data: &[u8]) -> Cow<'_, str> {
    if let Some(data) = data.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(data);
    }
    let mut utf16 = None;
    if let Some(body) = data.strip_prefix(b"\xff\xfe") {
        utf16 = Some((body, true));
    } else if let Some(body) = data.strip_prefix(b"\xfe\xff") {
        utf16 = Some((body, false));
    } else if data.len() >= 4 && data.len().is_multiple_of(2) {
        let (even, odd, pairs) =
            data.as_chunks::<2>()
                .0
                .iter()
                .take(256)
                .fold((0, 0, 0), |(e, o, n), p| {
                    (
                        e + usize::from(p[0] == 0),
                        o + usize::from(p[1] == 0),
                        n + 1,
                    )
                });
        if odd * 3 > pairs && even * 8 < pairs {
            utf16 = Some((data, true));
        } else if even * 3 > pairs && odd * 8 < pairs {
            utf16 = Some((data, false));
        }
    }
    if let Some((body, le)) = utf16 {
        let chars = body.as_chunks::<2>().0.iter().map(|p| {
            if le {
                u16::from_le_bytes([p[0], p[1]])
            } else {
                u16::from_be_bytes([p[0], p[1]])
            }
        });
        let mut s: String = char::decode_utf16(chars)
            .map(|c| c.unwrap_or('\u{fffd}'))
            .collect();
        if body.len() % 2 != 0 {
            s.push('\u{fffd}');
        }
        return Cow::Owned(s);
    }
    match std::str::from_utf8(data) {
        Ok(s) => Cow::Borrowed(s),
        Err(_) => Cow::Owned(data.iter().copied().map(latin).collect()),
    }
}

pub(super) fn latin(byte: u8) -> char {
    const WIN_1252: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => WIN_1252[usize::from(byte - 0x80)],
        b => char::from(b),
    }
}

pub(super) fn normalize(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

pub(super) fn parse(data: &[u8]) -> Result<FlowDoc, OpenError> {
    let mut doc = FlowDoc::default();
    let decoded = decode(data);
    let normalized = normalize(&decoded);
    for line in normalized.split_terminator('\n') {
        if doc.blocks.len() >= MAX_BLOCKS {
            return Err(OpenError::TooLarge);
        }
        let mut p = Paragraph::default();
        p.push(line, &RunStyle::default(), None);
        doc.blocks.push(Block::Paragraph(p));
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_and_bad_utf16() {
        assert_eq!(&*decode(b"\xef\xbb\xbfhello"), "hello");
        assert_eq!(&*decode(b"\xff\xfe=\xd8\x00\xde"), "😀");
        assert_eq!(&*decode(b"\xfe\xff\0A\xd8"), "A�");
        assert_eq!(&*decode(b"A\0B\0"), "AB");
        assert_eq!(&*decode(b"caf\xe9 \x97"), "café —");
        let doc = parse(b"first\r\n\r\nlast").unwrap();
        assert_eq!(doc.blocks.len(), 3);
        assert!(matches!(&doc.blocks[1], Block::Paragraph(p) if p.runs.is_empty()));
    }
}
