# Linux implementation sequence

Use an x86_64 Ubuntu 24.04 Codex Cloud environment; select branch `griffo/linux-handoff` and set Custom Setup to `bash docs/linux/setup-codex.sh`. Setup needs network for Ubuntu, pinned Rust and the locked registry graph. Agent steps are offline. If an environment cache predates a changed lockfile, re-run that setup as the maintenance script or reset the cache. Setup and agent phases must share the same persistent home and Cargo cache. Do not use `cargo update`, optional network fetches or new crates in the offline phase. If a dependency genuinely changes, update the lock in an authorized network-enabled setup and re-prove the offline checks. No Linux desktop or external design tool access is needed for the steps below.

The app-only branch is `griffo/linux`. The handoff branch contains the same shell plus development references; **never merge it into `griffo/linux` or `main`**. Keep deliverable source changes separate from handoff-only files and test captures.

## 1. Establish the baseline

```bash
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
export CARGO_NET_OFFLINE=true
target=x86_64-unknown-linux-gnu
cargo fetch --locked --target "$target"
cargo fmt --all -- --check
cargo check --locked --target "$target"
cargo test --locked --target "$target"
```

Keep the pin in `rust-toolchain.toml`. Use `route.md` and count the actual locked graph. The baseline reads PDFs via the shared worker/layout and DOCX, RTF, Markdown and text via the native GTK text view. It wires scroll, Pages and flow Contents, find, copy, screen-only margins, and open/recovery. It was cross-type-checked on macOS without GTK library probing; native linking, Linux unit test execution, desktop behavior and visual fidelity are not yet verified. Save, page deletion, print and zoom are disabled. PDF Contents stays empty until the shared outline implementation is separately integrated. Treat GTK input, display behavior, mixed-style flow layout and page-shape fidelity as unverified. Record baseline shared-module warnings separately from warnings in new code. The repository's `scripts/ci.sh` contains Mac-only app checks and is not the Linux test runner.

## 2. Native shell, input and headless smoke

Verify the GTK shell, document canvas and title-strip states. Check desktop button order, keyboard focus/shortcuts, native close/drag/resize and server-decoration negotiation (`GTK_CSD=0` explicitly uses the no-buttons layout). Expose UI controls as actual accessible widgets/actions. Build and stage the debug binary and installation data without a system install:

```bash
cargo build --locked --target "$target"
stage="$(mktemp -d)"
bin="$stage/bin/griffo"
install -Dm755 "target/$target/debug/griffo" "$bin"
python3 scripts/prepare-linux-bundle.py "$stage"
test -s "$stage/share/griffo/licenses/index.tsv"
test -s "$stage/share/applications/com.elevatesoft.Griffo.desktop"
```

Run X11 under Xvfb:

```bash
xvfb-run -a -s '-screen 0 2200x2100x24' dbus-run-session -- bash -eu -c '
    GDK_BACKEND=x11 GSK_RENDERER=cairo "$1" & app=$!
    trap '\''kill "$app" 2>/dev/null || :; wait "$app" 2>/dev/null || :'\'' EXIT
    id="$(timeout 12s xdotool search --sync --onlyvisible --pid "$app" --name "^Griffo$" | head -n 1)"
    test -n "$id"
    xwininfo -id "$id"
' _ "$bin"
```

Exercise native Wayland using Weston (Ubuntu 24.04):

```bash
dbus-run-session -- bash -eu -c '
    runtime="$(mktemp -d)"
    export XDG_RUNTIME_DIR="$runtime" WAYLAND_DISPLAY=wayland-griffo
    chmod 700 "$runtime"
    weston --backend=headless-backend.so --use-pixman --shell=kiosk-shell.so \
        --socket="$WAYLAND_DISPLAY" --width=2200 --height=2100 --idle-time=0 \
        --log="$runtime/weston.log" & compositor=$!
    trap '\''kill "$compositor" 2>/dev/null || :; wait "$compositor" 2>/dev/null || :; rm -rf "$runtime"'\'' EXIT
    for _ in {1..100}; do
        test ! -S "$runtime/$WAYLAND_DISPLAY" || break
        kill -0 "$compositor" 2>/dev/null || { tail -30 "$runtime/weston.log"; exit 1; }
        sleep .05
    done
    test -S "$runtime/$WAYLAND_DISPLAY"
    unset DISPLAY
    status=0
    WAYLAND_DEBUG=client GDK_BACKEND=wayland GSK_RENDERER=cairo \
        timeout 8s "$1" 2>"$runtime/client.log" || status=$?
    test "$status" -eq 124 || { tail -30 "$runtime/client.log"; exit 1; }
    grep -m1 -E "xdg_toplevel[#@][0-9]+[.]set_title\\(\"Griffo\"\\)" "$runtime/client.log"
    grep -m1 -E "wl_surface[#@][0-9]+[.]attach\\(wl_buffer[#@]" "$runtime/client.log"
' _ "$bin"
```

