# Griffo
A lightweight document viewer for macOS, written in Rust.

Griffo opens DOCX, RTF, TXT, and Markdown in a continuous, selectable column. Flowing documents follow the system appearance and preserve supported formatting, not the original page layout. Griffo does not load remote resources from documents.

## Run on macOS 14 or later

```sh
cargo run -- /path/to/document.pdf
sh scripts/bundle-macos.sh
open -a "$PWD/target/bundle/Griffo.app" /path/to/document.pdf
```

Griffo never changes the PDFs it opens. Open a PDF with Command–O, through Finder, or by dropping it on the window. Use Command–Plus, Command–Minus, and Command–0 to zoom, and Command–C to copy selected text. Scanned pages without a text layer render normally but have no selectable text. Dark appearance adapts PDF paper and ink while preserving ordinary embedded photographs.

The sidebar button (Option–Command–S) shows page thumbnails and the PDF's contents. Command–F finds text, the moon or sun switches between light and dark, and Command–comma opens settings for appearance, accent and select colors.

DOCX, RTF, Markdown, and plain text open read-only in a continuous column. Documents with headings show a Contents sidebar instead of page thumbnails; the sidebar stays out of the way when there are no headings. Find, appearance, and select color work in all four formats.

## Continuous integration

Run `bash scripts/ci.sh` on an Apple silicon Mac in a logged-in desktop session with Xcode Command Line Tools, Python 3, and Rust (the version in [`rust-toolchain.toml`](rust-toolchain.toml)). The optional `policy`, `checks`, and `bundle` arguments reproduce individual CI steps.

GitHub Actions checks formatting, the lockfile, and dependency policy on Linux before requesting an Apple silicon runner for Clippy (`-D warnings`), all Cargo tests, and a packaged release smoke test. The smoke test requires AppKit to draw the fixture and the process to remain alive; it reports draw time without enforcing a launch-speed target. [`ci/budgets.env`](ci/budgets.env) caps the stripped arm64 executable and the unique external crates in the macOS normal/build graph. **CI summary** passes only if every job succeeds.

The audit uses the vendored Hayro crate’s licensed manifest and matches advisories against its upstream crates.io identity and locked version.
