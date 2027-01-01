pub(super) const MULTILINE: u8 = 1;

pub(super) const NESTED: u16 = 1;
pub(super) const IGNORE_CASE: u16 = 1 << 1;
pub(super) const LOOSE: u16 = 1 << 2;
pub(super) const SPACED: u16 = 1 << 3;
pub(super) const CHARS: u16 = 1 << 4;
pub(super) const RAW: u16 = 1 << 5;
pub(super) const REGEX: u16 = 1 << 6;
pub(super) const HEREDOC: u16 = 1 << 7;
pub(super) const SHELL: u16 = 1 << 8;
pub(super) const CSS: u16 = 1 << 9;
pub(super) const METHODS: u16 = 1 << 10;
pub(super) const OPEN: u16 = 1 << 11;

pub(super) enum Syntax {
    Plain,
    Code,
    Markup,
    Tex,
}

type Quote = (&'static str, &'static str, u8, u8);

pub(crate) struct Language {
    pub(super) extensions: &'static str,
    pub(super) fences: &'static str,
    pub(super) files: &'static str,
    pub(super) syntax: Syntax,
    pub(super) line: &'static str,
    pub(super) block: &'static [(&'static str, &'static str)],
    pub(super) strings: &'static [Quote],
    pub(super) word: &'static str,
    pub(super) flags: u16,
    pub(super) keywords: &'static str,
}

const SLASH: u8 = b'\\';
const DOUBLE: Quote = ("\"", "\"", SLASH, 0);
const SINGLE: Quote = ("'", "'", SLASH, 0);
const TRIPLE: Quote = ("\"\"\"", "\"\"\"", SLASH, MULTILINE);
const DOUBLE_LINES: Quote = ("\"", "\"", SLASH, MULTILINE);
const SINGLE_LINES: Quote = ("'", "'", SLASH, MULTILINE);
const BACKTICK: Quote = ("`", "`", SLASH, MULTILINE);
const LITERAL: Quote = ("'", "'", 0, 0);

const C_BLOCK: &[(&str, &str)] = &[("/*", "*/")];

const PLAIN: Language = Language {
    extensions: "",
    fences: "",
    files: "",
    syntax: Syntax::Plain,
    line: "",
    block: &[],
    strings: &[],
    word: "",
    flags: 0,
    keywords: "",
};

const C: Language = Language {
    syntax: Syntax::Code,
    line: "//",
    block: C_BLOCK,
    strings: &[DOUBLE, SINGLE],
    ..PLAIN
};

const HASH: Language = Language {
    syntax: Syntax::Code,
    line: "#",
    strings: &[DOUBLE, SINGLE],
    ..PLAIN
};

