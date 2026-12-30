# Upstream text missing from packaged crates

The macOS bundle generator uses these copies only for the exact versions listed
in `scripts/prepare-macos-bundle.py`. Review them when updating those crates.

- `alloc-stdlib-BSD.txt`: [Dropbox’s BSD notice][alloc] at the revision packaged
  as `alloc-stdlib` 0.2.4.
- `objc2-LICENSE.md`: the [upstream license explanation][objc], identical at
  the packaged revisions `d7d2fa23`, `8852b424`, `7b1abfd7` and `8d214f54`.
- `objc2-MIT.txt`: the [upstream MIT text][mit] added after those revisions.
- `objc2-original-MIT.txt`: the [historical MIT notice][original] for Steven
  Sheldon's original code.

Upstream confirms the earlier versions use their manifest licenses, but did not
confirm a complete historical attribution inventory ([discussion][discussion]).
Review that before a public release. The upstream SDK caveat is preserved in
`objc2-LICENSE.md`; Griffo dynamically links, rather than packaging Apple’s
frameworks.

[alloc]: https://github.com/dropbox/rust-alloc-no-stdlib/blob/ae42d22078b98549e987d2f03d12df7b984fde47/LICENSE
[objc]: https://github.com/madsmtm/objc2/blob/d7d2fa23ceaa5e6096c923b081040e5d81b3b9df/LICENSE.md
[mit]: https://github.com/madsmtm/objc2/blob/ee9a7ada2131f5944b8750428e265c15632f2a19/LICENSE-MIT.txt
[original]: https://github.com/madsmtm/objc2/blob/9961247c1a82027d6edbe6c516011b1363b9354c/LICENSE.txt
[discussion]: https://github.com/madsmtm/objc2/issues/826
