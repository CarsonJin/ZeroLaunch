# Third-Party Notices

ZeroLaunch is licensed under the MIT License (see [LICENSE](LICENSE)).

This file lists the third-party Rust crates included in ZeroLaunch builds, directly or
transitively (versions are pinned in [Cargo.lock](Cargo.lock)). The workspace crates
`zr-core`, `zr-win`, and `zr-app` are original works of this project and are not listed here.

## License summary

- 56 third-party crates in total; all are compatible with the MIT license under static
  linking and binary distribution.
- 55 of 56 crates are under MIT, Apache-2.0, Unlicense, or a combination of these.
- 1 crate, `nucleo-matcher 0.3.1`, is under MPL-2.0 (file-level copyleft). It is used
  unmodified; see the dedicated notice below.
- No GPL, LGPL, AGPL, or SSPL dependencies are present.

### Dual-licensed crates

Where the license column contains `OR` or `/` (for example `MIT OR Apache-2.0`), the crate
is offered under a choice of licenses and is marked **(either)** in the table: you may
comply with either option of your choosing. Crates marked with a single license offer no
such choice. `unicode-ident` combines a choice of `MIT OR Apache-2.0` with an additional
`Unicode-3.0` license notice requirement.

### Where to obtain license texts

License texts are distributed with each crate package on crates.io and may also be found at:

- MIT: https://opensource.org/license/mit
- Apache-2.0: https://www.apache.org/licenses/LICENSE-2.0
- MPL-2.0: https://www.mozilla.org/en-US/MPL/2.0/
- Unlicense: https://unlicense.org/
- Unicode-3.0: https://www.unicode.org/license.txt

## MPL-2.0 notice — nucleo-matcher 0.3.1

