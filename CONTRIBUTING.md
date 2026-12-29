# Contributing to Griffo

Report problems in [Issues](https://github.com/elevatesoft/griffo/issues). Include your macOS version, the Griffo version, what you did and what happened. Issues are public, so don't attach private documents.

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

[`ci/budgets.env`](ci/budgets.env) caps the size of the stripped arm64 executable and the number of external crates in the macOS normal and build graph. A change that goes over either cap fails the checks.

## Hayro

Griffo carries a lightly patched copy of the hayro PDF renderer. [`GRIFFO-PATCH.md`](vendor/hayro/GRIFFO-PATCH.md) says what changed and how to update it. The dependency audit uses the vendored crate's licensed manifest and matches advisories against its upstream crates.io identity and locked version.
