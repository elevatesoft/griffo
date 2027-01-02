<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/icon-dark.svg">
    <img src="docs/images/icon-light.svg" width="128" height="128" alt="Griffo app icon, a wing">
  </picture>
</p>

<h1 align="center">Griffo</h1>

<p align="center">
  PDF, Word, RTF, Markdown, code, HTML, EPUB, ODT and plain text, in one app under 10 MB for Mac, Windows and Linux.<br>
  Nothing to sign in to. Nothing leaves your computer.
</p>

<p align="center">
  <a href="#get-griffo"><img src="https://img.shields.io/badge/macOS-14%2B-1f242e?logo=apple&amp;logoColor=white" alt="macOS 14 or later"></a>
  <a href="#on-windows"><img src="https://img.shields.io/badge/Windows-11-1f242e" alt="Windows 11"></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Felevatesoft%2Fgriffo%2Fmain%2Frust-toolchain.toml&amp;query=%24.toolchain.channel&amp;label=Rust&amp;logo=rust&amp;logoColor=white&amp;color=d25d47" alt="Rust version"></a>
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
- **HTML, EPUB and ODT read like documents.** Open a local web page, book or OpenDocument text with pictures, tables and links. EPUB uses the book’s Contents when available.
- **Markdown loses its symbols.** Headings, lists, quotes, code and links appear formatted.
- **Markdown shows equations.** Use `$…$` or `\(…\)` in a sentence; use `$$…$$`, `\[…\]`, or a fenced `math` block on its own. Copy and Find use the original formula text. Unsupported expressions stay as source. See [math support](docs/markdown-math.md).
- **Code keeps its shape.** Source and config files open in color, with long lines wrapped and the file's functions and types in the sidebar.
- **Open several files at once.** Select files in Open or drop them on Griffo. Each document gets its own window, so edits stay separate.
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
- **Font.** Set Griffo's own text in a font from your computer. Your documents keep theirs.

## Completely local

Griffo has no analytics and no update checks, and it contains no code for sending your documents anywhere. If a document links to an image online, Griffo doesn't fetch it. It keeps your settings, but no list of the files you've opened.

## Get Griffo

### On a Mac

Griffo requires a Mac with Apple silicon and macOS 14 Sonoma or later.

