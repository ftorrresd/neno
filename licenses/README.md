# Third-party licences for the release notices

neno is MIT OR Apache-2.0 (ADR 0007). Everything below is compiled into the
static `neno-server` and the Client, or (fonts) embedded in the Client. Each directory holds the
licence files exactly as the project ships them. Rust crates are not listed
here; their licences come from Cargo metadata.

| Directory | Project | Version | Licence | How it gets in |
| --- | --- | --- | --- | --- |
| `libghostty-vt/` | libghostty-vt | 1.1.0 (tag `vt-1.1.0`) | MIT | linked statically by `neno-vt` |
| `highway/` | Highway | 1.2.0 | Apache-2.0 OR BSD-3-Clause | linked into libghostty-vt |
| `simdutf/` | simdutf | 9.0.0 | Apache-2.0 OR MIT | linked into libghostty-vt |
| `translate-c/` | translate_c | 2.0.0 | MIT | linked into libghostty-vt |
| `uucode/` | uucode | 0.2.0 | MIT AND Unicode-3.0 (plus Bjoern Hoehrmann's MIT UTF-8 decoder) | linked into libghostty-vt |
| `wuffs/` | Wuffs | 0.4.0-alpha.10 | Apache-2.0 OR MIT | linked into libghostty-vt |
| `zig-compiler-rt/` | Zig compiler-rt | Zig 0.17.1 | MIT | bundled into libghostty-vt's static archive |
| `musl/` | musl libc | 1.2.5 (Rust's bundled musl) | MIT | the `x86_64-unknown-linux-musl` C library |
| `jetbrains-mono-nerd-font/` | JetBrainsMono Nerd Font Mono (JetBrains Mono 2.304 patched by Nerd Fonts) | Nerd Fonts v3.5.1 | OFL-1.1, with icon sets under MIT, CC-BY-4.0, Apache-2.0, OFL-1.1 and Unlicense (see its `README.md`) | embedded in the Client by `neno-render` |

mimalloc (MIT) is linked too, through the `mimalloc` crate; its licence comes
with that crate.

`libghostty-vt/third-party.json` is libghostty-vt's own list of the projects
it uses (`"use": "linked"` ones are compiled in). When the libghostty-vt pin
changes, `crates/neno-vt/build.rs` stops the build until
`libghostty-vt/LICENSE` matches the new release's licence; update this
directory from the new `third-party.json` at the same time.
