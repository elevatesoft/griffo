# Contributing to Griffo

Report problems in [Issues](https://github.com/elevatesoft/griffo/issues). Include your Mac, Windows or Linux version, the Griffo version, what you did and what happened. On Linux, also name your distribution and desktop, such as GNOME or KDE Plasma. Issues are public, so don't attach private documents.

Contributions are licensed under the same [MIT License](LICENSE) as Griffo.

## Checks

Run the checks before you open a pull request:

```sh
bash scripts/ci.sh
```

They need an Apple silicon Mac in a logged-in desktop session, with the Xcode Command Line Tools, Python 3 and Rust (the version in [`rust-toolchain.toml`](rust-toolchain.toml)). Each step also runs on its own by name:

- `policy` checks formatting, the lockfile and dependency policy.
- `checks` runs Clippy (`-D warnings`) and all Cargo tests.
- `bundle` builds the release app and runs a smoke test. AppKit must draw the test PDF and the app must stay open. Draw time is reported, not limited.

[`.github/workflows/ci.yml`](.github/workflows/ci.yml) runs the same steps on GitHub Actions when the workflow is enabled. It runs `policy` on Linux before it asks for an Apple silicon runner, and **CI summary** passes only if every job succeeds.

## Staying small

[`ci/budgets.env`](ci/budgets.env) caps the release executable at 10,485,760 bytes (10 MiB) on Mac, Windows and Linux. Keep each target’s normal and build graph within 110 external crates; `scripts/ci.sh policy` checks the macOS graph. Report what each feature adds; the size limit is a ceiling, not a target.

## Hayro

Griffo carries a lightly patched copy of the hayro PDF renderer. [`GRIFFO-PATCH.md`](vendor/hayro/GRIFFO-PATCH.md) says what changed and how to update it. The dependency audit uses the vendored crate's licensed manifest and matches advisories against its upstream crates.io identity and locked version.

## Build the Windows shell

Use an x64 Windows 11 machine with MSVC C++ build tools, the Windows SDK,
Python 3 (`py -3`), and the Rust version in `rust-toolchain.toml`. From an x64
developer shell with Cargo on `PATH`:

```powershell
.\scripts\build-windows.ps1
cargo test --locked --target x86_64-pc-windows-msvc
```

The build embeds the icon and notices from the locked Windows runtime graph.
It uses the size-optimized `windows-release` profile and enforces a 10 MiB
executable limit. The executable is at
`target\x86_64-pc-windows-msvc\windows-release\griffo.exe`. On Windows,
Griffo opens every supported format, deletes PDF pages and saves the result.
There is no Print command.

To check the Windows code from a Mac, add the Rust target and set
`RC=/usr/bin/true`. This skips the icon and manifest, so it can’t replace a
build on Windows:

```sh
rustup target add x86_64-pc-windows-msvc
RC=/usr/bin/true cargo check --locked --target x86_64-pc-windows-msvc --all-targets
```

## Package a Windows build

Set the version as described for macOS below, then run:

```powershell
.\scripts\release-windows.ps1
```

It runs `build-windows.ps1`, checks that the version in the file properties
matches `Cargo.toml`, and writes `Griffo-<version>-windows-x64.zip` under
`target\dist` with `Griffo.exe`, `Register-OpenWith.ps1` and the license. The
registration script adds Griffo to the current user’s Explorer **Open with**
list without changing file defaults. The release script prints the ZIP’s size,
SHA-256 checksum and path. The other notices are in the app, under **About >
Licenses**. The app isn’t signed, and the script doesn’t publish anything.

## Build and package on Linux

Use a 64-bit Intel or AMD Linux system with a C compiler, `pkg-config`,
Python 3, GTK 4.14 or newer development files, and the Rust version in
[`rust-toolchain.toml`](rust-toolchain.toml). On Ubuntu 24.04, install the
system build tools with:

```sh
sudo apt install build-essential pkg-config python3 libgtk-4-dev libfontconfig1-dev
```

From the repository root, run:

```sh
cargo test --locked --target x86_64-unknown-linux-gnu
bash scripts/package-linux.sh
```

The package script uses the size-optimized `linux-release` profile, rejects
executables over 10 MiB, and writes `target/Griffo-<version>-linux-x86_64.tar.gz`
with the executable, desktop entry, icons, licenses and a `README.txt`. Extract
the archive and run `bin/griffo` inside it. The public build needs glibc 2.35
or newer and GTK 4.14 or newer to run.

## Package a macOS build

Set `package.version` in `Cargo.toml` and update Griffo’s entry in `Cargo.lock`.
Use `1.0.0-beta.1`, `1.0.0-beta.2`, … for previews and `1.0.0` for the
final. Increase `package.metadata.griffo.build` before distributing each new
build, including the final. Rebuilds of the same revision keep the same number.

The bundle uses the numeric `1.0.0` in `CFBundleShortVersionString` and the
increasing number in `CFBundleVersion`. The About screen should read
`GriffoDisplayVersion` from the main bundle for **1.0.0 beta 1**, and
`Licenses/Index.plist` from its resources. That index lists `Name`, `License`,
`File` (a UTF-8 text file alongside the index), and, when applicable, `Version`.
The notices are generated from the locked arm64 runtime graph, embedded assets
and the active Rust toolchain. See [source files](macos/notices/) for crates
whose archives omit their license text.

The approved `macos/Assets.car` and `macos/Griffo.icns` are copied before
signing. Keep both: the catalog carries appearance variants, while the ICNS
includes the hand-drawn small sizes. The Icon Composer master is
`macos/Griffo.icon`.

```sh
sh scripts/release-macos.sh --adhoc
```

Ad-hoc signing is the default and is used for the public download. It needs
no Apple account, signing certificate or notarization credentials. The script
prints the SHA-256 checksum and the path to `Griffo-<version>-macos-arm64.zip`
under `target/dist`. The filename uses the display version with spaces replaced
by hyphens, for example `Griffo-1.0.0-beta-1-macos-arm64.zip`.

Use `--dry-run` to assemble and check the app without signing or creating a ZIP.

### Optional Developer ID signing and notarization

1. On the signing Mac, the Apple Developer team’s Account Holder creates a
   [Developer ID Application certificate](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/)
   using a CSR from Keychain Access (**Certificate Assistant → Request a
   Certificate From a Certificate Authority**). Download and install the
   certificate into the keychain containing the CSR’s private key. Apple
   Development and Developer ID Installer certificates won't work.
2. Create a dedicated Apple Account
   [app-specific password](https://support.apple.com/en-us/102654), then store
   it under a new Griffo profile. Enter the password only at the secure prompt:

   ```sh
   xcrun notarytool store-credentials Griffo --apple-id YOUR_APPLE_ID --team-id YOUR_TEAM_ID
   ```

3. Set the full identity name from `security find-identity -v -p codesigning`
   and the profile name in your environment, then run the release script.
   If you stored the profile in a non-default keychain, also set
   `GRIFFO_NOTARY_KEYCHAIN` to its path.

   ```sh
   export GRIFFO_SIGN_IDENTITY='Developer ID Application: YOUR_NAME (YOUR_TEAM_ID)'
   export GRIFFO_NOTARY_PROFILE=Griffo
   sh scripts/release-macos.sh --release
   ```

`--release` submits a ZIP to Apple for notarization, staples the ticket to the
app, and creates a fresh ZIP. It doesn't publish anything. No certificate
private key or notary credential belongs in this repo.
