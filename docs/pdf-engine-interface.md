# PDF engine interface

AppKit keeps the ordered list of visible pages and undo history. PDF worker
requests always use **zero-based indices in the opened source**, not the
renumbered indices in that list. Use the `Page.index` returned by `Opened`;
`Render` and `Text` keep their current signatures. A deletion updates only
the visible list until the user saves a copy.

The worker adds these request/response pairs:

| Request | Response |
| --- | --- |
| `Outline(u64)` | `Outline(u64, Vec<OutlineEntry>)` |
| `SearchPage(u64, usize, String)` | `SearchPage(u64, usize, Vec<SearchHit>)` |
| `CheckEditability(u64)` | `Editability(u64, Result<(), SaveError>)` |
| `SaveCopy(u64, PathBuf, Vec<usize>)` | `SavedCopy(u64, Result<(), SaveError>)` |
| `SaveInPlace(u64, Vec<usize>)` | `SavedInPlace(u64, Result<(), SaveError>)` |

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

For a freshly opened document, schedule `CheckEditability` on the PDF
worker **after** the initial visible-page render, ahead of thumbnails or
outline work. Use the document token, ignore stale replies, and keep deletion
disabled until a result arrives. `Editability` reports early reasons such as
one page, encryption, signatures, and XFA. The check reads document metadata
and form fields; it does not render pages or validate a save candidate. `Ok`
is not a guarantee that a particular edit will save.

`SaveCopy` takes the destination and the indices **to keep**, in source
order. The list must be nonempty, strictly increasing and in range. The
destination must not exist; this includes the original document. The save
operation does not change the open engine document. `SaveError` implements
`Display`; present it without discarding the pending edits on failure.
The new file keeps the original's ordinary POSIX mode bits. It does not copy
ownership, ACLs, extended attributes, or special mode bits.
`SaveInPlace` takes the same kept indices and replaces only the opened file.
It rejects a changed source with `SaveError::SourceChanged`. Tags, extended
attributes, and permissions changed after opening do not count as a changed
source; the saved file keeps them. On failure the worker continues using the open document; keep the pending edits and undo
history. After success reopen the path to pick up the new source indices.
Signed, encrypted, XFA, and unreliably parsed files are refused. Linearized
and incrementally updated sources are eligible. The writer preserves the
original stream payloads, prunes references to deleted pages, and writes a
fresh cross-reference and object streams in one revision. PDFKit is used for
readback only. Both save commands refuse the candidate on a readback
mismatch (retained renders, outlines, links, labels, or widget values) or
when it exceeds the original size by more than the greater of 4 KiB or 1%.
This is page deletion, not secure redaction of content also found on
retained pages or in document metadata.

In-place publication copies file metadata to the validated temporary file and
rechecks the original's identity and bytes before renaming. A non-cooperating
writer can still race the last identity check and rename.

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
