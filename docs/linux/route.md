# Linux: GTK 4 with narrow system bindings

Build one Rust executable. Use the installed GTK 4.14+ libraries through the generated `*-sys` bindings (not `gtk4` or `glib` wrappers). Ubuntu 24.04 is the first build baseline. Use GTK/GDK on X11 and Wayland, Pango for shaped text and font fallback, and native widgets for input, scrolling, focus, AT-SPI semantics and dialogs. Draw the document and the parts of the chrome that have exact measurements; do not flatten the entire app into a widget without roles, names, selection or actions. Keep raw pointers, callback signatures, reference ownership and GTK's main-thread rules inside `src/platform/linux/`. Do not vendor GTK, add libadwaita, or ship a second window toolkit.

| Linux dependency graph | External Rust crates | Change from base |
|---|---:|---:|
| Common app, no Linux UI | 80 | — |
| GTK: `gtk4-sys` 0.10.3, GTK 4.14 APIs | **102** | **+22** |
| Same plus the safe `glib` 0.21.5 wrapper | 114 | +34 |
| Safe GTK: `gtk4` 0.10.3, GTK 4.14 APIs | 126 | +46 |
| `winit` 0.30.12, X11 + Wayland, window only | 132 | +52 |
| `winit` + `softbuffer` 0.4.8 + Pango/Cairo sys, still no a11y or dialogs | 149 | +69 |
| Raw protocol floor: Wayland + X11 + Pango/Cairo sys, still no ready-made input/UI/accessibility/dialogs | 110 | +30 |

Measured from base `de233543041945d5d6128b0d78128850d2244ef3`. For each candidate, copy the same base manifest, lock and vendored sources into a scratch directory, add only that candidate as Linux target dependencies, resolve once, and compare the Linux `normal,build` trees with the resulting lockfiles. Count unique package identities (including versions and vendored crates; excluding the app), not lockfile rows or duplicate edges. The versions and feature sets of the probes were:

- GTK: `=0.10.3`, `v4_14`, no default features on the high-level crate. The safe `glib` probe used `=0.21.5`, defaults off. Direct use of already-resolved `gio-sys`, `gobject-sys`, `glib-sys`, `gdk4-sys`, `pango-sys`, `gsk4-sys` and `cairo-sys-rs` adds no other packages. The shell uses them for application/file actions, signal/object ownership, callbacks/variants, scale and clock, text, scene snapshots, and the reveal clip.
- Winit: `=0.30.12`, defaults off, `rwh_06`, `x11`, `wayland`, `wayland-dlopen`. Text/render probe: `softbuffer =0.4.8`, defaults off, `x11`, `wayland`; `pango-sys =0.21.5`, `cairo-sys-rs =0.21.5`. This still needs IME, focus and text controls, an AT-SPI or AccessKit adapter, and native file dialogs or a portal client.
- Raw floor: `wayland-client =0.31.11`; `wayland-protocols =0.32.9` with `client`, `staging`, `unstable`; `x11rb =0.13.2`; same Pango/Cairo sys crates. This measures the listed Rust packages, not an implemented alternative. Handwritten raw ABIs could count fewer Rust crates but transfer window, input, accessibility, clipboard and portal maintenance into Griffo.

```bash
cargo tree --color never --offline --locked --target x86_64-unknown-linux-gnu \
    --all-features -e normal,build --prefix none --format '{p}' |
    tail -n +2 | sed 's/ (\*)$//' | LC_ALL=C sort -u | wc -l
```

The selected GTK graph adds generated bindings, shared C types and system-library discovery, not another Rust renderer or async runtime. Use `GtkFileDialog` (async, parented); it can use the desktop file chooser through the portal when desktop policy and a backend support it, and GTK supplies the non-portal path. Use `GtkPrintDialog` for printing. Verify KDE and GNOME separately rather than promising KDE-native appearance in every environment.

The Linux shell is still at 102 crates with the shared reader wired, eight below `ci/budgets.env`; remeasure on the final head. The 8 MiB cap applies to the stripped ELF, not the installed system libraries. Measure the native release and list `ldd` dependencies; neither the Linux ELF size nor the Windows binary size can be inferred from the Linux cross-type-check.
