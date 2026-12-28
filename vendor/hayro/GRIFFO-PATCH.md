# Hayro renderer pin

This is the `hayro` renderer crate from crates.io, version `0.10.0` (archive
SHA-256 `6bedb47ffdb2c83fcd15defb207cec51560fdc3bb00a69b971d367bb0756a4c5`).
The manifest, licenses, examples, and renderer source are retained. Hayro's
parser, interpreter, font and image dependencies still come from the registry.

Griffo's only change here is an optional sRGB paint transform. Solids,
gradient stops, glyph paint, and stencil ink pass through the hook before
compositing. Soft masks and ordinary photos do not. An opaque grayscale
raster covering the page inset is treated as a scan; the heuristic cannot
distinguish a full-page monochrome photo from a scan.

When updating Hayro, unpack a verified upstream crate and compare this
directory against the original archive. Reapply the small renderer patch
or remove it if an upstream equivalent exists, and rerun the PDF engine's
dark/scan/alpha tests and first-visible-page benchmark. Do not carry forward
an unreviewed mix of upstream renderers and interpreter versions.
