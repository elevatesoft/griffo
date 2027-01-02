# Changelog

Changes in each public release of Griffo.

## [1.1.0] - 2027-01-02

On Mac, Windows and Linux:

- Open local HTML, EPUB books and OpenDocument text (`.odt`) alongside PDFs, Word, RTF, Markdown and plain text. Flowing documents can show pictures, tables and links; EPUB books use their own Contents when available.
- Read source and configuration files with syntax colors, wrapped lines and a sidebar for named declarations. Markdown renders inline and display equations; Find and Copy use their original source.
- Open or drop several files at once, with one document per window and independent edits. Large batches ask before opening.
- If closing during a slow PDF save, choose whether to keep waiting or close anyway. A replacement already underway is allowed to finish; a failure is shown rather than silently discarding pending edits.
- Distinguish a non-PDF named `.pdf` from an incomplete PDF. Empty Find closes when focus moves inside the window, without taking focus back.
- On Linux, fit new document windows to the usable area on X11 and Wayland. Wide tables, pictures and formulas no longer force the window wider, and Markdown formulas no longer trigger a GTK layout crash.
- On Linux, load the bundled code font and show the declaration sidebar correctly. Open filenames beginning with a dash after `--`.
- On Windows, show Contents for documents whose headings start below the top level.

## [1.0.4] - 2027-01-02

Linux only. Windows (1.0.3) and Mac (1.0.1) haven't changed.

- First Linux release: opens PDF, Word (`.docx`), RTF, Markdown and plain text, with Find, a sidebar and dark pages.
- Delete PDF pages with Undo, Save and Save As. If a save fails, it leaves the original file alone.
- Requires a 64-bit Intel or AMD processor, glibc 2.35 or newer, and GTK 4.14 or newer. It ran on Ubuntu 24.04, 26.04 and 26.10 in virtual sessions. It hasn't been tried on a real desktop with a graphics card.

## [1.0.3] - 2027-01-01

Windows only. Mac users stay on the version they have.

- Fixed large Word files opening without their first part on Windows. The missing text was also left out of Contents, Find and copying. The files themselves were never changed.

## [1.0.2] - 2027-01-01

Griffo now runs on 64-bit Windows 11 as well as the Mac. Nothing changes for Mac users in this version.

### On Windows
- Opens the same files as the Mac app: PDF, Word (`.docx`), RTF, Markdown and plain text.
- Has the sidebar, Find, dark pages, page margins, colors and interface font from the Mac app.
- Deletes PDF pages with Undo, Save and Save as. If a save fails, the original file stays as it was.
- Follows Windows contrast themes and the Windows setting for animations.
- Can be used from the keyboard and describes its controls to screen readers.
- Needs no installer: unzip it and open `Griffo.exe`.

## [1.0.1] - 2026-12-30

- Fixed a thin strip at the window edge that could switch themes before the reveal reached it.

## [1.0.0] - 2026-12-30

The first release, for Macs with Apple silicon and macOS 14 or later.

### Read
- PDF, Word (`.docx`), RTF, Markdown and plain text files open in the same window.
- The sun and moon switch turns the page itself dark, not only the window.
- Page margins can trim the empty space around a PDF's text without changing the file.

### Find your place
- The sidebar shows PDF pages as thumbnails, or the document's headings.
- Find marks matches as you type and counts them.
- Selected text can be copied into other apps.

### Delete PDF pages
- Pages can be deleted from the sidebar, with Undo until you save.
- Save writes to the same file, and Save As keeps the original when you choose a different file.
- Signed, password-protected and some interactive PDFs are left unchanged.

### Settings
- Appearance, Reduce motion, Page margins, accent and selection colors, and the interface font.
- About shows the version and the licenses of the libraries Griffo uses.

[1.1.0]: https://github.com/elevatesoft/griffo/releases/tag/v1.1.0
[1.0.4]: https://github.com/elevatesoft/griffo/releases/tag/v1.0.4
[1.0.3]: https://github.com/elevatesoft/griffo/releases/tag/v1.0.3
[1.0.2]: https://github.com/elevatesoft/griffo/releases/tag/v1.0.2
[1.0.1]: https://github.com/elevatesoft/griffo/releases/tag/v1.0.1
[1.0.0]: https://github.com/elevatesoft/griffo/releases/tag/v1.0.0