`nucleo-matcher` 0.3.1 (https://crates.io/crates/nucleo-matcher/0.3.1) is licensed under
the Mozilla Public License 2.0 (MPL-2.0). ZeroLaunch uses `nucleo-matcher` unmodified, as
a library, to score fuzzy matches for application and file search. No source file of
`nucleo-matcher` has been modified, removed, or relicensed by this project.

Obligations and compliance statement under MPL-2.0:

1. **Source availability.** The MPL-2.0 requires that recipients be able to obtain the
   source code of MPL-2.0-covered files. Because the crate is used unmodified, the
   original published `nucleo-matcher` 0.3.1 package (crates.io source tarball, also
   browsable at https://docs.rs/nucleo-matcher/0.3.1) is the exact corresponding source.
   The project does not distribute modified `nucleo-matcher` source files.
2. **License preservation.** The MPL-2.0 terms and notices of `nucleo-matcher` are not
   removed or diluted; the crate's license remains MPL-2.0. Copies of the MPL-2.0 text
   are available from https://www.mozilla.org/en-US/MPL/2.0/ and in the `nucleo-matcher`
   package distributed by crates.io.
3. **File-level scope.** MPL-2.0 is a file-level weak copyleft license. The obligations
   apply to `nucleo-matcher`'s own files only. ZeroLaunch's own source code is not a
   derivative work of `nucleo-matcher`, remains under the MIT License, and is not
   relicensed under MPL-2.0 by linking to it.
4. **Binary distribution.** MPL-2.0 permits distributing executable form (including
   statically linked binaries) provided the source-availability and notice obligations
   above are met. This notice, together with `Cargo.lock`, records the exact crate
   version used and how to obtain its source and license text.

## Direct dependencies

| Crate | Version | License | Purpose |
| --- | --- | --- | --- |
| `everything-ipc` | 0.1.4 | MIT | Client for the Everything IPC SDK; powers optional file search on Windows. |
| `meval` | 0.2.0 | Unlicense OR MIT (either) | Small arithmetic expression parser/evaluator for inline calculations. |
| `nucleo-matcher` | 0.3.1 | MPL-2.0 | Fuzzy match scoring and highlighting for application and file search; used unmodified (see notice above). |
| `pinyin` | 0.10.0 | MIT | Chinese-to-pinyin conversion for full-pinyin and pinyin-initial matching. |
| `toml` | 0.8.23 | MIT OR Apache-2.0 (either) | TOML parser/serializer for `config.toml` and pinned items. |
| `windows` | 0.62.2 | MIT OR Apache-2.0 (either) | Win32 API bindings (window, GDI, shell, tray, hotkey, IME, and related APIs). |

## All third-party crates

| Crate | Version | License | Purpose |
| --- | --- | --- | --- |
| `bitflags` | 2.13.2 | MIT OR Apache-2.0 (either) | Bitflag-style types used by the Windows bindings. |
| `bon` | 3.11.0 | MIT OR Apache-2.0 (either) | Compile-time builder generator used by `everything-ipc`. |
| `bon-macros` | 3.11.0 | MIT OR Apache-2.0 (either) | Procedural-macro implementation of `bon`. |
| `darling` | 0.24.1 | MIT | Proc-macro attribute parsing framework (via `bon-macros`). |
| `darling_core` | 0.24.1 | MIT | Core implementation of `darling`. |
| `darling_macro` | 0.24.1 | MIT | Macro support for `darling`. |
| `derive_more` | 2.1.1 | MIT | Additional `#[derive]` helper macros used by `everything-ipc`. |
| `derive_more-impl` | 2.1.1 | MIT | Implementation detail of `derive_more`. |
| `equivalent` | 1.0.3 | Apache-2.0 OR MIT (either) | Key comparison traits used by `indexmap`. |
| `fnv` | 1.0.7 | Apache-2.0 / MIT (either) | Fowler–Noll–Vo hash functions used by `meval`. |
| `hashbrown` | 0.17.2 | MIT OR Apache-2.0 (either) | Hash map implementation used by `indexmap`. |
| `ident_case` | 1.0.1 | MIT/Apache-2.0 (either) | Case-rule helper for procedural macros. |
| `indexmap` | 2.15.0 | Apache-2.0 OR MIT (either) | Ordered hash map used by `toml_edit`. |
| `memchr` | 2.8.4 | Unlicense OR MIT (either) | Fast byte-search routines used by `nucleo-matcher` and `winnow`. |
| `nom` | 1.2.4 | MIT | Parser combinator library used by `meval`. |
| `pin-project-lite` | 0.2.19 | Apache-2.0 OR MIT (either) | Lightweight pin-projection macros used by `tracing`. |
| `prettyplease` | 0.3.0 | MIT OR Apache-2.0 (either) | Syntax-tree pretty-printer used by `bon-macros`. |
| `proc-macro2` | 1.0.107 | MIT OR Apache-2.0 (either) | Procedural-macro API bridge used by macro crates. |
| `quote` | 1.0.47 | MIT OR Apache-2.0 (either) | Quasi-quoting helper for procedural macros. |
| `rustc_version` | 0.4.1 | MIT OR Apache-2.0 (either) | Compiler version query used by `derive_more-impl`. |
| `semver` | 1.0.28 | MIT OR Apache-2.0 (either) | Semantic version parser used by `rustc_version`. |
| `serde` | 1.0.230 | MIT OR Apache-2.0 (either) | Serialization framework used by TOML parsing. |
| `serde_core` | 1.0.230 | MIT OR Apache-2.0 (either) | Core serde traits. |
| `serde_derive` | 1.0.230 | MIT OR Apache-2.0 (either) | Derive macros for `serde`. |
| `serde_spanned` | 0.6.9 | MIT OR Apache-2.0 (either) | Spanned values for serde used by `toml` and `toml_edit`. |
| `strsim` | 0.11.1 | MIT | String similarity metrics used by `darling_core`. |
| `syn` | 2.0.119 | MIT OR Apache-2.0 (either) | Rust source parser for procedural macros. |
| `syn` | 3.0.10 | MIT OR Apache-2.0 (either) | Rust source parser for procedural macros (second version required by macro crates). |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 (either) | Error derive utility used by `everything-ipc`. |
| `thiserror-impl` | 2.0.21 | MIT OR Apache-2.0 (either) | Implementation detail of `thiserror`. |
| `toml_datetime` | 0.6.11 | MIT OR Apache-2.0 (either) | TOML-compatible datetime type used by `toml` and `toml_edit`. |
| `toml_edit` | 0.22.27 | MIT OR Apache-2.0 (either) | Format-preserving TOML parser used by `toml`. |
| `toml_write` | 0.1.2 | MIT OR Apache-2.0 (either) | Low-level TOML writer used by `toml_edit`. |
| `tracing` | 0.1.45 | MIT | Application-level tracing framework used by `everything-ipc`. |
| `tracing-attributes` | 0.1.32 | MIT | Procedural-macro attributes for `tracing`. |
| `tracing-core` | 0.1.37 | MIT | Core primitives for `tracing`. |
| `unicode-ident` | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | Unicode identifier property tables used by `proc-macro2` and `syn`. |
| `unicode-segmentation` | 1.14.0 | MIT OR Apache-2.0 (either) | Grapheme and word segmentation used by `nucleo-matcher`. |
| `widestring` | 1.2.1 | MIT OR Apache-2.0 (either) | Wide-string conversions used by `everything-ipc`. |
| `windows-collections` | 0.3.2 | MIT OR Apache-2.0 (either) | Windows collection types for the `windows` crate. |
| `windows-core` | 0.62.2 | MIT OR Apache-2.0 (either) | COM and core type support for the `windows` crate. |
| `windows-future` | 0.3.2 | MIT OR Apache-2.0 (either) | Windows async types for the `windows` crate. |
| `windows-implement` | 0.60.2 | MIT OR Apache-2.0 (either) | Implement macro for the `windows` crate. |
| `windows-interface` | 0.59.3 | MIT OR Apache-2.0 (either) | Interface macro for the `windows` crate. |
| `windows-link` | 0.2.1 | MIT OR Apache-2.0 (either) | Linking support for the `windows` crate. |
| `windows-numerics` | 0.3.1 | MIT OR Apache-2.0 (either) | Windows numeric types for the `windows` crate. |
| `windows-result` | 0.4.1 | MIT OR Apache-2.0 (either) | Windows error-handling types. |
| `windows-strings` | 0.5.1 | MIT OR Apache-2.0 (either) | Windows string types. |
| `windows-threading` | 0.2.1 | MIT OR Apache-2.0 (either) | Windows threading types. |
| `winnow` | 0.7.15 | MIT | Parser combinator library used by `toml_edit`. |
