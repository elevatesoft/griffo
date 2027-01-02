use super::*;
use std::fs;

fn blocks(source: &str) -> Vec<Block> {
    parse(source.as_bytes(), None).unwrap().blocks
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

fn paragraphs(blocks: &[Block]) -> Vec<&Paragraph> {
    blocks
        .iter()
        .flat_map(|block| match block {
            Block::Paragraph(p) => vec![p],
            Block::Table(t) => t
                .cells
                .iter()
                .flat_map(|cell| paragraphs(&cell.blocks))
                .collect(),
        })
        .collect()
}

fn texts(source: &str) -> Vec<String> {
    paragraphs(&blocks(source))
        .into_iter()
        .map(|p| format!("{}{}", p.marker.as_deref().unwrap_or(""), words(p)))
        .collect()
}

#[test]
fn reads_prose_headings_links_and_entities() {
    let doc = blocks(
        "<!doctype html><html><head><title>Not body</title><style>p{}</style></head><body>\
         <h2 id=top>One &amp; <i>two</i></h2><p>First   line\n of <b>bold</b> <a href='#top'>up</a>\
         <a href=https://example.com/?a=1&amp;b=2>out</a> &eacute;&#8212;&#x97;&nope; a < b<p>Next",
    );
    let p = paragraphs(&doc);
    assert_eq!(p.len(), 3);
    assert_eq!((p[0].heading, words(p[0]).as_str()), (Some(2), "One & two"));
    assert_eq!(p[0].anchors, ["top"]);
    assert!(p[0].runs.iter().all(|run| run.style.bold));
    assert_eq!(words(p[1]), "First line of bold upout é——&nope; a < b");
    let links: Vec<_> = p[1].runs.iter().filter_map(|r| r.link.clone()).collect();
    assert_eq!(
        links,
        [
            Link::Anchor("top".into()),
            Link::External("https://example.com/?a=1&b=2".into())
        ]
    );
    assert_eq!(words(p[2]), "Next");
}

#[test]
fn skips_scripts_hidden_text_and_controls() {
    assert_eq!(
        texts(
            "<style>.gone{display:none} #x .y > i {display:none!important} @media print{p{display:none}}\
             @media screen {.also{visibility:hidden}}</style>\
             <script>document.write('<p>no</p>')</script><p class='big gone'>no</p><p hidden>no</p>\
             <p style='display : none'>no<p class=also>no<div id=x><span class=y><i style='display:inline'>no</i>\
             yes</span></div><template><p>no</p></template><button>no</button>\
             <select><option>no</select><noscript>kept</noscript><svg><text>no</text><path/></svg><p>last"
        ),
        ["yes", "kept", "last"]
    );
    assert!(
        paragraphs(&blocks("<a href=' JavaScript:alert(1)'>x</a>"))[0].runs[0]
            .link
            .is_none()
    );
}

#[test]
fn styles_follow_the_cascade() {
    let doc = blocks(
        "<style>/* { */ .b, .c{font-weight:700;text-align:center} p.b{font-weight:normal} .q:hover{font-style:italic}\
         .s{font-variant:small-caps;text-transform:uppercase}</style>\
         <p class=b>plain</p><div class=c>strong<p>inherits<p style='text-align:right;text-decoration:underline'>r\
         <p class='s q'>H<sub>2</sub>O <code>x</code> <del>d</del> <mark>m</mark>",
    );
    let p = paragraphs(&doc);
    assert!(!p[0].runs[0].style.bold && p[0].style.align == Alignment::Center);
    assert!(p[1].runs[0].style.bold && p[2].runs[0].style.bold);
    assert_eq!(
        (p[3].style.align, p[3].runs[0].style.underline),
        (Alignment::Right, true)
    );
    let run = |text: &str| {
        let found = p[4]
            .runs
            .iter()
            .find(|r| matches!(&r.content, Inline::Text(t) if t == text));
        found.unwrap().style.clone()
    };
    assert!(run("H").small_caps && run("H").all_caps && !run("H").italic);
    assert_eq!(run("2").script, -1);
    assert!(run("x").monospace && run("d").strike && run("m").background.is_some());
}

#[test]
fn numbers_and_nests_lists() {
    let source = "<ul><li>a<ol type=i start=3><li>b<p>more</p><li value=9>c</ol><li>d</ul>\
                  <ol reversed start=2><li>e<li>f</ol><ul style='list-style:none'><li>g</ul>";
    assert_eq!(
        texts(source),
        [
            "•\ta", "iii.\tb", "more", "ix.\tc", "•\td", "2.\te", "1.\tf", "g"
        ]
    );
    let doc = blocks(source);
    let p = paragraphs(&doc);
    assert_eq!((p[0].style.left, p[0].style.first), (18.0, -18.0));
    assert_eq!((p[1].style.left, p[1].style.first), (42.0, -24.0));
    assert_eq!((p[2].style.left, p[2].style.first), (42.0, 0.0));
    assert_eq!((p[3].style.after, p[4].style.after), (2.0, 8.0));
}

#[test]
fn builds_tables_and_flattens_page_layout() {
    let doc = blocks(
        "<table><caption>Cap</caption><tr><th rowspan=2>A<th colspan=99>B<tr><td>C<td>D\
         <tr><td>E<td colspan=2><ul><li>F</ul></table>After",
    );
    let [
        Block::Paragraph(_),
        Block::Table(t),
        Block::Paragraph(after),
    ] = doc.as_slice()
    else {
        panic!()
    };
    let cells: Vec<_> = t
        .cells
        .iter()
        .map(|c| (c.row, c.column, c.rows, c.columns))
        .collect();
    assert_eq!(
        cells,
        [
            (0, 0, 2, 1),
            (0, 1, 1, 2),
            (1, 1, 1, 1),
            (1, 2, 1, 1),
            (2, 0, 1, 1),
            (2, 1, 1, 2)
        ]
    );
    assert_eq!((t.columns, t.grid.len()), (3, 3));
    assert_eq!(after.style.before, AFTER);
    let layout = blocks("<table><tr><td>Menu<td><table><tr><td>x<td>y</table></table>");
    assert!(matches!(
        layout.as_slice(),
        [Block::Paragraph(_), Block::Table(_)]
    ));
}

#[test]
fn keeps_preformatted_lines_and_line_breaks() {
    assert_eq!(
        texts("<pre>\nfn a() {\r\n    b\n\n}\n</pre><p>one<br>two<br></p><p> <br> </p>"),
        ["fn a() {", "    b", "", "}", "one\u{2028}two"]
    );
}

#[test]
fn code_blocks_use_source_tokens_without_changing_decoded_text() {
    let doc = blocks(
        "<pre><code class='sample language-rust'>\nfn main() {\r\n    assert!(1 &lt; 2);\n}  </code></pre><p><code>inline</code></p>",
    );
    let paragraphs = paragraphs(&doc);
    assert_eq!(
        paragraphs.iter().map(|p| words(p)).collect::<Vec<_>>(),
        ["fn main() {", "    assert!(1 < 2);", "}  ", "inline"]
    );
    assert_eq!(
        paragraphs[0].runs[0].style.token,
        Some(code::Token::Keyword)
    );
    assert!(
        paragraphs[..3]
            .iter()
            .flat_map(|paragraph| &paragraph.runs)
            .all(|run| run.style.monospace && run.style.token.is_some())
    );
    assert!(paragraphs[3].runs[0].style.token.is_none());
}

#[test]
fn recovers_from_misnested_and_unclosed_markup() {
    let doc = blocks("<b>one<p>two</b>three</p>four<table><tr><td><b>x</table></i></p></div>five<");
    let p = paragraphs(&doc);
    assert_eq!(
        p.iter().map(|p| words(p)).collect::<Vec<_>>(),
        ["one", "twothree", "four", "x", "five<"]
    );
    assert!(p[1].runs[0].style.bold && !p[1].runs[1].style.bold);
    assert!(!p[4].runs[0].style.bold);
    for source in [
        "<",
        "</",
        "<!",
        "<!--",
        "<a",
        "<a b='",
        "<a b=\"<p>x",
        "&",
        "&#",
        "&#x;",
        "&#99999999999;",
        "<é>",
        "é<é",
        "<style>",
        "<style>a{",
        "<style>@media screen{a{b:c",
        "<script>",
        "<td>x<tr><li><dd>",
        "</table></td>",
        "<table><table><td><td rowspan=0 colspan=-1>",
        "<img src='data:image/png;base64,A'>",
    ] {
        let _ = blocks(source);
    }
    assert_eq!(texts("<a b=\"x>kept"), ["kept"]);
}

#[test]
fn hostile_input_stays_bounded() {
    let start = std::time::Instant::now();
    for (open, times) in [
        ("<div>", 200_000),
        ("<table><tr><td>", 50_000),
        ("<b>", 200_000),
        ("<a b=\"", 200_000),
        ("<!-", 200_000),
        ("<ul><li>", 100_000),
        ("<svg><path/>", 100_000),
        ("<p><i></p>x", 60_000),
    ] {
        let _ = parse(open.repeat(times).as_bytes(), None);
    }
    let rules = format!(
        "<style>{}</style>",
        ".a .b .a{color:red;font-weight:bold}".repeat(9000)
    );
    let _ = parse(
        format!("{rules}{}", "<i class=a>x".repeat(5000)).as_bytes(),
        None,
    );
    assert!(matches!(
        parse("<p>x".repeat(MAX_BLOCKS + 1).as_bytes(), None),
        Err(OpenError::TooLarge)
    ));
    assert!(start.elapsed().as_secs() < 60);
}

#[test]
fn encodings_follow_the_declared_charset() {
    let p = |data: &[u8]| words(paragraphs(&parse(data, None).unwrap().blocks)[0]);
    assert_eq!(
        p(b"<meta charset=windows-1251><p>\xcf\xf0\xe8\xe2\xe5\xf2"),
        "Привет"
    );
    assert_eq!(
        p(b"<meta http-equiv=x content='text/html; charset=Shift_JIS'><p>\x93\xfa\x96\x7b"),
        "日本"
    );
    assert_eq!(p(b"<p>caf\xe9"), "café");
    assert_eq!(p("<meta charset=latin1><p>café".as_bytes()), "café");
}

#[test]
fn pictures_come_only_from_the_page_or_its_folder() {
    let base = std::env::temp_dir().join(format!("griffo-html-{}", std::process::id()));
    let folder = base.join("page");
    fs::create_dir_all(folder.join("art")).unwrap();
    for path in ["page/art/a b.png", "secret.png"] {
        fs::write(base.join(path), image::PNG_1X1).unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(base.join("secret.png"), folder.join("link.png")).unwrap();
    let file = folder.join("page.html");
    fs::write(&file, "").unwrap();
    fs::write(folder.join("page.css"), ".x{display:none}").unwrap();
    let picture = |src: &str| {
        let secret = base.join("secret.png").display().to_string();
        let source = format!(
            "<img alt=alt width=40 src=\"{}\">",
            src.replace("SECRET", &secret)
        );
        let doc = parse(source.as_bytes(), Some(&file)).unwrap();
        matches!(&doc.blocks[0], Block::Paragraph(p) if matches!(&p.runs[0].content, Inline::Image(i) if i.width == 30.0))
    };
    assert!(!picture("missing.png"));
    for src in [
        "../secret.png",
        "SECRET",
        "file://SECRET",
        "link.png",
        "https://example.com/a.png",
        "//example.com/a.png",
        "art",
    ] {
        assert!(!picture(src), "{src}");
    }
    let doc = parse(
        b"<link rel=stylesheet href=page.css><p class=x>no<p>yes",
        Some(&file),
    )
    .unwrap();
    assert_eq!(doc.blocks.len(), 1);
    fs::remove_dir_all(base).unwrap();
}
