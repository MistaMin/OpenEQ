# OpenEQ on OpenPluginSDK

The Rust build of OpenEQ, version 1.2.0. It keeps the parameter identity and state format of the
legacy JUCE build in `../../Source` (which stays at 1.0.3 Beta) and ships with a redesigned studio
editor and a GUI performance update. Source is MIT (`../../LICENSE`); the official binaries are
freeware under `BINARY_LICENSE.txt`. Third-party crates and attributions are in
`THIRD_PARTY_LICENSES.md`.

```sh
cargo test --release --locked                # tests
cargo tree -e normal                         # third-party crates
scripts/build.sh                              # macOS bundles in dist/
```

`scripts/build.sh` builds VST3, Audio Unit, CLAP and LV2 (and AAX when an AAX SDK is found) and
needs a checkout of OpenPluginSDK at the revision `Cargo.toml` pins (`OPENPLUGIN_SDK`), plus the
VST3 and Audio Unit SDKs for those shells. Windows (x64) and Linux (x86_64) builds of VST3, CLAP and
LV2 run from `../../.github/workflows/rust-builds.yml`. There is no Standalone application in
1.2.0.

Formats shipped: Audio Unit, VST3, CLAP, LV2 and AAX on macOS 11 or later (universal arm64 +
x86_64, signed and notarized `.pkg`); VST3, CLAP and LV2 on Windows and Linux. Final 1.2.0 validator,
host and hash results are in `../../RELEASE_NOTES.md`.
