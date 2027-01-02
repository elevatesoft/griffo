use super::*;
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

fn package(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, data) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn p(block: &Block) -> &Paragraph {
    let Block::Paragraph(paragraph) = block else {
        panic!("expected paragraph");
    };
    paragraph
}

fn text(p: &Paragraph) -> String {
    p.runs
        .iter()
        .map(|run| match &run.content {
            Inline::Text(text) => text.as_str(),
            Inline::Image(_) => "[image]",
            Inline::Math(math) => math.source.as_str(),
        })
        .collect()
}

#[test]
fn projects_styles_mixed_text_links_and_notes() {
    let styles: &[u8] = br#"<office:document-styles><office:styles>
      <style:default-style style:family="paragraph"><style:paragraph-properties fo:margin-top="0.5cm"/></style:default-style>
      <style:style style:name="Body" style:family="paragraph"><style:text-properties fo:font-style="italic"/></style:style>
      <style:style style:name="Strong" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
      </office:styles></office:document-styles>"#;
    let content: &[u8] = br##"<?xml version="1.0"?>
      <office:document-content><office:automatic-styles>
      <style:style style:name="P1" style:family="paragraph" style:parent-style-name="Body">
        <style:paragraph-properties fo:text-align="center"/>
      </style:style></office:automatic-styles>
      <office:body><office:text>
      <text:h text:outline-level="2"><text:bookmark text:name="intro"/>Heading</text:h>
      <text:p text:style-name="P1"> One <text:span text:style-name="Strong">two &amp; <![CDATA[three]]></text:span><!-- drop --> four<text:s text:c="2"/><text:tab/><text:line-break/>five <text:a xlink:href="#intro">go</text:a><text:note><text:note-citation>7</text:note-citation><text:note-body><text:p>A note.</text:p></text:note-body></text:note></text:p>
      <text:p><text:a xlink:href="https://example.org/?x=1&amp;y=2">web</text:a><text:a xlink:href="javascript:ignored">inert</text:a><office:annotation><text:p>Hidden</text:p></office:annotation></text:p>
      </office:text></office:body></office:document-content>"##;
    let doc = parse(&package(&[
        ("mimetype", MEDIA_TYPE),
        ("styles.xml", styles),
        ("content.xml", content),
    ]))
    .unwrap();
    assert_eq!(doc.blocks.len(), 5);
    let heading = p(&doc.blocks[0]);
    assert_eq!(heading.heading, Some(2));
    assert_eq!(heading.anchors, ["intro"]);
    let body = p(&doc.blocks[1]);
    assert_eq!(text(body), "One two & three four  \t\nfive go7");
    assert_eq!(body.style.align, Alignment::Center);
    assert!((body.style.before - 14.17).abs() < 0.01);
    assert!(body.runs[1].style.italic && body.runs[1].style.bold);
    assert_eq!(body.runs[3].link, Some(Link::Anchor("intro".into())));
    let citation = body.runs.last().unwrap();
    assert_eq!(citation.link, Some(Link::Anchor("odt-note:1".into())));
    assert_eq!(citation.style.script, 1);
    assert_eq!(text(p(&doc.blocks[2])), "webinert");
    assert_eq!(
        p(&doc.blocks[2]).runs[0].link,
        Some(Link::External("https://example.org/?x=1&y=2".into()))
    );
    assert!(p(&doc.blocks[2]).runs[1].link.is_none());
    assert_eq!(text(p(&doc.blocks[3])), "Notes");
    let note = p(&doc.blocks[4]);
    assert_eq!(text(note), "7  A note.");
    assert_eq!(note.anchors, ["odt-note:1"]);
    assert_eq!(
        note.runs[0].link,
        Some(Link::Anchor("odt-noteref:1".into()))
    );
}

#[test]
fn projects_nested_lists_repeated_cells_spans_and_embedded_images() {
    let content: &[u8] = br#"<office:document-content><office:automatic-styles>
      <text:list-style style:name="L"><text:list-level-style-number text:level="1" style:num-format="I" text:start-value="4" style:num-suffix=")"/>
      <text:list-level-style-bullet text:level="2" text:bullet-char="-"/></text:list-style>
      </office:automatic-styles><office:body><office:text>
      <text:list text:style-name="L"><text:list-item><text:p>First</text:p><text:list><text:list-item><text:p>Nested</text:p></text:list-item></text:list></text:list-item><text:list-item><text:p>Second</text:p></text:list-item></text:list>
      <table:table><table:table-header-rows><table:table-row><table:table-cell table:number-columns-spanned="2"><text:p>Wide</text:p></table:table-cell><table:covered-table-cell/></table:table-row></table:table-header-rows>
      <table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="2"><text:p>R</text:p></table:table-cell></table:table-row></table:table>
      <text:p><draw:frame svg:width="1in"><draw:image xlink:href="Pictures/p%20q.png"/><svg:title>Figure</svg:title></draw:frame></text:p>
      <text:p><draw:frame><draw:image xlink:href="https://example.org/no.png"/><svg:desc>Alternative</svg:desc></draw:frame></text:p>
      </office:text></office:body></office:document-content>"#;
    let doc = parse(&package(&[
        ("content.xml", content),
        ("Pictures/p q.png", image::PNG_1X1),
    ]))
    .unwrap();
    let markers: Vec<_> = doc.blocks[..3]
        .iter()
        .map(|block| p(block).marker.as_deref())
        .collect();
    assert_eq!(markers, [Some("IV)"), Some("-"), Some("V)")]);
    assert!(p(&doc.blocks[1]).style.left > p(&doc.blocks[0]).style.left);
    let Block::Table(table) = &doc.blocks[3] else {
        panic!("expected table");
    };
    assert_eq!(table.columns, 2);
    assert_eq!(table.cells.len(), 5);
    assert_eq!(table.cells[0].columns, 2);
    assert_eq!((table.cells[4].row, table.cells[4].column), (2, 1));
    let Inline::Image(image) = &p(&doc.blocks[4]).runs[0].content else {
        panic!("expected image");
    };
    assert_eq!((image.width, image.height), (72.0, 72.0));
    assert_eq!(image.alt.as_deref(), Some("Figure"));
    assert_eq!(text(p(&doc.blocks[5])), "Alternative");
}

#[test]
fn refuses_bad_xml_protected_packages_and_excessive_repeats() {
    for xml in [
        b"<office:document-content><office:body><office:text><text:p></office:text></office:body></office:document-content>".as_slice(),
        b"<!DOCTYPE x SYSTEM 'https://example.org/evil.dtd'><x/>",
        b"<office:document-content><office:body><office:text><text:p>&external;</text:p></office:text></office:body></office:document-content>",
    ] {
        assert!(matches!(parse(&package(&[("content.xml", xml)])), Err(OpenError::Damaged)));
    }
    assert!(matches!(
        parse(&package(&[(
            "META-INF/manifest.xml",
            b"<manifest><file-entry><encryption-data/></file-entry></manifest>"
        )])),
        Err(OpenError::Unsupported)
    ));
    let repeats = b"<office:document-content><office:body><office:text><table:table><table:table-row table:number-rows-repeated='106000'><table:table-cell/></table:table-row></table:table></office:text></office:body></office:document-content>";
    assert!(matches!(
        parse(&package(&[("content.xml", repeats)])),
        Err(OpenError::TooLarge)
    ));
    assert!(matches!(parse(b"broken zip"), Err(OpenError::Damaged)));
}
