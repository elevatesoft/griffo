# Griffo
A lightweight document viewer for macOS, written in Rust.

## Run on macOS 14 or later

```sh
cargo run -- /path/to/document.pdf
sh scripts/bundle-macos.sh
open -a "$PWD/target/bundle/Griffo.app" /path/to/document.pdf
```

Griffo changes a PDF only when you delete pages and save. Open a PDF with Command–O, through Finder, or by dropping it on the window. Use Command–Plus, Command–Minus, and Command–0 to zoom, and Command–C to copy selected text. Scanned pages without a text layer render normally but have no selectable text. Dark appearance adapts PDF paper and ink while preserving ordinary embedded photographs.

The sidebar button (Option–Command–S) shows page thumbnails and the PDF's contents. Select pages and press Delete to remove them, then Command–S to save the open file or Shift–Command–S to save a copy. Signed and password-protected PDFs and some interactive forms can't be saved this way; Griffo says why and leaves the file alone. Command–F finds text, the moon or sun switches between light and dark, and Command–comma opens settings for appearance, accent and select colors.
