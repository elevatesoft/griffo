use super::*;
use std::collections::HashMap;

fn spans(fence: &str, source: &str) -> Vec<(Token, String)> {
    let mut spans = Vec::new();
    let mut joined = String::new();
    tokenize(for_fence(fence).unwrap(), source, &mut |piece| {
        let Piece::Text(kind, text) = piece else {
            return;
        };
        assert!(!text.is_empty());
        joined.push_str(text);
        if kind != Token::Text {
            spans.push((kind, text.to_owned()));
        }
    });
    assert_eq!(joined, source);
    spans
}

fn of(kind: Token, fence: &str, source: &str) -> Vec<String> {
    spans(fence, source)
        .into_iter()
        .filter_map(|(k, text)| (k == kind).then_some(text))
        .collect()
}

#[test]
fn files_are_recognized_by_name_or_extension() {
    for (name, fence) in [
        ("main.rs", "rust"),
        ("A.PY", "python"),
        ("component.tsx", "ts"),
        ("Makefile", "make"),
        ("makefile", "make"),
        ("CMakeLists.txt", "cmake"),
        ("Dockerfile", "docker"),
        (".zshrc", "sh"),
        ("Cargo.lock", "toml"),
        ("go.mod", "gomod"),
        ("paper.tex", "latex"),
        ("style.css", "css"),
    ] {
        let found = for_path(Path::new(name)).unwrap();
        assert!(std::ptr::eq(found, for_fence(fence).unwrap()), "{name}");
    }
    for name in [
        "page.html",
        "page.htm",
        "page.xhtml",
        "notes.txt",
        "a.md",
        "a.pdf",
        "a.",
        "README",
        "a",
        "a.csv",
        "rs",
    ] {
        assert!(for_path(Path::new(name)).is_none(), "{name}");
    }
    assert!(for_fence("").is_none());
    assert!(for_fence("unheard-of").is_none());
    assert!(for_fence("{.python #id}").is_some());
    assert!(for_fence("rust,no_run").is_some());
}

#[test]
fn the_mac_app_lists_every_extension() {
    let plist = include_str!("../../../../macos/Info.plist");
    let (_, list) = plist
        .split_once("<key>CFBundleTypeExtensions</key>")
        .unwrap();
    let (list, _) = list.split_once("</array>").unwrap();
    let listed: Vec<_> = list
        .split("<string>")
        .skip(1)
        .filter_map(|item| item.split('<').next())
        .collect();
    assert_eq!(listed, languages::extensions().collect::<Vec<_>>());
}

#[test]
fn names_are_unique_and_keywords_can_match() {
    for list in [
        |l: &Language| l.extensions,
        |l: &Language| l.files,
        |l: &Language| l.fences,
    ] {
        let mut seen = HashMap::new();
        for (i, language) in languages::ALL.iter().enumerate() {
            for name in list(language).split(' ').filter(|n| !n.is_empty()) {
                assert_eq!(seen.insert(name.to_lowercase(), i), None, "{name}");
            }
        }
    }
    for language in languages::ALL {
        for keyword in language.keywords.split(' ') {
            assert!(keyword.len() <= MAX_KEYWORD);
            assert!(language.flags & IGNORE_CASE == 0 || keyword == keyword.to_lowercase());
            assert!(
                keyword
                    .bytes()
                    .all(|b| word(b) || language.word.as_bytes().contains(&b)),
                "{keyword}"
            );
        }
    }
}

#[test]
fn blocks_join_back_into_the_exact_source() {
    let language = for_path(Path::new("a.rs")).unwrap();
    let numbered: String = (0..1000)
        .map(|n| format!("\tlet é{n} = \"{n}\";\n\n"))
        .collect();
    for source in [
        String::new(),
        "\n".into(),
        "\n\n  x  \n".into(),
        "é".repeat(MAX_LINE * 2 + 1),
        format!("{}\nb\n", "a b ".repeat(MAX_LINE)),
        format!("{}\n{}\n", "a".repeat(MAX_LINE), "b".repeat(MAX_LINE + 1)),
        numbered,
    ] {
        let mut blocks = Vec::new();
        let rest = read(
            source.replace('\n', "\r\n").as_bytes(),
            language,
            Some(&mut |doc| blocks.extend(doc.blocks)),
        );
        blocks.extend(rest.unwrap().blocks);
        let mut joined = String::new();
        for block in blocks {
            let Block::Paragraph(p) = block else { panic!() };
            let start = joined.len();
            for run in &p.runs {
                let crate::document::flow::Inline::Text(text) = &run.content else {
                    panic!()
                };
                joined.push_str(text);
            }
            assert!(joined[start..].lines().all(|line| line.len() <= MAX_LINE));
            joined.push_str(if p.continues { "" } else { "\n" });
        }
        assert_eq!(joined, source);
    }
    assert!(matches!(
        read(b"G@\0\0\0binary", language, None),
        Err(OpenError::Unsupported)
    ));
}

