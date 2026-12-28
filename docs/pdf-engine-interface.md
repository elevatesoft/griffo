# PDF engine interface

AppKit keeps the ordered list of visible pages and undo history. PDF worker
requests always use **zero-based indices in the opened source**, not the
renumbered indices in that list. Use the `Page.index` returned by `Opened`;
`Render` and `Text` keep their current signatures. This interface is read-only.

The worker adds these request/response pairs:

| Request | Response |
| --- | --- |
| `Outline(u64)` | `Outline(u64, Vec<OutlineEntry>)` |
| `SearchPage(u64, usize, String)` | `SearchPage(u64, usize, Vec<SearchHit>)` |

The worker echoes the request token (`u64`). Invalidate outstanding tokens
when the document or find query changes. Request search one page at a time to
leave room in the queue for renders. To cancel, invalidate the token and stop
scheduling pages; the one in-flight page may finish and should be discarded.
No matches (including a blank query or a page without a text layer) returns an empty vector. Search is case-insensitive
and treats runs of whitespace as a single space.
This uses the PDF’s text layer, not OCR.

`OutlineEntry` contains `title: String`, `page: Option<usize>`, and
`depth: usize` (zero at the root). Entries are in reading order. An entry can
be a heading without a local click destination; hide a destination that is
not present in the visible page list.

`SearchHit` contains `rects: Vec<PageRect>`; each `PageRect` has `x`, `y`,
`width`, and `height`, all `f64`, in top-left, cropped and rotated page points
(the same coordinates as `Glyph`). One hit may have several rectangles.

For PDF page appearance, call the existing `Render` with `Theme::Dark` or
`Theme::Light`. No search, selection or page geometry changes with theme.
Dark mode maps vector and text paint before compositing, leaves regular
embedded images unchanged, and recognizes opaque grayscale scans by their
near-full-page coverage. A full-page grayscale photograph can be
indistinguishable from a scan to this heuristic.