Kiosk Weston is a protocol/map/render smoke, not a window placement reference. An Xvfb server without a real window manager likewise cannot prove decorations or desktop integration. If Weston is unavailable, report the actual startup error and keep the X11 smoke; never run under XWayland and label that native Wayland. Unit-test the app's decoration and placement policy with mocked work areas/desktop settings. Add a deterministic check that visible controls have names, roles, focus and actions; test real AT-SPI separately.

Use the staged binary for About captures too. For an unstaged binary, set `GRIFFO_LINUX_LICENSES_DIR` to `$stage/share/griffo/licenses`. Compare the notice manifest with the locked **Linux** normal runtime dependency graph, not the Mac sample text or build-only proc macros. The SVG loader is supplied by the system `librsvg2-common` package. With a temporary `XDG_CONFIG_HOME`, change the accent, custom color and interface font, relaunch and verify that they persisted. Traverse Preferences → About → Licenses and back by keyboard; check that expanding one notice closes the previous one, and that the notice body can be selected.

## 3. Verify the reader and file flows

Use `architecture.md`. Keep native text shaping/selection, read-only drawing, GTK main-thread wakeups and file dialogs in the shell. Generate the original, redistributable fixtures and isolate the preferences used for the checks:

```bash
test_home="$(mktemp -d)"
export XDG_CONFIG_HOME="$test_home/config"
mkdir -p "$XDG_CONFIG_HOME"
fixtures="$test_home/fixtures"
python3 docs/linux/make-fixtures.py "$fixtures"
```

1. Open `pages.pdf` by command-line or Open With, then try the native chooser and file drop. Scroll via wheel/touchpad, keyboard and scrollbar. Verify three pages, position, one-pixel separators, rounded geometry and a stable first visible source line on resize.
2. Exercise Pages thumbnail jumps and the flow Contents rows. Verify text does not jump when a window opens/closes the sidebar. The current GTK request grows the window when allowed; leftward X11 placement, tiling, actual animated resize, and the approved final sidebar geometry still need native work and proof.
3. In `pages.pdf`, find `needle`: three hits total, wrap in both directions, no stale result when changing the query, and clear highlighting on Escape. Repeat in the flowing documents; use the field, Return, Shift+Return and Ctrl+G.
4. Select and copy text in both directions within a PDF page, then copy a multiline selection from flow using the native clipboard. Open another file before an outstanding search completes and verify no selection, marker or raster survives the switch.
5. Switch all three PDF margin modes without moving the top visible source line. Check full-page fallback for content that touches the edge, and that the layout, search and selection still agree on trimmed pages. Thumbnails and flow text must not change with PDF margin preferences.
6. Open `sample.docx`, `sample.rtf`, `sample.md` and `sample.txt`, plus `truncated.pdf` and `unsupported.odp`. Verify first paint, native text flow, copy, the correct error screen, and recovery via Show in Folder or the associated app. Replace the damaged file with a complete PDF and check the file-monitor retry. Use a synthetic password-protected PDF separately if available. The GTK chooser fallback is not proof of a working GNOME/KDE portal. Save and page deletion stay off.

## 4. Theme containment and pixel checks

Run the existing Cairo regression with `cargo test --locked --target "$target" platform::linux::reveal` before changing the animation. Then exercise the GTK compositor as well: feed opaque contrasting old/new fills into the **same composition path used for the window**. For each of 1, 1.25 and 2 device scales, include GNOME/KDE heights and odd widths and heights (e.g. 681 × 927, 921 × 927). Sample progress at start, several fractions, just before first edge/corner crossings and before completion. Check every perimeter device pixel whose whole pixel square is outside the reached radius: it must match the old frame exactly. Permit antialiasing only in the circle boundary band; verify the inside reaches the new palette too. Exercise sidebar open/closed, both theme directions, resize or output-scale changes, rapid reversal, reduced motion, and the full-width divider. This is a pixel regression, not just a test of radius math.