#[test]
fn rust() {
    let source = r####"/* a /* b */ c */ fn f<'a>(x: &'a str) -> char { let r#type = r##"q"#"##; x.len(); 'x' }
b'\'' 1_000u32 0..10 1.5e-3 "multi
line" // end"####;
    assert_eq!(
        spans("rust", source),
        [
            (Token::Comment, "/* a /* b */ c */"),
            (Token::Keyword, "fn"),
            (Token::Name, "f"),
            (Token::Name, "str"),
            (Token::Name, "char"),
            (Token::Keyword, "let"),
            (Token::String, "r##\"q\"#\"##"),
            (Token::String, "'x'"),
            (Token::String, r"'\''"),
            (Token::Number, "1_000u32"),
            (Token::Number, "0"),
            (Token::Number, "10"),
            (Token::Number, "1.5e-3"),
            (Token::String, "\"multi\nline\""),
            (Token::Comment, "// end"),
        ]
        .map(|(kind, text)| (kind, text.to_owned()))
    );
}

#[test]
fn strings_and_comments_in_other_languages() {
    use Token::{Comment, Keyword, Name, Number, String};
    for (kind, fence, source, expected) in [
        (
            Name,
            "py",
            "def load(path: str) -> Path: type(x)",
            &["load", "str", "Path"][..],
        ),
        (
            Name,
            "cpp",
            "int x; class widget { Point p; A B; };",
            &["int", "widget", "Point"],
        ),
        (
            String,
            "python",
            "x = f'''a\n'b' ''' + 'it\\'s'",
            &["'''a\n'b' '''", "'it\\'s'"][..],
        ),
        (
            String,
            "js",
            "a = b / c / d; x = /[/'\"]+/g; `a\n${b}`",
            &["/[/'\"]+/g", "`a\n${b}`"],
        ),
        (Keyword, "js", "obj.default = [...new Set()]", &["new"]),
        (String, "jsx", "<p>Don't</p>\nlet a = 'b'", &["'b'"]),
        (
            String,
            "cpp",
            "R\"x(a)\" b)x\" 'a'",
            &["R\"x(a)\" b)x\"", "'a'"],
        ),
        (
            Number,
            "cpp",
            "1'000'000 0xFFu 1.5f",
            &["1'000'000", "0xFFu", "1.5f"],
        ),
        (Keyword, "c", "#include <a.h>\nint x;", &["#include"]),
        (
            Comment,
            "sh",
            "echo $# ${x#y} a#b # real\n#!x",
            &["# real", "#!x"],
        ),
        (
            String,
            "sh",
            "cat <<'EOF'\ndon't\nEOF\necho \"$a\"",
            &["don't\n", "\"$a\""],
        ),
        (String, "sh", "x=$((1 << n))\necho 'a'", &["'a'"]),
        (
            String,
            "ruby",
            "a << B\nx = <<~T\n  don't\n  T\nputs 'x'",
            &["  don't\n", "'x'"],
        ),
        (
            Comment,
            "yaml",
            "a: b#c # note\nurl: http://x/#y",
            &["# note"],
        ),
        (String, "yaml", "a: it's\nb: 'x''y'", &["'x'", "'y'"]),
        (
            Comment,
            "css",
            "a{background:url(http://x/y)} /* c */",
            &["/* c */"],
        ),
        (
            Number,
            "css",
            "#fade { color: #FFF; width: 50% }",
            &["#FFF", "50%"],
        ),
        (Keyword, "sql", "SELECT a From b", &["SELECT", "From"]),
        (String, "sql", "'it''s'", &["'it'", "'s'"]),
        (
            Comment,
            "lua",
            "--[[ a\nb ]] x -- c",
            &["--[[ a\nb ]]", "-- c"],
        ),
        (String, "json", "{\"a\\\"b\": null}", &["\"a\\\"b\""]),
        (Comment, "latex", "50\\% of % note\n\\emph{x}", &["% note"]),
        (Keyword, "latex", "50\\% of % note\n\\emph{x}", &["\\emph"]),
        (
            Keyword,
            "html",
            "<p class='a'>1 < 2 if</p><script>if (a) b</script><style>@media{}</style>",
            &[
                "p", "p", "script", "if", "script", "style", "@media", "style",
            ],
        ),
        (
            String,
            "html",
            "a 'b' <i x=\"c>\" y='d'>'e'</i>",
            &["\"c>\"", "'d'"],
        ),
    ] {
        assert_eq!(of(kind, fence, source), expected, "{fence}: {source}");
    }
}

