# Griffo

A 6 MB document viewer for macOS, written in Rust. It opens PDF, Word, RTF, Markdown and plain text, completely local.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/griffo-dark.webp">
    <img src="docs/images/griffo-light.webp" width="720" alt="A Griffo window showing a chapter of a book, with page thumbnails in the sidebar.">
  </picture>
</p>

- **The window is your document.** One button opens the sidebar, another switches between light and dark. Everything else is in the menus.
- **Dark mode reaches the page.** Griffo recolors the paper and ink of a PDF and leaves most photos alone.
- **Your files stay on your Mac.** There are no accounts, analytics or update checks, and images a document links to are never fetched.
- **One small executable.** It's built with [hayro](https://github.com/LaurenzV/hayro), [quick-xml](https://github.com/tafia/quick-xml), [zip](https://github.com/zip-rs/zip2) and [objc2](https://github.com/madsmtm/objc2) on Apple's own frameworks, with no web view inside.

## Formats

| Format | What you see |
| --- | --- |
| **PDF** | The original pages, with thumbnails, contents, zoom and password support |
| **Word** `.docx` | One continuous column, with tables, images and footnotes |
| **RTF** | One continuous column, with basic tables and images |
| **Markdown** | Headings, lists, quotes, code and links, formatted |
| **Plain text** | Exactly as written |

Find and copy work in all of them. Scanned pages need a text layer.

## Build and run

You need a Mac with Apple silicon, macOS 14 or later, the Xcode Command Line Tools and [rustup](https://rustup.rs), which picks the right Rust version for you.

```sh
git clone https://github.com/elevatesoft/griffo.git
cd griffo
sh scripts/bundle-macos.sh
open target/bundle/Griffo.app
```

Move `Griffo.app` to your Applications folder to keep it.

| Shortcut | Action |
| --- | --- |
| <kbd>⌘O</kbd> | Open a document |
| <kbd>⌘F</kbd> | Find |
| <kbd>⌥⌘S</kbd> | Show or hide the sidebar |
| <kbd>⌘+</kbd> <kbd>⌘−</kbd> <kbd>⌘0</kbd> | Zoom a PDF in, out, or back to fit |
| <kbd>⌘,</kbd> | Change the appearance, colors and interface font |

## Make it yours

Settings covers the colors and the font. For anything deeper, change the code and run it on a document of your own:

```sh
cargo run -- /path/to/document.pdf
```

| To change | Start in |
| --- | --- |
| Paper, ink and highlight colors | [`src/colors.rs`](src/colors.rs) |
| The window, sidebar, menus and settings | [`src/platform/macos.rs`](src/platform/macos.rs) and [`src/platform/macos/`](src/platform/macos) |
| How each format is read | [`src/document/`](src/document) |
| How Word, RTF, Markdown and text are laid out | [`src/view/flow.rs`](src/view/flow.rs) |

Rust code reads every format and draws PDF pages. AppKit provides the window and lays out flowing text, and PDFKit is used only to read a PDF's contents list. The checks, and the limits that keep the app small, are in [CONTRIBUTING.md](CONTRIBUTING.md).

---

<sub>Pictured: <a href="https://homotopytypetheory.org/book/">Homotopy Type Theory</a>, <a href="https://creativecommons.org/licenses/by-sa/3.0/">CC BY-SA 3.0</a>.</sub>
