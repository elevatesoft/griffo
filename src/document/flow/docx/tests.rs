use super::*;
use std::io::Write;

fn package(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, bytes) in parts {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn text(p: &Paragraph) -> String {
    p.runs
        .iter()
        .filter_map(|r| match &r.content {
            Inline::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn resolves_cascade_numbering_and_accepted_text() {
    let styles = br#"<w:styles xmlns:w="word">
      <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
      <w:style w:type="paragraph" w:styleId="Base"><w:pPr><w:spacing w:after="160"/></w:pPr><w:rPr><w:i/></w:rPr></w:style>
      <w:style w:type="paragraph" w:styleId="Title"><w:basedOn w:val="Base"/><w:pPr><w:outlineLvl w:val="0"/><w:numPr><w:numId w:val="4"/></w:numPr></w:pPr><w:rPr><w:b/></w:rPr></w:style>
      <w:style w:type="character" w:styleId="Em"><w:rPr><w:i/><w:b/><w:color w:val="112233"/><w:rFonts w:cs="Not the Latin font"/></w:rPr></w:style>
    </w:styles>"#;
    let theme = br#"<a:theme xmlns:a="theme"><a:themeElements><a:fontScheme><a:minorFont><a:latin typeface="Arial"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;
    let numbering = br#"<w:numbering xmlns:w="word">
      <w:abstractNum w:abstractNumId="2"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%1."/><w:pPr><w:ind w:left="480" w:hanging="240"/></w:pPr></w:lvl></w:abstractNum>
      <w:num w:numId="4"><w:abstractNumId w:val="2"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="3"/></w:lvlOverride></w:num>
    </w:numbering>"#;
    let document = br#"<w:document xmlns:w="word"><w:body>
      <w:p><w:pPr><w:pStyle w:val="Title"/><w:jc w:val="center"/></w:pPr>
        <w:r><w:rPr><w:rStyle w:val="Em"/><w:b w:val="1"/><w:sz w:val="30"/></w:rPr><w:t>Before &amp; </w:t></w:r>
        <w:del><w:r><w:delText>Deleted</w:delText></w:r></w:del>
        <w:moveFrom><w:r><w:t>Moved away</w:t></w:r></w:moveFrom>
        <w:ins><w:r><w:t>inserted</w:t><w:br w:type="page"/><w:drawing><w:t>not body</w:t></w:drawing><w:t> after</w:t></w:r></w:ins>
      </w:p><w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Second</w:t></w:r></w:p>
      <w:sectPr><w:pgSz w:w="12000"/><w:pgMar w:left="1000" w:right="1000"/></w:sectPr>
    </w:body></w:document>"#;
    let doc = parse(&package(&[
        ("word/document.xml", document),
        ("word/styles.xml", styles),
        ("word/theme/theme1.xml", theme),
        ("word/numbering.xml", numbering),
    ]))
    .unwrap();
    assert_eq!(doc.width, Some(500.0));
    let [Block::Paragraph(p), Block::Paragraph(p2)] = doc.blocks.as_slice() else {
        panic!()
    };
    assert_eq!(text(p), "Before & inserted after");
    assert_eq!(p.heading, Some(1));
    assert_eq!(p.marker.as_deref(), Some("III.\t"));
    assert_eq!(p2.marker.as_deref(), Some("IV.\t"));
    assert_eq!(p.style.align, super::super::Alignment::Center);
    assert_eq!(
        (p.style.left, p.style.first, p.style.after),
        (24.0, -12.0, 8.0)
    );
    assert_eq!(p.runs[0].style.font.as_deref(), Some("Arial"));
    assert_eq!(p.runs[0].style.size, 15.0);
    assert!(p.runs[0].style.bold && !p.runs[0].style.italic);
    assert!(p.runs[1].style.bold && p.runs[1].style.italic);
    assert_eq!(p.runs[0].style.color, Some(0x112233));
}

#[test]
fn projects_merges_footnotes_links_and_embedded_images() {
    let document = br#"<w:document xmlns:w="word" xmlns:r="rels" xmlns:wp="drawing" xmlns:a="image"><w:body>
      <w:p><w:bookmarkStart w:name="start"/><w:hyperlink r:id="link"><w:r><w:t>External</w:t></w:r></w:hyperlink>
      <w:r><w:footnoteReference w:id="7"/><w:drawing><wp:inline><wp:extent cx="25400" cy="12700"/><wp:docPr descr="Local figure"/><a:blip r:embed="pic"/></wp:inline></w:drawing></w:r></w:p>
      <w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Merged</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>
    </w:body></w:document>"#;
    let rels = br#"<Relationships><Relationship Id="link" Type="http://example/hyperlink" TargetMode="External" Target="https://example.org/?a=1&amp;b=2"/>
      <Relationship Id="pic" Type="http://example/image" Target="media/sample.png"/></Relationships>"#;
    let note = br#"<w:footnotes xmlns:w="word"><w:footnote w:id="7"><w:p><w:r><w:footnoteRef/><w:t>Footnote text</w:t></w:r></w:p></w:footnote></w:footnotes>"#;
    let doc = parse(&package(&[
        ("word/document.xml", document),
        ("word/_rels/document.xml.rels", rels),
        ("word/footnotes.xml", note),
        ("word/media/sample.png", image::PNG_1X1),
    ]))
    .unwrap();
    let [
        Block::Paragraph(p),
        Block::Table(t),
        Block::Paragraph(_),
        Block::Paragraph(note),
    ] = doc.blocks.as_slice()
    else {
        panic!()
    };
    assert_eq!(p.anchors, ["start"]);
    assert_eq!(p.runs[0].link, Link::target("https://example.org/?a=1&b=2"));
    assert_eq!(p.runs[1].link, Link::target("#griffo:note:7"));
    assert!(
        matches!(&p.runs[2].content, Inline::Image(i) if i.width == 2.0 && i.alt.as_deref() == Some("Local figure"))
    );
    assert_eq!(t.columns, 2);
    assert_eq!(t.cells.len(), 1);
    assert_eq!((t.cells[0].rows, t.cells[0].columns), (2, 2));
    assert_eq!(text(note), "Footnote text");
}

#[test]
fn damaged_documents_and_archive_boundaries() {
    assert!(matches!(parse(b"PK"), Err(OpenError::Damaged)));
    for bad in [
        "<document><body>",
        "<document><body></document>",
        "<!DOCTYPE a SYSTEM 'file:///private'><document/>",
    ] {
        assert!(matches!(
            parse(&package(&[("word/document.xml", bad.as_bytes())])),
            Err(OpenError::Damaged)
        ));
    }
    let deep = format!("{}{}", "<a>".repeat(80), "</a>".repeat(80));
    assert!(matches!(
        parse(&package(&[("word/document.xml", deep.as_bytes())])),
        Err(OpenError::TooLarge)
    ));
    let data = package(&[("word/document.xml", b"123456")]);
    let mut p = Package::new(&data).unwrap();
    p.remaining = 5;
    assert!(matches!(
        p.xml("word/document.xml"),
        Err(OpenError::TooLarge)
    ));
    assert!(relative("word/document.xml", "../../secret").is_none());
    assert!(relative("word/document.xml", "https%3a%2f%2fexample.org").is_none());
    assert!(relative("word/document.xml", "//host/path").is_none());
    assert_eq!(
        relative("word/document.xml", "media/a%20b.png").as_deref(),
        Some("word/media/a b.png")
    );
}

#[test]
fn stage_keeps_numbering_caps_and_drop_cap_across_the_preview_boundary() {
    let numbering = br#"<numbering>
        <abstractNum abstractNumId="1"><lvl ilvl="0"><numFmt val="decimal"/><lvlText val="%1."/></lvl></abstractNum>
        <num numId="1"><abstractNumId val="1"/></num>
    </numbering>"#;
    let numbered = r#"<p><pPr><numPr><numId val="1"/></numPr></pPr><r><rPr><smallCaps/></rPr><t>Mixed</t></r></p>"#;
    let mut source = String::from(
        r#"<document><body><p><pPr><sectPr><pgSz w="12000"/><pgMar left="1000" right="1000"/></sectPr></pPr><r><t>Start</t></r></p>"#,
    );
    source.push_str(&numbered.repeat(38));
    source.push_str(r#"<p><pPr><framePr dropCap="drop"/></pPr><r><rPr><sz val="96"/></rPr><t>T</t></r></p><sdt><sdtContent><p/><p><pPr><numPr><numId val="1"/></numPr></pPr><r><rPr><caps/></rPr><t>oday</t></r></p></sdtContent></sdt>"#);
    source.push_str(&"<!-- padding -->".repeat(5_000));
    source.push_str("<ignored></ignored>");
    source.push_str(&"<!-- padding -->".repeat(29_000));
    source.push_str("</body></document>");
    assert!(Xml::prefix(&source).unwrap().is_some());
    let data = package(&[
        ("word/document.xml", source.as_bytes()),
        ("word/numbering.xml", numbering),
    ]);
    let mut preview = None;
    let rest = read(
        &data,
        Some(&mut |part| {
            assert!(preview.is_none());
            preview = Some(part);
        }),
    )
    .unwrap();
    let preview = preview.unwrap();
    assert_eq!(preview.width, Some(500.0));
    assert_eq!(preview.blocks.len(), 39);
    let Block::Paragraph(p) = &preview.blocks[38] else {
        panic!();
    };
    assert_eq!(p.marker.as_deref(), Some("38.\t"));
    assert!(p.runs[0].style.small_caps);
    let [Block::Paragraph(_), Block::Paragraph(p)] = rest.blocks.as_slice() else {
        panic!();
    };
    assert_eq!(p.marker.as_deref(), Some("39.\t"));
    assert_eq!(text(p), "Today");
    assert_eq!(p.runs[0].style.size, p.runs[1].style.size);
    assert!(p.runs[1].style.all_caps);
}
