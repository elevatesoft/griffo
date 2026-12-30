# Linux artboards

Read `../design.md` first. Filenames are the state map; light/dark pairs are compared separately. Images are test references, not assets embedded in the executable.

- 2x window captures: `pdf`, `docx`, `pointer-moved-pdf`, `pointer-moved-docx`, `find`, `commands`, `kde-plasma-pdf`, `no-window-buttons-pdf`, `empty`, `damaged-file`, `unsupported-file`, `sidebar-pages`, `sidebar-contents`, `sidebar-docx`, `two-pages-deleted`, `preferences`, `preferences-font-list-open`, `preferences-custom-color-open`, and `save-before-closing`. Add `-light.png` or `-dark.png`.
- 2x detail: `title-strip-light.png` and `title-strip-dark.png` cover button orders, unsaved, keyboard focus, no document, long filename and wide font in the same sheet. Crop the matching strip before comparing.
- 1x diagrams: `opening-the-sidebar.png` and `scaling-100-to-200.png` illustrate the policy; not full-window screenshot baselines.

The reference document views use publicly available samples: *Homotopy Type Theory: Univalent Foundations of Mathematics*, The Univalent Foundations Program, [arXiv:1308.0729v1](https://arxiv.org/abs/1308.0729v1), [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/), shown as excerpts with crops, highlighting and dark recoloring; and NIST SP 800-53A Rev. 4, [doi:10.6028/NIST.SP.800-53Ar4](https://doi.org/10.6028/NIST.SP.800-53Ar4), shown as a reflowed excerpt. Keep the HoTT excerpt images under CC BY-SA 3.0. No original documents are included; use synthetic fixtures in tests. Browser/editor reference screenshots and overview contact sheets are intentionally not included.
