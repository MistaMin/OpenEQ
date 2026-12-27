# Third-party licenses

OpenEQ's own source code is MIT licensed (see `LICENSE`), copyright (c) 2026 Marcos Quirino Deida.
Official compiled binaries are proprietary freeware under the OpenEQ Binary Freeware License
(`BINARY_LICENSE.txt`); they are not a relicensing of any third-party component under MIT. End users
need no developer licence to use the official downloads. Independent builders must satisfy the
licences of the dependencies their own builds use.

OpenEQ 1.2.0 is built from `rust/openeq` on OpenPluginSDK. The legacy 1.0.3 Beta C++ JUCE source in
`Source/` is a separate build with its own dependencies; both are listed below.

## OpenEQ 1.2.0 (Rust build in `rust/openeq`)

Rust crates linked into the released plug-ins
(`cargo tree --manifest-path rust/openeq/Cargo.toml -e normal --target all`, all platforms; some are
used on one platform only or only while building). Every crate and version below was checked against
that tree and `cargo metadata`. Dev-dependencies used only by `cargo test` are not shipped and are
not listed.

| Crate | Version | License |
|---|---|---|
| ahash | 0.8.14 | MIT OR Apache-2.0 |
| allocator-api2 | 0.2.22 | MIT OR Apache-2.0 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |
| bumpalo | 3.20.4 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| errno | 0.3.15 | MIT OR Apache-2.0 |
| fontdue | 0.8.0 | MIT OR Apache-2.0 OR Zlib |
| gethostname | 1.1.0 | Apache-2.0 |
| getrandom | 0.4.3 | MIT OR Apache-2.0 |
| goodlookindri | 0.2.1 | MIT |
| goodlookindri-shell | 0.2.1 | MIT |
| hashbrown | 0.14.5 | MIT OR Apache-2.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 |
| js-sys | 0.3.107 | MIT OR Apache-2.0 |
| libc | 0.2.191 | MIT OR Apache-2.0 |
| linux-raw-sys | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| log | 0.4.35 | MIT OR Apache-2.0 |
| memchr | 2.8.3 | Unlicense OR MIT |
| num-complex | 0.4.6 | MIT OR Apache-2.0 |
| num-integer | 0.1.47 | MIT OR Apache-2.0 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 |
| openplugin | 1.0.0-beta.2 | MIT OR Apache-2.0 |
| openplugin-core | 1.0.0-beta.2 | MIT OR Apache-2.0 |
| openplugin-dri | 1.0.0-beta.2 | MIT OR Apache-2.0 |
| openplugin-dsp | 1.0.0-beta.2 | MIT OR Apache-2.0 |
| openplugin-host | 1.0.0-beta.2 | MIT OR Apache-2.0 |
| openplugin-targets | 1.0.0-beta.2 | MIT OR Apache-2.0 |
| primal-check | 0.3.4 | MIT OR Apache-2.0 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |
| quote | 1.0.47 | MIT OR Apache-2.0 |
| r-efi | 6.0.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| rustfft | 6.4.1 | MIT OR Apache-2.0 |
| rustix | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| serde | 1.0.229 | MIT OR Apache-2.0 |
| serde_core | 1.0.229 | MIT OR Apache-2.0 |
| serde_derive | 1.0.229 | MIT OR Apache-2.0 |
| serde_json | 1.0.154 | MIT OR Apache-2.0 |
| strength_reduce | 0.2.4 | MIT OR Apache-2.0 |
| syn | 2.0.119 | MIT OR Apache-2.0 |
| syn | 3.0.10 | MIT OR Apache-2.0 |
| transpose | 0.2.3 | MIT OR Apache-2.0 |
| ttf-parser | 0.20.0 | MIT OR Apache-2.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| wasm-bindgen | 0.2.130 | MIT OR Apache-2.0 |
| wasm-bindgen-macro | 0.2.130 | MIT OR Apache-2.0 |
| wasm-bindgen-macro-support | 0.2.130 | MIT OR Apache-2.0 |
| wasm-bindgen-shared | 0.2.130 | MIT OR Apache-2.0 |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| x11rb | 0.13.2 | MIT OR Apache-2.0 |
| x11rb-protocol | 0.13.2 | MIT OR Apache-2.0 |
| zerocopy | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT |
| zerocopy-derive | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT |
| zmij | 1.0.23 | MIT |