Download [`Griffo-1.1.0-macos-arm64.zip`](https://github.com/elevatesoft/griffo/releases/download/v1.1.0/Griffo-1.1.0-macos-arm64.zip). Unzip it and move `Griffo.app` to Applications.

#### First open

Griffo isn't notarized by Apple, so macOS blocks the first launch of the downloaded app. Only proceed if you downloaded Griffo from the official GitHub release.

1. Try opening Griffo from Applications.
2. In **System Settings > Privacy & Security**, scroll down to **Security** and click **Open Anyway** for Griffo.
3. Click **Open** in the confirmation dialog. After that, you can open Griffo normally.

See [Apple's first-open instructions](https://support.apple.com/en-us/102445) or [build Griffo from source](CONTRIBUTING.md#package-a-macos-build).

To open a document, Control-click it in Finder and choose **Open With > Griffo**, or drag it onto the window.

### On Windows

Griffo requires 64-bit Windows 11 on an Intel or AMD processor.

1. Download [`Griffo-1.1.0-windows-x64.zip`](https://github.com/elevatesoft/griffo/releases/download/v1.1.0/Griffo-1.1.0-windows-x64.zip) and unzip it.
2. Open `Griffo.exe`. There's nothing to install.
3. If Windows shows **Windows protected your PC**, click **More info**, then **Run anyway**.

The warning appears because Griffo isn't code-signed. Only proceed if you downloaded Griffo from the official GitHub release. You can also [build it from source](CONTRIBUTING.md#package-a-windows-build).

To open a document, drag it onto the window or press <kbd>Ctrl+O</kbd>. To add Griffo to Explorer’s **Open with** list without changing the default app, run this command from the extracted folder:

```powershell
powershell -ExecutionPolicy Bypass -File .\Register-OpenWith.ps1
```

### On Linux

Griffo requires a 64-bit Intel or AMD processor, glibc 2.35 or newer, and GTK 4.14 or newer.

1. Download [`Griffo-1.1.0-linux-x86_64.tar.gz`](https://github.com/elevatesoft/griffo/releases/download/v1.1.0/Griffo-1.1.0-linux-x86_64.tar.gz) and extract it.
2. Run `bin/griffo` from the extracted directory. To add Griffo to your desktop menu and Open With list, follow the instructions in `README.txt` inside the download.

Griffo ran on Ubuntu 24.04, 26.04 and 26.10 in virtual sessions. It hasn't been tried on a real desktop with a graphics card. You can also [build it from source](CONTRIBUTING.md#build-and-package-on-linux).

### Shortcuts

| Mac | Windows | Linux | Action |
| --- | --- | --- | --- |
| <kbd>⌘O</kbd> | <kbd>Ctrl+O</kbd> | <kbd>Ctrl+O</kbd> | Open a document |
| <kbd>⌘F</kbd> | <kbd>Ctrl+F</kbd> | <kbd>Ctrl+F</kbd> | Find |
| <kbd>⌥⌘S</kbd> | <kbd>Ctrl+B</kbd> | <kbd>Ctrl+1</kbd> | Show or hide the sidebar |
| <kbd>⌘+</kbd> <kbd>⌘−</kbd> <kbd>⌘0</kbd> | <kbd>Ctrl++</kbd> <kbd>Ctrl+−</kbd> <kbd>Ctrl+0</kbd> | <kbd>Ctrl++</kbd> <kbd>Ctrl+−</kbd> <kbd>Ctrl+0</kbd> | Zoom a PDF in, out, or back to fit |
| <kbd>⌘,</kbd> | <kbd>Ctrl+,</kbd> | <kbd>Ctrl+,</kbd> | Settings |

## When something looks off

- **Search finds nothing in a PDF.** It may be a scan, which is a picture of text. Griffo can't read text in pictures.
- **A Word file looks different.** Griffo leaves out page breaks, headers and footers, so it won't match Word page for page.
- **A file won't open.** Older Word files (`.doc`), Pages and spreadsheets aren't supported. Export a PDF and open that.

For anything else, [open an issue](https://github.com/elevatesoft/griffo/issues). Issues are public, so leave private documents out.

## Under the hood

Griffo is a native app for Mac, Windows and Linux, written in Rust with no web view. It uses these libraries and system frameworks:

| Part | Handled by |
| --- | --- |
| PDF pages | [hayro](https://github.com/LaurenzV/hayro), as a [lightly patched copy](vendor/hayro/GRIFFO-PATCH.md) |
| Word, EPUB and ODT | [zip](https://github.com/zip-rs/zip2) and [quick-xml](https://github.com/tafia/quick-xml), with Griffo's own readers on top |
| HTML, RTF, Markdown, code and plain text | Griffo's own readers, with code set in [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) |
| Window, menus and flowing text on a Mac | AppKit, through [objc2](https://github.com/madsmtm/objc2) |
| Window, menus and flowing text on Windows | Win32, Direct2D and DirectWrite, through [windows-rs](https://github.com/microsoft/windows-rs) |
| Window, menus and flowing text on Linux | [GTK 4](https://www.gtk.org/) and Pango, through the [gtk-rs](https://gtk-rs.org/) system bindings |
| A PDF's contents list, and a check of each PDF you save after deleting pages | PDFKit on a Mac, used for nothing else. Griffo's own code on Windows and Linux |

### Change it

Run the app from source with a document of your own:

```sh
cargo run -- /path/to/document.pdf
```

| To change | Start in |
| --- | --- |
| Paper, ink and highlight colors | [`src/colors.rs`](src/colors.rs) |
| The window, sidebar, menus and settings on a Mac | [`src/platform/macos.rs`](src/platform/macos.rs) and [`src/platform/macos/`](src/platform/macos) |
| The same on Windows | [`src/platform/windows.rs`](src/platform/windows.rs) and [`src/platform/windows/`](src/platform/windows) |
| Which code files open, and their keywords | [`src/document/flow/code/languages.rs`](src/document/flow/code/languages.rs) |
| How each format is read | [`src/document/`](src/document) |
| How flowing documents are laid out | [`src/view/flow.rs`](src/view/flow.rs) on a Mac, [`src/platform/windows/flow.rs`](src/platform/windows/flow.rs) on Windows, [`src/platform/linux/reader/flow.rs`](src/platform/linux/reader/flow.rs) on Linux |

[CONTRIBUTING.md](CONTRIBUTING.md) covers the checks to run before a pull request, including the caps on app size and dependencies that keep Griffo small.

## License

Griffo is licensed under the [MIT License](LICENSE). The libraries it uses keep their own licenses.

---

<p align="center"><sub>Pictured: <a href="https://homotopytypetheory.org/book/">Homotopy Type Theory</a>, <a href="https://creativecommons.org/licenses/by-sa/3.0/">CC BY-SA 3.0</a>, and NIST Special Publication 800-53A.</sub></p>
