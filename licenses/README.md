# Third-party licences for the release notices

neno is MIT OR Apache-2.0 (ADR 0007; `LICENSE-MIT` and `LICENSE-APACHE` at
the root). Everything below is compiled into the static `neno-server` or the
Client (fonts are embedded in the Client), as the last column says. Each
directory holds the licence files exactly as the project ships them. Rust
crates are not listed here: their licences come from Cargo metadata and the
licence files in each crate.

`cargo xtask package` writes a release's `LICENSES` file from all of this
(this README, every file under these directories, the Rust standard
library's notices and every Rust crate in either binary) and builds it into
both binaries (`neno licenses`, `neno-server licenses`). It fails when a
binary links a native library that has no entry here (the table in
`xtask/src/licenses.rs` says which entries cover which library), when a
directory here is missing from the table below or the other way round, or
when a crate's licence isn't one neno can ship. Some crates declare a
licence without shipping its text; `spdx/` holds the standard texts that
`LICENSES` quotes for them.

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
| `aws-lc/` | AWS-LC | 5.16.0 (crate `aws-lc-sys` 0.48.0) | Apache-2.0 OR ISC, with ISC, Apache-2.0, MIT and BSD-3-Clause parts (see the file) | Client only: russh's crypto backend (`aws-lc-rs`), linked statically by `neno-client-core` |
| `rust/` | The Rust standard library | Rust 1.100.1 | MIT OR Apache-2.0, with the parts its `COPYRIGHT-library.html` lists | both binaries; `cargo xtask package` quotes its notices from the pinned toolchain (see `rust/README.md`) |
| `llvm-runtime/` | LLVM libunwind, and compiler-rt's `crtbegin.o`/`crtend.o` | LLVM 23.1.5 (Rust 1.100.1's `x86_64-unknown-linux-musl` target) | Apache-2.0 WITH LLVM-exception (or the legacy UIUC/MIT licence) | `neno-server` only: Rust's self-contained musl target links them statically |
| `glibc/` | GNU C Library startup files (`Scrt1.o`, `crti.o`, `crtn.o`) and `libc_nonshared.a` | 2.34 (AlmaLinux 9 sysroot) | LGPL-2.1-or-later, with the exception that lets these files be linked into any program | Client only: linked in from the AlmaLinux 9 sysroot (`libc.so.6` itself is the desktop's) |
| `gcc-runtime/` | GCC's `crtbeginS.o` and `crtendS.o` | GCC 11.5 (AlmaLinux 9 sysroot) | GPL-3.0-or-later WITH GCC-exception-3.1 | Client only: linked in from the AlmaLinux 9 sysroot |

mimalloc (MIT) is linked too, through the `mimalloc` crate; its licence comes
with that crate.

`libghostty-vt/third-party.json` is libghostty-vt's own list of the projects
it uses (`"use": "linked"` ones are compiled in). When the libghostty-vt pin
changes, `crates/neno-vt/build.rs` stops the build until
`libghostty-vt/LICENSE` matches the new release's licence; update this
directory from the new `third-party.json` at the same time.

## Bundled Themes

The Client bundles about 40 Themes (ADR 0015), each generated at build time
from a file of its family's official source at a pinned commit
(`crates/neno-theme/catalogue/`). Every family is MIT. `themes/<source>/`
holds each source's licence text exactly as published; Gruvbox publishes no
licence file, so `themes/gruvbox/NOTICE` quotes where it states MIT.
`cargo test -p neno-theme` fails if a bundled Theme is missing from this
table or its licence text is missing.

| Theme | Family | Source | Commit | File | Licence | Licence text |
| --- | --- | --- | --- | --- | --- | --- |
| Dracula | Dracula | https://github.com/dracula/ghostty | b0e64590232331d9837c82cc1c5138e11ea39f76 | `dracula` | MIT | `themes/dracula/LICENSE` |
| Alucard | Dracula | https://github.com/dracula/foot | 3a9b7d6d1ec35e738caed094dd67003ecdcbf14d | `alucard.ini` | MIT | `themes/alucard/LICENSE` |
| Tokyo Night | Tokyo Night | https://github.com/enkia/tokyo-night-vscode-theme | 7c0f11eaef322f293621ca7befe462214b7ea468 | `themes/tokyo-night-color-theme.json` | MIT | `themes/tokyo-night/LICENSE.txt` |
| Tokyo Night Storm | Tokyo Night | https://github.com/enkia/tokyo-night-vscode-theme | 7c0f11eaef322f293621ca7befe462214b7ea468 | `themes/tokyo-night-storm-color-theme.json` | MIT | `themes/tokyo-night/LICENSE.txt` |
| Tokyo Night Light | Tokyo Night | https://github.com/enkia/tokyo-night-vscode-theme | 7c0f11eaef322f293621ca7befe462214b7ea468 | `themes/tokyo-night-light-color-theme.json` | MIT | `themes/tokyo-night/LICENSE.txt` |
| Rosé Pine | Rosé Pine | https://github.com/rose-pine/ghostty | 0ed1d24ea1baba810dd3381eeee4648b1edb3720 | `dist/rose-pine` | MIT | `themes/rose-pine/LICENSE` |
| Rosé Pine Moon | Rosé Pine | https://github.com/rose-pine/ghostty | 0ed1d24ea1baba810dd3381eeee4648b1edb3720 | `dist/rose-pine-moon` | MIT | `themes/rose-pine/LICENSE` |
| Rosé Pine Dawn | Rosé Pine | https://github.com/rose-pine/ghostty | 0ed1d24ea1baba810dd3381eeee4648b1edb3720 | `dist/rose-pine-dawn` | MIT | `themes/rose-pine/LICENSE` |
| Catppuccin Latte | Catppuccin | https://github.com/catppuccin/ghostty | 92b40c1137b647bdc21f999c098d19d3f59a0227 | `themes/catppuccin-latte.conf` | MIT | `themes/catppuccin/LICENSE` |
| Catppuccin Frappé | Catppuccin | https://github.com/catppuccin/ghostty | 92b40c1137b647bdc21f999c098d19d3f59a0227 | `themes/catppuccin-frappe.conf` | MIT | `themes/catppuccin/LICENSE` |
| Catppuccin Macchiato | Catppuccin | https://github.com/catppuccin/ghostty | 92b40c1137b647bdc21f999c098d19d3f59a0227 | `themes/catppuccin-macchiato.conf` | MIT | `themes/catppuccin/LICENSE` |
| Catppuccin Mocha | Catppuccin | https://github.com/catppuccin/ghostty | 92b40c1137b647bdc21f999c098d19d3f59a0227 | `themes/catppuccin-mocha.conf` | MIT | `themes/catppuccin/LICENSE` |
| Gruvbox Dark Hard | Gruvbox | https://github.com/morhetz/gruvbox | ef8864bb42bf244f0295d1c5a403b27e3d139695 | `colors/gruvbox.vim` | MIT | `themes/gruvbox/NOTICE`, `themes/gruvbox/package.json` |
| Gruvbox Dark Medium | Gruvbox | https://github.com/morhetz/gruvbox | ef8864bb42bf244f0295d1c5a403b27e3d139695 | `colors/gruvbox.vim` | MIT | `themes/gruvbox/NOTICE`, `themes/gruvbox/package.json` |
| Gruvbox Dark Soft | Gruvbox | https://github.com/morhetz/gruvbox | ef8864bb42bf244f0295d1c5a403b27e3d139695 | `colors/gruvbox.vim` | MIT | `themes/gruvbox/NOTICE`, `themes/gruvbox/package.json` |
| Gruvbox Light Hard | Gruvbox | https://github.com/morhetz/gruvbox | ef8864bb42bf244f0295d1c5a403b27e3d139695 | `colors/gruvbox.vim` | MIT | `themes/gruvbox/NOTICE`, `themes/gruvbox/package.json` |
| Gruvbox Light Medium | Gruvbox | https://github.com/morhetz/gruvbox | ef8864bb42bf244f0295d1c5a403b27e3d139695 | `colors/gruvbox.vim` | MIT | `themes/gruvbox/NOTICE`, `themes/gruvbox/package.json` |
| Gruvbox Light Soft | Gruvbox | https://github.com/morhetz/gruvbox | ef8864bb42bf244f0295d1c5a403b27e3d139695 | `colors/gruvbox.vim` | MIT | `themes/gruvbox/NOTICE`, `themes/gruvbox/package.json` |
| Everforest Dark Hard | Everforest | https://github.com/sainnhe/everforest | 755cfac99d7390ca5c23de120a5145267e73f496 | `autoload/everforest.vim` | MIT | `themes/everforest/LICENSE` |
| Everforest Dark Medium | Everforest | https://github.com/sainnhe/everforest | 755cfac99d7390ca5c23de120a5145267e73f496 | `autoload/everforest.vim` | MIT | `themes/everforest/LICENSE` |
| Everforest Dark Soft | Everforest | https://github.com/sainnhe/everforest | 755cfac99d7390ca5c23de120a5145267e73f496 | `autoload/everforest.vim` | MIT | `themes/everforest/LICENSE` |
| Everforest Light Hard | Everforest | https://github.com/sainnhe/everforest | 755cfac99d7390ca5c23de120a5145267e73f496 | `autoload/everforest.vim` | MIT | `themes/everforest/LICENSE` |
| Everforest Light Medium | Everforest | https://github.com/sainnhe/everforest | 755cfac99d7390ca5c23de120a5145267e73f496 | `autoload/everforest.vim` | MIT | `themes/everforest/LICENSE` |
| Everforest Light Soft | Everforest | https://github.com/sainnhe/everforest | 755cfac99d7390ca5c23de120a5145267e73f496 | `autoload/everforest.vim` | MIT | `themes/everforest/LICENSE` |
| Kanagawa Wave | Kanagawa | https://github.com/rebelot/kanagawa.nvim | bb85e4bfc8d89b0e62c8fa53ccdd13d12e2f77b3 | `extras/ghostty/kanagawa-wave` | MIT | `themes/kanagawa/LICENSE` |
| Kanagawa Dragon | Kanagawa | https://github.com/rebelot/kanagawa.nvim | bb85e4bfc8d89b0e62c8fa53ccdd13d12e2f77b3 | `extras/ghostty/kanagawa-dragon` | MIT | `themes/kanagawa/LICENSE` |
| Kanagawa Lotus | Kanagawa | https://github.com/rebelot/kanagawa.nvim | bb85e4bfc8d89b0e62c8fa53ccdd13d12e2f77b3 | `extras/ghostty/kanagawa-lotus` | MIT | `themes/kanagawa/LICENSE` |
| One Dark | One | https://github.com/zed-industries/zed | 7de85334f17d1260bd7b1ab88657028a2973f9d9 | `assets/themes/one/one.json` | MIT | `themes/one/LICENSE` |
| One Light | One | https://github.com/zed-industries/zed | 7de85334f17d1260bd7b1ab88657028a2973f9d9 | `assets/themes/one/one.json` | MIT | `themes/one/LICENSE` |
| GitHub Light Default | GitHub | https://github.com/primer/github-vscode-theme (published package `GitHub.github-vscode-theme-6.6.1.vsix`) | ea6333326821e05eabdce55927450c3ba75b3f55 | `extension/themes/light-default.json` | MIT | `themes/github/LICENSE` |
| GitHub Light High Contrast | GitHub | https://github.com/primer/github-vscode-theme (published package `GitHub.github-vscode-theme-6.6.1.vsix`) | ea6333326821e05eabdce55927450c3ba75b3f55 | `extension/themes/light-high-contrast.json` | MIT | `themes/github/LICENSE` |
| GitHub Light Colorblind | GitHub | https://github.com/primer/github-vscode-theme (published package `GitHub.github-vscode-theme-6.6.1.vsix`) | ea6333326821e05eabdce55927450c3ba75b3f55 | `extension/themes/light-colorblind.json` | MIT | `themes/github/LICENSE` |
| GitHub Dark Default | GitHub | https://github.com/primer/github-vscode-theme (published package `GitHub.github-vscode-theme-6.6.1.vsix`) | ea6333326821e05eabdce55927450c3ba75b3f55 | `extension/themes/dark-default.json` | MIT | `themes/github/LICENSE` |
| GitHub Dark High Contrast | GitHub | https://github.com/primer/github-vscode-theme (published package `GitHub.github-vscode-theme-6.6.1.vsix`) | ea6333326821e05eabdce55927450c3ba75b3f55 | `extension/themes/dark-high-contrast.json` | MIT | `themes/github/LICENSE` |
| GitHub Dark Colorblind | GitHub | https://github.com/primer/github-vscode-theme (published package `GitHub.github-vscode-theme-6.6.1.vsix`) | ea6333326821e05eabdce55927450c3ba75b3f55 | `extension/themes/dark-colorblind.json` | MIT | `themes/github/LICENSE` |
| GitHub Dark Dimmed | GitHub | https://github.com/primer/github-vscode-theme (published package `GitHub.github-vscode-theme-6.6.1.vsix`) | ea6333326821e05eabdce55927450c3ba75b3f55 | `extension/themes/dark-dimmed.json` | MIT | `themes/github/LICENSE` |
| Solarized Dark | Solarized | https://github.com/altercation/solarized | 62f656a02f93c5190a8753159e34b385588d5ff3 | `README.md` | MIT | `themes/solarized/LICENSE` |
| Solarized Light | Solarized | https://github.com/altercation/solarized | 62f656a02f93c5190a8753159e34b385588d5ff3 | `README.md` | MIT | `themes/solarized/LICENSE` |
| Nord | Nord | https://github.com/nordtheme/xresources | 2e4d108bcf044d28469e098979bf6294329813fc | `src/nord` | MIT | `themes/nord/license` |