| Component | Used for | License |
|---|---|---|
| OpenPluginSDK (Git revision `25de1deb0037b96461c349d450dd8ddb7ddd43c2`, pinned in `rust/openeq/Cargo.toml`) | plugin framework, editor shells and format wrappers; provides the `openplugin-*` crates above | MIT OR Apache-2.0 |
| GoodLookin DRI (`goodlookindri` and `goodlookindri-shell` from that OpenPluginSDK checkout) | widgets, window shell and bundled typeface | MIT |
| Source Sans Pro Semibold (copyright 2010, 2012 Adobe Systems Incorporated, with Reserved Font Name 'Source') | the toolkit's built-in typeface, inside the binaries | SIL Open Font License 1.1 (`SourceSansPro-OFL.txt`) |
| CLAP | CLAP format | MIT, Copyright Alexandre Bique |
| LV2 | LV2 format | ISC |
| VST3 SDK | VST3 format | MIT |
| Audio Unit SDK (macOS) | Audio Unit format | Apache License 2.0 |
| AAX SDK (Avid; macOS, build time only; not part of this repository) | AAX format | Avid AAX Developer Agreement / SDK License |

The Source Sans Pro OFL text is shipped with the Windows and Linux packages as
`SourceSansPro-OFL.txt`. The OpenPluginSDK source and the Avid AAX SDK are not part of this
repository; the AAX SDK is used at build time only.

## Legacy 1.0.3 Beta (C++ JUCE build in `Source/`)

Official complete legacy binaries are proprietary freeware under the publisher's commercial JUCE
licence (see `BINARY_LICENSE.txt`), not a relicensing of JUCE or other dependencies under MIT. End
users need no JUCE developer licence to use these official downloads. Independent builders must
satisfy the JUCE licence applicable to their builds.

| Component | Used for | License |
|---|---|---|
| JUCE 8.0.6 | plugin framework, user interface, plugin formats | AGPLv3 or the commercial JUCE licence. OpenGrid builds its released binaries under its own JUCE licence. Anyone building from source needs a JUCE licence that covers their use and distribution. |
| GoodLookinUI (`third_party/GoodLookinUI`) | knobs, keys, lamps, meters | MIT |
| VST3 SDK (bundled with JUCE) | VST3 format | MIT |
| clap-juce-extensions | CLAP wrapper | MIT, Copyright 2019-2020 Paul Walker |
| CLAP and clap-helpers (with clap-juce-extensions) | CLAP format | MIT, Copyright Alexandre Bique |
| LV2, lilv, serd, sord, sratom (bundled with JUCE) | LV2 format | ISC |
| Audio Unit SDK (bundled with JUCE, macOS only) | Audio Unit format | Apache License 2.0 |
| zlib, libpng, HarfBuzz, libwebp, lunasvg, SheenBidi and audio codecs (bundled with JUCE) | JUCE internals | their own licenses, included in the JUCE source |

The open-source licence for JUCE 8 is **AGPLv3**, not plain GPL. A commercial JUCE licence is the
alternative. See the official licence at https://juce.com. The publisher's commercial licence is not
transferred with the MIT source.

## Trademarks and AAX attribution

VST is a trademark of Steinberg Media Technologies GmbH. Audio Units is a trademark of Apple Inc.
AAX and Pro Tools are trademarks of Avid Technology, Inc. macOS is a trademark of Apple Inc. Other
format names are used only to describe compatibility. AAX SDK attribution:

| Component | Use | Licence |
|---|---|---|
| AAX SDK (Avid) | AAX format, build time only; not part of this repository | Avid AAX Developer Agreement / SDK License |
