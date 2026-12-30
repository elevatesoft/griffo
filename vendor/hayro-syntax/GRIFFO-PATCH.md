# Griffo patch to hayro-syntax 0.10.0

Source: the crates.io `hayro-syntax` 0.10.0 release, package checksum
`c55fe29b7de834c2dd0f248c06ac6f2d67e6943ddfecfc409bdba7d58fdc4f9e`.
The upstream MIT and Apache-2.0 licenses are included. The app uses this
same parser for viewing and deleting pages; it does not add a second parser
dependency.

The local `xref.rs` changes expose raw trailer dictionaries and active object
values, including unmodified stream payloads and values from object streams.
The raw interface declines to rewrite documents that needed cross-reference
repair. The revision reader honors free entries and superseded generations,
so deleted or replaced entries from an earlier incremental revision cannot
be mistaken for live objects. The Cargo manifest omits the upstream example;
trailing spaces in one test string are spelled with escapes without changing
the fixture bytes.
