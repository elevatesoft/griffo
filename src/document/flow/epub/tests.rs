use super::*;
use crate::document::flow::Inline;
use std::{io::Write, path::PathBuf};
use zip::{ZipWriter, write::SimpleFileOptions};

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn book(name: &str, parts: &[(&str, &[u8])]) -> Temporary {
    let path = std::env::temp_dir().join(format!("griffo-{name}-{}.epub", std::process::id()));
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    let container: &[u8] =
        b"<?xml version='1.0'?><container><rootfiles><rootfile full-path='O/b.opf'/></rootfiles></container>";
    for (name, data) in [("META-INF/container.xml", container)].iter().chain(parts) {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
    Temporary(path)
}

fn words(p: &Paragraph) -> String {
    p.runs
        .iter()
        .map(|run| match &run.content {
            Inline::Text(text) => text.as_str(),
            Inline::Image(_) => "[image]",
            Inline::Math(math) => math.source.as_str(),
        })
        .collect()
}

fn paragraphs(doc: &FlowDoc) -> Vec<&Paragraph> {
    doc.blocks
        .iter()
        .filter_map(|block| match block {
            Block::Paragraph(p) => Some(p),
            Block::Table(_) => None,
        })
        .collect()
}

const PACKAGE: &[u8] = b"<package><metadata><dc:title>Book</dc:title></metadata><manifest>\
    <item id='two' href='t/two.xhtml' media-type='application/xhtml+xml'/>\
    <item id='one' href='t/one%20a.xhtml' media-type='application/xhtml+xml'/>\
    <item id='notes' href='t/notes.xhtml' media-type='application/xhtml+xml'/>\
    <item id='ncx' href='toc.ncx' media-type='application/x-dtbncx+xml'/></manifest>\
    <spine toc='ncx'><itemref idref='notes' linear='no'/><itemref idref='one'/><itemref idref='two'/></spine></package>";

#[test]
fn formats_chapter_code_with_the_shared_lexer() {
    let book = book(
        "code",
        &[
            ("O/b.opf", PACKAGE),
            (
                "O/t/one a.xhtml",
                b"<pre data-language='rust'><code>let n = 42;</code></pre>",
            ),
        ],
    );
    let doc = open(&book.0, None).unwrap();
    let p = paragraphs(&doc);
    assert_eq!(words(p[0]), "let n = 42;");
    let run = &p[0].runs[0];
    assert!(run.style.monospace);
    assert_eq!(run.style.token, Some(crate::document::flow::Token::Keyword));
}

#[test]
fn follows_the_reading_order_and_the_books_contents() {
    let file = book(
        "order",
        &[
            ("O/b.opf", PACKAGE),
            (
                "O/toc.ncx",
                b"<!DOCTYPE ncx PUBLIC '-//NISO//DTD ncx 2005-1//EN' 'x'><ncx><docTitle><text>Book</text></docTitle><navMap>\
                <navPoint><navLabel><text>Two</text></navLabel><content src='t/two.xhtml#gone'/></navPoint>\
                <navPoint><navLabel><text>Part &amp; One</text></navLabel><content src='t/one%20a.xhtml'/>\
                <navPoint><navLabel><text>Middle</text></navLabel><content src='t/one%20a.xhtml#mid'/></navPoint></navPoint></navMap></ncx>",
            ),
            ("O/s.css", b".hide{display:none}"),
            ("O/t/one a.xhtml", b"<html><head><title/><link rel='stylesheet' href='../s.css'/></head><body><h1>ONE</h1><p class='hide'>no</p>\
                <p id='mid'>Mid <a href='notes.xhtml#n1'>1</a> <a href='https://example.com'>web</a> <a href='gone.xhtml'>x</a></p>\
                <svg><image xlink:href='../p.png'/></svg></body></html>"),
            ("O/t/two.xhtml", b"<body><h2>TWO</h2><p>End</p></body>"),
            ("O/t/notes.xhtml", b"<body><p id='n1'>Note</p></body>"),
            ("O/p.png", image::PNG_1X1),
        ],
    );
    let doc = open(&file.0, None).unwrap();
    let p = paragraphs(&doc);
    let text: Vec<_> = p.iter().map(|p| words(p)).collect();
    assert_eq!(text, ["ONE", "Mid 1 web x", "TWO", "End", "Note"]);
    let contents: Vec<_> = p
        .iter()
        .flat_map(|p| p.contents.as_ref().unwrap())
        .map(|entry| (entry.title.as_str(), entry.level, entry.order))
        .collect();
    assert_eq!(
        contents,
        [("Part & One", 1, 1), ("Middle", 2, 2), ("Two", 1, 0)]
    );
    let links: Vec<_> = p[1]
        .runs
        .iter()
        .filter_map(|run| run.link.clone())
        .collect();
    assert_eq!(
        links,
        [
            Link::Anchor("O/t/notes.xhtml#n1".into()),
            Link::External("https://example.com".into())
        ]
    );
    assert!(p[4].anchors.iter().any(|a| a == "O/t/notes.xhtml#n1"));
}

#[test]
fn reads_epub_three_navigation() {
    let entries = navigation(
        "<nav epub:type='landmarks'><ol><li><a href='x'>No</a></li></ol></nav><nav epub:type='toc'><h1>Contents</h1><ol>\
         <li><span>Part</span><ol><li><a href='a.xhtml#b'>A <i>b</i></a></li></ol></li></ol></nav>",
        "O/nav.xhtml",
    );
    let entries: Vec<_> = entries
        .iter()
        .map(|e| (e.title.as_str(), e.level, e.target.as_deref().unwrap()))
        .collect();
    assert_eq!(
        entries,
        [("Part", 1, "O/a.xhtml#b"), ("A b", 2, "O/a.xhtml#b")]
    );
}

#[test]
fn refuses_copy_protection_but_allows_hidden_fonts() {
    let data = |algorithm: &str| {
        format!(
            "<encryption><enc:EncryptedData><enc:EncryptionMethod Algorithm='{algorithm}'/><ds:KeyInfo/></enc:EncryptedData></encryption>"
        )
    };
    assert!(!protected(&data("http://www.idpf.org/2008/embedding")));
    let locked = data("http://www.w3.org/2001/04/xmlenc#aes128-cbc");
    let file = book("locked", &[("META-INF/encryption.xml", locked.as_bytes())]);
    assert!(matches!(open(&file.0, None), Err(OpenError::Protected)));
}

#[test]
fn pictures_stay_in_the_file_and_previews_lose_nothing() {
    let long = "<p>x</p>".repeat(60);
    let file = book(
        "preview",
        &[
            ("O/b.opf", PACKAGE),
            ("O/t/one a.xhtml", long.as_bytes()),
            ("O/t/two.xhtml", b"<p><img src='../p.jpg' alt='a'/></p>"),
            (
                "O/p.jpg",
                b"\xff\xd8\xff\xc0\0\x07\x08\0\x20\0\x30\xff\xda\0\x02\xff\xd9",
            ),
        ],
    );
    let mut first = 0;
    let doc = open(&file.0, Some(&mut |doc: FlowDoc| first = doc.blocks.len())).unwrap();
    assert_eq!((first, doc.blocks.len()), (60, 1));
    let p = paragraphs(&doc);
    let Inline::Image(image) = &p[0].runs[0].content else {
        panic!()
    };
    assert_eq!(
        (image.width, image.height, image.data.held()),
        (36.0, 24.0, 0)
    );
    assert_eq!(image.data.load().unwrap().len(), 17);
}

#[test]
fn broken_books_are_errors() {
    let file = book(
        "broken",
        &[("O/b.opf", b"<package><spine><itemref idref='x'/>")],
    );
    assert!(matches!(open(&file.0, None), Err(OpenError::Damaged)));
    std::fs::write(&file.0, b"PK\x03\x04 not a zip").unwrap();
    assert!(matches!(open(&file.0, None), Err(OpenError::Damaged)));
}
