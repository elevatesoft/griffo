# Griffo
A lightweight document viewer for macOS, written in Rust.

## Run on macOS 14 or later

```sh
cargo run -- /path/to/document.pdf
sh scripts/bundle-macos.sh
open -a "$PWD/target/bundle/Griffo.app" /path/to/document.pdf
```

Griffo opens PDFs without modifying the original. Open a PDF with Command–O, through Finder, or by dropping it on the window. Use Command–Plus, Command–Minus, and Command–0 to zoom, and Command–C to copy selected text. Scanned pages without a text layer render normally but have no selectable text. Dark appearance adapts PDF paper and ink while preserving ordinary embedded photographs.
