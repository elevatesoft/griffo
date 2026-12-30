<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/icon-dark.svg">
    <img src="docs/images/icon-light.svg" width="128" height="128" alt="Griffo app icon, a wing">
  </picture>
</p>

<h1 align="center">Griffo</h1>

<p align="center">
  PDF, Word, RTF, Markdown and plain text, in one 6 MB Mac app.<br>
  Nothing to sign in to. Nothing leaves your Mac.
</p>

<p align="center">
  <a href="#get-griffo"><img src="https://img.shields.io/badge/macOS-14%2B-1f242e?logo=apple&amp;logoColor=white" alt="macOS 14 or later"></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Felevatesoft%2Fgriffo%2Fmain%2Frust-toolchain.toml&amp;query=%24.toolchain.channel&amp;label=Rust&amp;logo=rust&amp;logoColor=white&amp;color=d25d47" alt="Rust version"></a>
  <a href="https://github.com/elevatesoft/griffo/actions/workflows/ci.yml?query=branch%3Amain"><img src="https://github.com/elevatesoft/griffo/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
</p>

<p align="center">
  <a href="#what-it-does">What it does</a> ·
  <a href="#get-griffo">Get Griffo</a> ·
  <a href="#completely-local">Privacy</a> ·
  <a href="#under-the-hood">Under the hood</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/griffo-dark.webp">
    <img src="docs/images/griffo-light.webp" width="720" alt="A Griffo window showing a chapter of a book, with page thumbnails in the sidebar.">
  </picture>
</p>

A PDF opens in one app, a Word file in another, and a Markdown file often lands in a code editor. Griffo opens them all in the same quiet window, with a sidebar you can close, a switch for dark mode and no toolbar. It's free, with no account, ads or subscription.

## What it does

### Read

- **PDFs keep their pages.** The original layout stays as it is, in one long scroll. Pinch to zoom, and type the password if the file has one.
- **Word files fit the window.** Text, tables, images and footnotes run in one continuous column, with no page breaks in the way.
- **Markdown loses its symbols.** Headings, lists, quotes, code and links appear formatted.
- **Dark mode reaches the paper.** Griffo darkens the page itself, not only the frame around it, and usually leaves photos alone.

### Find your place

- **Pages and contents.** Flip through thumbnails of a PDF, or jump to a heading when the document has them.
- **Search as you type.** Every match is marked, and the top of the window counts them.
- **Copy.** Select the text you need and paste it anywhere.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/griffo-word-dark.webp">
    <img src="docs/images/griffo-word-light.webp" width="49%" alt="A Word document in Griffo as one continuous column, with its headings listed in the sidebar.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/griffo-find-dark.webp">
    <img src="docs/images/griffo-find-light.webp" width="49%" alt="A search in a PDF, with matches in yellow and the current match in blue.">
  </picture>
</p>

### Make it yours

- **Colors.** Pick the accent and the highlight, or type any hex code. Griffo adjusts a color that would be hard to read.
- **Font.** Set Griffo's own text in a font from your Mac. Your documents keep theirs.

## Completely local

Griffo has no analytics and no update checks, and it contains no code for sending your documents anywhere. If a document links to an image online, Griffo doesn't fetch it. It keeps your settings, but no list of the files you've opened.

## Get Griffo

Griffo requires a Mac with Apple silicon and macOS 14 Sonoma or later.

Download `Griffo-1.0.0-macos-arm64.zip` from [GitHub Releases](https://github.com/elevatesoft/griffo/releases). Unzip it and move `Griffo.app` to Applications.

### First open

Griffo isn't notarized by Apple, so macOS blocks the first launch of the downloaded app. Only proceed if you downloaded Griffo from the official GitHub release.

1. Try opening Griffo from Applications.
2. In **System Settings > Privacy & Security**, scroll down to **Security** and click **Open Anyway** for Griffo.
3. Click **Open** in the confirmation dialog. After that, you can open Griffo normally.

See [Apple's first-open instructions](https://support.apple.com/en-us/102445) or [build Griffo from source](CONTRIBUTING.md#package-a-macos-build).

To open a document, Control-click it in Finder and choose **Open With > Griffo**, or drag it onto the window.

| Shortcut | Action |
| --- | --- |
| <kbd>⌘O</kbd> | Open a document |
| <kbd>⌘F</kbd> | Find |
| <kbd>⌥⌘S</kbd> | Show or hide the sidebar |
| <kbd>⌘+</kbd> <kbd>⌘−</kbd> <kbd>⌘0</kbd> | Zoom a PDF in, out, or back to fit |
| <kbd>⌘,</kbd> | Settings |

## When something looks off

- **Search finds nothing in a PDF.** It may be a scan, which is a picture of text. Griffo can't read text in pictures.
- **A Word file looks different.** Griffo leaves out page breaks, headers and footers, so it won't match Word page for page.
- **A file won't open.** Older Word files (`.doc`), Pages, EPUB and spreadsheets aren't supported. Export a PDF and open that.

For anything else, [open an issue](https://github.com/elevatesoft/griffo/issues). Issues are public, so leave private documents out.

## Under the hood

Griffo is a native Mac app written in Rust, with no web view. It builds on four open source projects and Apple's own frameworks:

| Part | Handled by |
| --- | --- |
| PDF pages | [hayro](https://github.com/LaurenzV/hayro), as a [lightly patched copy](vendor/hayro/GRIFFO-PATCH.md) |
| Word files | [zip](https://github.com/zip-rs/zip2) and [quick-xml](https://github.com/tafia/quick-xml), with Griffo's own reader on top |
| RTF, Markdown and plain text | Griffo's own readers |
| Window, menus and flowing text | AppKit, through [objc2](https://github.com/madsmtm/objc2) |
| A PDF's contents list, and a check of each PDF you save after deleting pages | PDFKit, used for nothing else |

### Change it

Run the app from source with a document of your own:

```sh
cargo run -- /path/to/document.pdf
```

| To change | Start in |
| --- | --- |
| Paper, ink and highlight colors | [`src/colors.rs`](src/colors.rs) |
| The window, sidebar, menus and settings | [`src/platform/macos.rs`](src/platform/macos.rs) and [`src/platform/macos/`](src/platform/macos) |
| How each format is read | [`src/document/`](src/document) |
| How Word, RTF, Markdown and text are laid out | [`src/view/flow.rs`](src/view/flow.rs) |

[CONTRIBUTING.md](CONTRIBUTING.md) covers the checks to run before a pull request, including the caps on app size and dependencies that keep Griffo small.

## License

Griffo is licensed under the [MIT License](LICENSE). The libraries it uses keep their own licenses.

---

<p align="center"><sub>Pictured: <a href="https://homotopytypetheory.org/book/">Homotopy Type Theory</a>, <a href="https://creativecommons.org/licenses/by-sa/3.0/">CC BY-SA 3.0</a>, and NIST Special Publication 800-53A.</sub></p>