For the intermediate frames run `python3 scripts/check-linux-reveal.py old.png new.png frame.png CX CY RADIUS` with center and radius in **physical** pixels, recorded from that frame. It checks whole pixels on both sides of the boundary, including the perimeter, and rejects a vacuous fixture. Hash or compare complete images separately at the settled endpoints and under Reduce Motion.

Use an app-owned test render entry for content PNGs: fixed viewport, document/scroll offset, clock, desktop flavor, button layout, focus and theme. Drive real widgets through their allocated size and GTK/GSK drawing; capture app content separately from WM shadows. Render at 1x and 2x (Xvfb or render-only), and at real 1.25x surface scale if a compositor can provide it; otherwise render the same scene at an explicit 1.25x device transform in the test harness and mark real fractional output pending. Scaling a captured 1x screenshot to 1.25x or changing font DPI is not equivalent. Record the reported surface scale and pixel dimensions with each capture.

For each state in `artboards/README.md`, map the source from its 2x grid to the target device pixels for side-by-side/diff. Convert the tagged Display P3 reference and the native capture to a common color space before comparing color values. Use a nearest-neighbor transform on masks or independently rasterized shape coordinates when measuring thin rules; resample reference imagery with Lanczos for the preview, not as the proof of a one-pixel stroke. For same-size crops:

```bash
compare -metric AE reference.png captured.png diff.png
```

ImageMagick reports nonidentical pixels as status 1; do not suppress or treat this alone as a failure or pass. Assert layout geometry, stroke widths, rounding, alignment, palette, no text overlap/clipping, and zero early-theme edge pixels. Mask only the synthetic document body or changed type raster pixels where necessary; compare the body boundary/anchors separately. Review wide-title, left-side buttons, no-buttons, dialog and sidebar cases separately (some are crops in `title-strip-*.png`). Keep full-size captures/diff overlays, a table of measured deltas and any masks. Do not move an approved element to fit a fallback font or silently accept a layout delta.

## 5. Check the budgets and hand off

```bash
cargo fmt --all -- --check
cargo test --locked --target "$target"
cargo clippy --locked --target "$target" --all-targets --all-features
cargo build --release --locked --target "$target"
source ci/budgets.env
count="$(cargo tree --color never --locked --all-features --target "$target" -e normal,build --prefix none --format '{p}' |
    tail -n +2 | sed 's/ (\*)$//' | LC_ALL=C sort -u | wc -l)"
elf="target/$target/release/griffo"
bytes="$(stat -c %s "$elf")"
printf '%s / %s crates; %s / %s bytes\n' "$count" "$MAX_EXTERNAL_CRATES" "$bytes" "$MAX_BINARY_BYTES"
test "$count" -le "$MAX_EXTERNAL_CRATES"
test "$bytes" -le "$MAX_BINARY_BYTES"
file "$elf"
ldd "$elf"
git rev-parse HEAD
```

Investigate new warnings, missing libraries, and budget failures rather than marking them checked. Handoff: exact git head, test arguments and failures, bytes, crate delta/reasons, screenshot findings, unresolved gates. No CI activation, merging, publishing, tags or uploads.

## What needs a real desktop

- Open GNOME and KDE Plasma windows on each available real Wayland and X11 session. Verify button order/side (including left), decorations/drag, resize, work areas, tiling/maximize, and that X11 grows left while Wayland grows right as drawn.
- At 100%, 125% and 200%, move between outputs and switch both directions with and without the sidebar. No white/dark edge flash, divider gap, stale clip or sidebar jump. Check desktop and app Reduce Motion independently. Check desktop fonts, IME/composition and long filenames.
- Test native open/save/overwrite/print prompts and cancel/parent focus with GNOME and KDE portal backends, including a file chosen through the portal. Verify “Show in Folder”, drag-and-drop and default-file launching.
- Use keyboard-only and Orca/AT-SPI to traverse document, title, sidebar, find, selection, commands, Preferences and confirmations. Check dismissal/focus return and system high contrast. Record the desktop/version/session, real effective scale and what remains unverified.
