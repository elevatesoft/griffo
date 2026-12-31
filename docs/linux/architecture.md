# Linux shell and shared reader

One executable, with `src/platform/linux/` target-gated like the existing macOS shell. Keep GTK, GDK, Pango, dialogs, native worker wakeups, filesystem metadata and desktop preferences in the shell. The shared reader passes plain Rust values; no platform trait or portable widget framework.

The baseline connects worker replies through a nonblocking Unix socket watched by GLib. `src/platform/linux/reader/` holds the native PDF canvas, thumbnail and outline widgets, GTK flow text view, find controls, and recovery screens. The application has no executor dependency. PDF requests stay serialized; the shared render planner bounds the full-page raster cache, and thumbnails use a separate 48-entry cache. The flow view consumes a DOCX preview without completing the worker's request; it appends the remaining blocks on the GTK thread in idle batches.

The shared seams described here are the integration target. The shell can build and be tested independently; do not start a Codex reader integration task until the shared reader is included. Do not fork the Mac implementation or create stand-in modules with the same names. Use the actual signatures in the working base rather than assuming the paths below are a public API.

| Area | Shared reader | Linux shell |
|---|---|---|
| PDF layout | `reader::layout::Layout`: logical top-left coordinates, visible ranges, hit tests, source mappings, safe crop, fit and scroll anchoring | GDK viewport/scale and zoom, native rectangles, painting and accessibility |
| Margins | `reader::margins::{Mode, Margins}`; parity sampling, deferred application, and showing the whole page if crops cannot be proved clear | Report visible pages, scroll end and raster pixels, update layout on crop change |
| Worker | `reader::worker::{start, Request, Response, RenderKey}`; one document owner, reply identity and priority | Post replies to GTK main context, retain/upload native raster (memory texture or Cairo), invalidate on document change |
| Flow and find | Flow from `FlowDoc`, shared PDF find and selection, shared flow hit navigation with native offsets | Shape and select with Pango/GTK, supply native text matching/index mapping, draw highlights and publish clipboard |
| Edits and sidebar | `Edits`, queued/in-flight save state, selection/outline/kept-page maps and tab preference | Native dialogs, window placement, focus, hover, thumbnails and native file publication |
| Preferences/motion | Shared settings codec/defaults/preferences, `Theme`, palette, timing and springs | XDG config (`$XDG_CONFIG_HOME/griffo` or `~/.config/griffo`), OS appearance and animation setting, frame clock and reveal composition |
| Errors | Typed `OpenError`/`SaveError`, format names | Recovery actions and app wording; the containing-folder action is labeled “Show in Folder” in the Linux artboards |

The reader's worker order is open, save, required margin measurements, selection/visible raster (hold raster while sidebar moves), editability, visible thumbnails, outline, deferred margins, find. Do not enqueue a second ordinary request while one is pending; flow previews do not complete requests. Main raster identity is original page, pixel width and theme within the open document, not visible slot. Reuse exact, then same-page/same-theme fallback; reject stale responses. Keep the reader's 96 MiB raster cap and 48 separate thumbnails; downscale to fit visible pages before caching next, then previous neighbor.

## PDF safety gates

- Keep PDFKit on Mac. The shared port outline reader owns the Hayro syntax/XRef traversal, guarded for cycles/depth/budget and bounded resolution of local destinations and name trees. The worker returns `Vec<OutlineEntry>` in original page IDs. Malformed documents must still open where possible; unsupported or unresolved destinations are non-navigable.
- Keep deletion/save disabled until both the separate **shared** verifier for rewritten bytes and the Linux native publication path are implemented and tested. The shared verifier reopens the candidate (parse, exact page counts/dimensions, retained raster, remapped bookmarks, annotations/links, labels). Do not use the writer's own traversal as the proof. Unknown or uncheckable cases refuse, not allow. Linux owns publication of approved bytes: preserve source identity, permissions/metadata, and atomic publication; a bare `fs::rename` fallback is not sufficient. Failed saves retain edits and cannot continue a deferred close/reopen. Edits never remove the last page, and keep lists contain ordered original IDs.
- Do not change the Mac save contracts, preferences, text matching, motion or appearance for Linux.
- The core worker already has an outline response variant, but the portable PDF outline source is not included in this checkout. Keep PDF Pages available, use Contents for flow headings, and do not synthesize missing PDF bookmarks.