#[test]
fn broken_input_keeps_every_byte_and_stays_linear() {
    let pieces = [
        "\"", "'", "`", "\\", "/*", "*/", "//", "#", "<", "<<A", "<<", "</", "<script>", "<!--",
        "r#\"", "R\"(", "é", "🜲", "\n", " ", "0x", "1e+", ".", "%", "--[[", "{-", "(*", "a", "if",
        "\"\"\"", "=begin", "@\"", "/", "[", "]", "\u{0}", "\u{2028}", "$", "@", "''",
    ];
    let mut seed = 7_u64;
    for language in languages::ALL {
        for _ in 0..100 {
            let mut source = String::new();
            for _ in 0..24 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                source.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
            }
            let mut joined = String::new();
            tokenize(language, &source, &mut |piece| {
                if let Piece::Text(_, text) = piece {
                    joined.push_str(text);
                }
            });
            assert_eq!(joined, source);
        }
        for piece in pieces {
            for tail in ["", "\\"] {
                let source = format!("{piece}{tail}").repeat(4_000);
                let start = std::time::Instant::now();
                let mut length = 0;
                tokenize(language, &source, &mut |piece| {
                    if let Piece::Text(_, text) = piece {
                        length += text.len();
                    }
                });
                assert_eq!(length, source.len());
                assert!(
                    start.elapsed().as_secs() < 1,
                    "{}{piece:?}",
                    language.extensions
                );
            }
        }
    }
}

#[test]
fn names_make_an_outline() {
    let outline = |fence: &str, source: &str| {
        let mut names = Vec::new();
        tokenize(for_fence(fence).unwrap(), source, &mut |piece| {
            if let Piece::Name(name) = piece {
                names.push(format!("{}{}", "-".repeat(name.level.into()), name.title));
            }
        });
        names
    };
    for (fence, source, expected) in [
        (
            "rust",
            "struct Lexer<'a>;\nimpl<'a> Iterator for Lexer<'a> {\n    type Item = u8;\n    fn next(f: fn(u8) -> u8) -> impl Fn() {}\n}\n/* fn no() */ type A = B;",
            &["-Lexer", "-Iterator for Lexer", "-----next", "-A"][..],
        ),
        (
            "python",
            "class A(object):\n\tdef b(self):\n\t\treturn type(self)\n",
            &["-A", "-----b"],
        ),
        (
            "go",
            "func (r *Ring) Push(v int) {}\nfunc Map(f func(int) int) {}\ntype T struct {",
            &["-Push", "-Map", "-T"],
        ),
        (
            "c",
            "struct point { int x; };\nstatic struct point *make(int x)\n{\n  if (x) { f(x); }\n  struct point p = {0};\n}\nint sum(int a);\nvoid Foo::bar(int b) const : x(b) {}",
            &["-point", "-make", "-Foo::bar"],
        ),
        (
            "java",
            "public class A extends B {\n  @Override public int size() {\n    return new int[] {1}; }\n  A a = new A() {};\n}",
            &["-A", "---size"],
        ),
        (
            "js",
            "class A {\n  async b(c) {\n    if (c) { d(c) }\n    e(function () {})\n  }\n}\nfunction f() {}\ng(1)\nif (x) {}",
            &["-A", "---b", "-f"],
        ),
        (
            "sh",
            "build() {\n  echo hi\n}\nfunction test_all { :; }",
            &["-build", "-test_all"],
        ),
        (
            "ruby",
            "module M\n  def self.make\n  end\nend",
            &["-M", "---make"],
        ),
        ("json", "{\"class\": \"a\"}", &[]),
    ] {
        assert_eq!(outline(fence, source), expected, "{fence}");
    }
}
