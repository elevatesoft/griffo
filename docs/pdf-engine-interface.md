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

## Screen-only blank margins

`FixedPdf::content_bounds(index) -> Option<PageContentBounds>` estimates the
visible content envelope in the same top-left, cropped, rotated page points
as search results. `top_bottom` and `all_sides` are `PageRect`s from the same
pass. `top_bottom` keeps `x = 0` and the original page width. The reader
uses the `visible` extent before safety padding to place the whitespace
caps and sample left and right margins separately on original odd and
even pages. It then verifies the resulting crop against the displayed bitmap.
Original is the default and never calls this method.

The pass includes paint geometry even when ink is faint or glyph text is
unavailable, along with annotation and widget rectangles. It ignores a
plain opaque full-page white fill. Artwork within four PDF points of an
edge and uncertain geometry keep the entire page. Geometrically empty
pages are identified by `blank`; their rectangle is the entire page so
callers can choose a safe placeholder. An invalid index returns `None`.

Before displaying a crop, call
`Page::crop_is_clear(proposed, (width, height), rgba, theme)` with
the actual raster being displayed. Hinting, antialiasing and hairlines
depend on the raster size. If any pixel outside the proposed crop differs
from the renderer's paper color, including a partially cut pixel, the
guard refuses the crop and the reader shows the entire page. Recheck
after changing the raster size or appearance.

Open and render do not compute bounds. The opt-in reader queues one page
at a time off the main thread, prioritizing visible pages and discarding
results for an old document. Defer geometry changes during live scrolling;
preserve the current page and source point when applying a
batch of new geometry, and defer changes to visible pages during a scroll
gesture. Bounds do not modify source page geometry, render, text, printing,
copying or saving.
