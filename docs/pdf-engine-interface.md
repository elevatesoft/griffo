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

`SaveCopy` takes the destination and the indices **to keep**, in source
order. The list must be nonempty, strictly increasing and in range. The
destination must not exist; this includes the original document. The save
operation does not change the open engine document. `SaveError` implements
`Display`; present it without discarding the pending edits on failure.
`SaveInPlace` takes the same kept indices and replaces only the opened file.
It rejects a changed source with `SaveError::SourceChanged`. On failure the
worker continues using the open document; keep the pending edits and undo
history. After success reopen the path to pick up the new source indices.
Encrypted PDFs, signatures, embedded files, XFA, truncated files, and
documents with a known render failure cannot be saved this way. Linearized
and incrementally updated sources are eligible. Both save commands refuse a
rewrite if retained pages, bookmarks, links, or form values change during
readback. This is page deletion, not secure redaction of content also found
on retained pages.

For PDF page appearance, call the existing `Render` with `Theme::Dark` or
`Theme::Light`. No search, selection or page geometry changes with theme.
Dark mode maps vector and text paint before compositing, leaves regular
embedded images unchanged, and recognizes opaque grayscale scans by their
near-full-page coverage. A full-page grayscale photograph can be
indistinguishable from a scan to this heuristic.