pub(super) static ALL: &[Language] = &[
    Language {
        extensions: "rs",
        fences: "rust",
        strings: &[DOUBLE_LINES],
        flags: NESTED | CHARS | RAW,
        keywords: "as async await box break const continue crate dyn else enum extern false fn for if impl in let loop macro_rules match mod move mut pub ref return self Self static struct super trait true type union unsafe use where while yield bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize",
        ..C
    },
    Language {
        extensions: "py pyi pyw",
        fences: "python python3 pycon",
        files: "SConstruct SConscript",
        strings: &[TRIPLE, ("'''", "'''", SLASH, MULTILINE), DOUBLE, SINGLE],
        keywords: "False None True and as assert async await bool break bytes class continue def del elif else except finally float for from global if import in int is lambda match case nonlocal not or pass raise return self str try while with yield",
        ..HASH
    },
    Language {
        extensions: "js mjs cjs jsx",
        fences: "javascript node",
        strings: &[BACKTICK, DOUBLE, SINGLE],
        word: "$",
        flags: REGEX | METHODS | OPEN,
        keywords: "async await break case catch class const continue debugger default delete do else export extends false finally for from function get if import in instanceof let new null of return set static super switch this throw true try typeof undefined var void while with yield",
        ..C
    },
    Language {
        extensions: "ts mts cts tsx",
        fences: "typescript",
        strings: &[BACKTICK, DOUBLE, SINGLE],
        word: "$",
        flags: REGEX | METHODS | OPEN,
        keywords: "abstract any as asserts async await bigint boolean break case catch class const constructor continue debugger declare default delete do else enum export extends false finally for from function get if implements import in infer instanceof interface is keyof let module namespace never new null number of override private protected public readonly return satisfies set static string super switch symbol this throw true try type typeof undefined unique unknown var void while with yield",
        ..C
    },
    Language {
        extensions: "c h cpp cc cxx hpp hh hxx ino cu cl m mm",
        fences: "c++ objc objective-c objectivec arduino cuda opencl",
        flags: RAW | METHODS,
        word: "@#",
        keywords: "#define #elif #else #endif #error #if #ifdef #ifndef #import #include #line #pragma #undef #warning @autoreleasepool @catch @class @end @finally @implementation @import @interface @optional @private @property @protocol @public @required @selector @synchronized @synthesize @throw @try BOOL NO NULL YES alignas alignof and asm auto bool break case catch char char16_t char32_t char8_t class co_await co_return co_yield concept const const_cast consteval constexpr constinit continue decltype default delete do double dynamic_cast else enum explicit export extern false final float for friend goto id if inline instancetype int long mutable namespace new nil noexcept not nullptr operator or override private protected public register reinterpret_cast requires restrict return self short signed sizeof static static_assert static_cast struct super switch template this thread_local throw true try typedef typeid typename union unsigned using virtual void volatile wchar_t while",
        ..C
    },
    Language {
        extensions: "cs csx",
        fences: "csharp c#",
        word: "#",
        strings: &[
            TRIPLE,
            ("$@\"", "\"", 0, MULTILINE),
            ("@$\"", "\"", 0, MULTILINE),
            ("@\"", "\"", 0, MULTILINE),
            DOUBLE,
            SINGLE,
        ],
        flags: METHODS,
        keywords: "#define #elif #else #endif #if #nullable #pragma #region #endregion abstract as async await base bool break byte case catch char checked class const continue decimal default delegate do double else enum event explicit extern false finally fixed float for foreach get global goto if implicit in init int interface internal is lock long namespace new not null operator or out override params partial private protected public readonly record ref required return sbyte sealed set short sizeof stackalloc static string struct switch this throw true try typeof uint ulong unchecked unsafe ushort using value var virtual void volatile when where while with yield",
        ..C
    },
    Language {
        extensions: "go",
        fences: "golang",
        strings: &[("`", "`", 0, MULTILINE), DOUBLE, SINGLE],
        keywords: "any bool break byte case chan complex128 complex64 const continue default defer else error fallthrough false float32 float64 for func go goto if import int int16 int32 int64 int8 interface iota map nil package range return rune select string struct switch true type uint uint16 uint32 uint64 uint8 uintptr var",
        ..C
    },
    Language {
        fences: "gomod",
        files: "go.mod go.work",
        keywords: "exclude go module replace require retract toolchain use",
        ..C
    },
    Language {
        extensions: "java",
        strings: &[TRIPLE, DOUBLE, SINGLE],
        word: "@",
        flags: METHODS,
        keywords: "abstract assert boolean break byte case catch char class const continue default do double else enum extends false final finally float for goto if implements import instanceof int interface long native new null package permits private protected public record return sealed short static strictfp super switch synchronized this throw throws transient true try var void volatile while yield",
        ..C
    },
    Language {
        extensions: "kt kts",
        fences: "kotlin",
        strings: &[("\"\"\"", "\"\"\"", 0, MULTILINE), DOUBLE, SINGLE],
        flags: NESTED,
        keywords: "abstract actual annotation as break by catch class companion const constructor continue crossinline data do else enum expect external false final finally for fun get if import in infix init inline inner interface internal is lateinit noinline null object open operator out override package private protected public reified return sealed set super suspend tailrec this throw true try typealias val value var vararg when where while",
        ..C
    },
    Language {
        extensions: "swift",
        strings: &[TRIPLE, DOUBLE],
        flags: NESTED | RAW,
        word: "@#",
        keywords: "#available #else #elseif #endif #if #selector @escaping @main @objc @available Any Self actor as associatedtype async await break case catch class continue convenience default defer deinit didSet do dynamic else enum extension fallthrough false fileprivate final for func get guard if import in indirect infix init inout internal is isolated lazy let mutating nil nonisolated nonmutating open operator optional override postfix precedencegroup prefix private protocol public repeat required rethrows return self set some static struct subscript super switch throw throws true try typealias unowned var weak where while willSet",
        ..C
    },
    Language {
        extensions: "scala sc sbt",
        strings: &[("\"\"\"", "\"\"\"", 0, MULTILINE), DOUBLE],
        flags: NESTED | CHARS,
        keywords: "abstract case catch class def do else enum export extends extension false final finally for forSome given if implicit import inline lazy match new null object opaque open override package private protected return sealed super then this throw trait transparent true try type using val var while with yield",
        ..C
    },
    Language {
        extensions: "dart",
        strings: &[TRIPLE, ("'''", "'''", SLASH, MULTILINE), DOUBLE, SINGLE],
        flags: NESTED | METHODS,
        keywords: "abstract as assert async await base break case catch class const continue covariant default deferred do dynamic else enum export extends extension external factory false final finally for get if implements import in interface is late library mixin new null on operator part required rethrow return sealed set show static super switch sync this throw true try typedef var void when while with yield",
        ..C
    },
    Language {
        extensions: "zig zon",
        strings: &[("\\\\", "\n", 0, MULTILINE), DOUBLE, SINGLE],
        block: &[],
        word: "@",
        keywords: "align allowzero and anyerror anyframe anytype asm async await bool break callconv catch comptime const continue defer else enum errdefer error export extern false fn for if inline linksection noalias noinline nosuspend null opaque or orelse packed pub resume return struct suspend switch test threadlocal true try type undefined union unreachable usingnamespace var void volatile while",
        ..C
    },
    Language {
        extensions: "groovy gradle",
        files: "Jenkinsfile",
        strings: &[TRIPLE, ("'''", "'''", SLASH, MULTILINE), DOUBLE, SINGLE],
        keywords: "abstract as assert boolean break byte case catch char class const continue default do double else enum extends false final finally float for if implements import in instanceof int interface long new null package private protected public return short static super switch this throw throws trait true try var void while",
        ..C
    },
    Language {
        extensions: "php phtml",
        line: "// #",
        word: "$",
        strings: &[DOUBLE, SINGLE],
        flags: IGNORE_CASE,
        keywords: "abstract and array as bool break callable case catch class clone const continue declare default do echo else elseif empty endfor endforeach endif endswitch endwhile enum extends false final finally float fn for foreach function global if implements include include_once instanceof insteadof int interface isset list match mixed namespace new null or php print private protected public readonly require require_once return self static string switch throw trait true try unset use var void while xor yield",
        ..C
    },
    Language {
        extensions: "proto",
        fences: "protobuf",
        keywords: "bool bytes double enum extend extensions false fixed32 fixed64 float import int32 int64 map max message oneof option optional package repeated required reserved returns rpc service sfixed32 sfixed64 sint32 sint64 stream string syntax to true uint32 uint64",
        ..C
    },
    Language {
        extensions: "glsl vert frag wgsl hlsl metal",
        fences: "shader",
        word: "#@",
        keywords: "#define #else #endif #extension #if #ifdef #ifndef #include #version attribute bool break case const constant continue default device discard do else enum false float float2 float3 float4 float4x4 fn for fragment if in inout int kernel layout let loop mat2 mat3 mat4 out precision private return sampler sampler2D static struct switch true type uint uniform using var varying vec2 vec3 vec4 vertex void while",
        ..C
    },
    Language {
        extensions: "json jsonc json5 jsonl ndjson geojson webmanifest",
        files: ".prettierrc .babelrc .eslintrc composer.lock",
        keywords: "false null true",
        ..C
    },
    Language {
        extensions: "css",
        line: "",
        word: "-@",
        flags: CSS,
        keywords: "@charset @container @font-face @import @keyframes @layer @media @namespace @page @property @scope @starting-style @supports and from not only or to",
        ..C
    },
    Language {
        extensions: "scss less",
        fences: "sass",
        word: "-@$",
        flags: CSS,
        keywords: "@charset @container @content @debug @each @else @error @extend @font-face @for @forward @function @if @import @include @keyframes @layer @media @mixin @page @return @supports @use @warn @while and false from in not null only or through to true",
        ..C
    },
    Language {
        extensions: "graphql gql",
        strings: &[TRIPLE, DOUBLE],
        keywords: "directive enum extend false fragment implements input interface mutation null on query repeatable scalar schema subscription true type union",
        ..HASH
    },
    Language {
        extensions: "sh bash zsh ksh command fish",
        fences: "shell shellscript console shell-session",
        files: ".bashrc .bash_profile .bash_aliases .profile .zshrc .zprofile .zshenv .envrc PKGBUILD",
        strings: &[DOUBLE_LINES, ("'", "'", 0, MULTILINE)],
        word: "-",
        flags: SPACED | HEREDOC | SHELL | METHODS | OPEN,
        keywords: "alias begin break case continue declare do done elif else end esac eval exec exit export false fi for function if in local readonly return select set shift source switch then time trap true typeset unset until while",
        ..HASH
    },
    Language {
        extensions: "ps1 psm1 psd1",
        fences: "powershell pwsh",
        block: &[("<#", "#>")],
        strings: &[
            ("@\"", "\n\"@", 0, MULTILINE),
            ("@'", "\n'@", 0, MULTILINE),
            ("\"", "\"", b'`', MULTILINE),
            ("'", "'", 0, MULTILINE),
        ],
        word: "-$",
        flags: IGNORE_CASE,
        keywords: "$false $null $true begin break catch class continue data do dynamicparam else elseif end enum exit filter finally for foreach from function if in param process return switch throw trap try until using while",
        ..HASH
    },
    Language {
        extensions: "bat cmd",
        fences: "batch dos",
        line: ":: rem @rem",
        strings: &[("\"", "\"", 0, 0)],
        flags: IGNORE_CASE,
        keywords: "call cd cls copy del do echo else endlocal errorlevel exist exit for goto if in not off on pause set setlocal shift start",
        ..HASH
    },
    Language {
        extensions: "rb rake gemspec podspec ru",
        fences: "ruby",
        files: "Gemfile Rakefile Podfile Fastfile Brewfile Vagrantfile",
        block: &[("=begin", "=end")],
        word: "@$",
        flags: REGEX | HEREDOC,
        keywords: "BEGIN END alias and attr_accessor attr_reader attr_writer begin break case class def defined do else elsif end ensure extend false for if in include loop module next nil not or private protected public raise redo require require_relative rescue retry return self super then true undef unless until when while yield",
        ..HASH
    },
    Language {
        extensions: "ex exs",
        fences: "elixir",
        strings: &[TRIPLE, DOUBLE_LINES, SINGLE],
        word: "@",
        keywords: "after alias and case catch cond def defimpl defmacro defmodule defp defprotocol defstruct do else end false fn for if import in nil not or quote raise receive require rescue true try unless unquote use when with",
        ..HASH
    },
    Language {
        extensions: "erl hrl",
        fences: "erlang",
        line: "%",
        word: "-",
        keywords: "-define -export -import -include -module -record -spec -type after and andalso band begin bnot bor bsl bsr bxor case catch div end false fun if not of or orelse receive rem true try when xor",
        ..HASH
    },
    Language {
        extensions: "r",
        fences: "rlang",
        strings: &[DOUBLE_LINES, SINGLE_LINES, BACKTICK],
        keywords: "FALSE Inf NA NULL NaN TRUE break else for function if in library next repeat require return while",
        ..HASH
    },
    Language {
        extensions: "jl",
        fences: "julia",
        block: &[("#=", "=#")],
        strings: &[TRIPLE, DOUBLE_LINES],
        flags: NESTED | CHARS,
        keywords: "abstract baremodule begin break catch const continue do else elseif end export false finally for function global if import in isa let local macro missing module mutable nothing primitive quote return struct true try type using where while",
        ..HASH
    },
    Language {
        extensions: "nix",
        block: C_BLOCK,
        strings: &[("''", "''", 0, MULTILINE), DOUBLE_LINES],
        word: "-'",
        keywords: "assert builtins else false if import in inherit let null or rec then true with",
        ..HASH
    },
    Language {
        extensions: "tf tfvars hcl",
        fences: "terraform",
        line: "# //",
        block: C_BLOCK,
        strings: &[DOUBLE],
        keywords: "any bool check data dynamic else endfor endif false for for_each if import in list locals map module moved null number output provider resource set string terraform true variable",
        ..HASH
    },
    Language {
        extensions: "toml",
        files: "Cargo.lock Pipfile poetry.lock uv.lock",
        strings: &[TRIPLE, ("'''", "'''", 0, MULTILINE), DOUBLE, LITERAL],
        word: "-",
        keywords: "false inf nan true",
        ..HASH
    },
    Language {
        extensions: "yaml yml",
        files: ".clang-format .clang-tidy",
        strings: &[DOUBLE_LINES, ("'", "'", 0, MULTILINE)],
        word: "-",
        flags: LOOSE | SPACED | IGNORE_CASE,
        keywords: "false no null off on true yes",
        ..HASH
    },
    Language {
        extensions: "ini cfg conf properties env desktop service editorconfig gitconfig",
        fences: "dosini dotenv systemd",
        files: ".editorconfig .gitconfig .gitmodules .npmrc .env .env.example .env.local",
        line: "# ;",
        word: "-",
        flags: LOOSE | SPACED | IGNORE_CASE,
        keywords: "false no off on true yes",
        ..HASH
    },
    Language {
        extensions: "mk mak",
        fences: "make makefile",
        files: "Makefile GNUmakefile",
        word: "-",
        flags: LOOSE | SPACED | SHELL,
        keywords: "define else endef endif export ifdef ifeq ifndef ifneq include override private unexport vpath",
        ..HASH
    },
    Language {
        extensions: "just",
        files: "Justfile",
        strings: &[DOUBLE, LITERAL, ("`", "`", 0, 0)],
        word: "-",
        flags: LOOSE | SPACED,
        keywords: "alias else export if import mod set",
        ..HASH
    },
    Language {
        extensions: "cmake",
        files: "CMakeLists.txt",
        block: &[("#[[", "]]")],
        strings: &[DOUBLE_LINES],
        flags: IGNORE_CASE,
        keywords: "add_executable add_library add_subdirectory break cmake_minimum_required continue else elseif endforeach endfunction endif endmacro endwhile false find_package foreach function if include install macro message off on option project return set target_include_directories target_link_libraries true while",
        ..HASH
    },
    Language {
        extensions: "dockerfile containerfile",
        fences: "docker",
        files: "Dockerfile Containerfile",
        word: "-",
        flags: LOOSE | SPACED | IGNORE_CASE | HEREDOC | SHELL,
        keywords: "add arg as cmd copy entrypoint env expose from healthcheck label maintainer onbuild run shell stopsignal user volume workdir",
        ..HASH
    },
    Language {
        extensions: "gitignore gitattributes dockerignore",
        files: ".gitignore .gitattributes .dockerignore .npmignore .prettierignore .eslintignore CODEOWNERS",
        strings: &[],
        flags: SPACED,
        ..HASH
    },
    Language {
        extensions: "sql",
        fences: "mysql postgres postgresql sqlite plsql",
        line: "--",
        block: C_BLOCK,
        strings: &[
            ("'", "'", 0, MULTILINE),
            ("\"", "\"", 0, 0),
            ("`", "`", 0, 0),
        ],
        flags: IGNORE_CASE,
        keywords: "add all alter and any as asc autoincrement begin between bigint blob boolean by cascade case cast char check collate column commit constraint create cross current_date current_timestamp database date decimal default delete desc distinct double drop else end except exists explain false float foreign from full function grant group having if ilike in index inner insert int integer intersect interval into is join json jsonb key left like limit materialized not null numeric offset on or order outer over partition primary procedure real recursive references replace returning returns revoke right rollback row rows select serial set smallint table temporary text then time timestamp to transaction trigger true truncate union unique update using values varchar view when where window with",
        ..HASH
    },
    Language {
        extensions: "lua",
        line: "--",
        block: &[("--[[", "]]"), ("--[=[", "]=]")],
        strings: &[("[[", "]]", 0, MULTILINE), DOUBLE, SINGLE],
        keywords: "and break do else elseif end false for function goto if in local nil not or repeat return then true until while",
        ..HASH
    },
    Language {
        extensions: "hs",
        fences: "haskell",
        line: "--",
        block: &[("{-", "-}")],
        strings: &[DOUBLE],
        word: "'",
        flags: NESTED | CHARS,
        keywords: "case class data default deriving do else family forall foreign hiding if import in infix infixl infixr instance let module newtype of qualified then type where",
        ..HASH
    },
    Language {
        extensions: "ml mli fs fsi fsx",
        fences: "ocaml fsharp f#",
        line: "//",
        block: &[("(*", "*)")],
        strings: &[TRIPLE, DOUBLE_LINES],
        flags: NESTED | CHARS,
        keywords: "and as assert async begin class constraint do done downto else end exception external false for fun function functor if in include inherit inline interface lazy let match member method module mutable namespace new null object of open or override private rec return sig static struct then to true try type use val virtual when while with yield",
        ..HASH
    },
    Language {
        extensions: "clj cljs cljc edn lisp el scm rkt",
        fences: "clojure elisp scheme racket common-lisp",
        line: ";",
        strings: &[DOUBLE_LINES],
        word: "-?!*:",
        keywords: "and case cond def define defmacro defn defn- defun defvar do else false fn for if lambda let let* letrec loop nil not ns or quote recur require set! t true unless when",
        ..HASH
    },
    Language {
        extensions: "xml xsd xsl xslt plist vue svelte storyboard xib csproj vcxproj props targets",
        fences: "html htm xhtml svg markup",
        syntax: Syntax::Markup,
        ..PLAIN
    },
    Language {
        extensions: "tex sty cls bib ltx",
        fences: "latex bibtex",
        syntax: Syntax::Tex,
        ..PLAIN
    },
    Language {
        extensions: "log diff patch lock vim",
        files: ".vimrc",
        ..PLAIN
    },
];

#[cfg(test)]
pub(crate) fn extensions() -> impl Iterator<Item = &'static str> {
    ALL.iter()
        .flat_map(|language| language.extensions.split(' '))
        .filter(|extension| !extension.is_empty())
}
