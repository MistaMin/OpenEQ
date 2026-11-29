# OpenEQ on OpenPluginSDK

The Rust build of OpenEQ, version 1.1.0, with the identity, parameters and state format of the JUCE
build in `../../Source`. Source is MIT (`../../LICENSE`).

```sh
cargo test --release                       # tests
scripts/build.sh                           # macOS bundles in dist/
```

`scripts/build.sh` needs a checkout of OpenPluginSDK at the revision `Cargo.toml` pins
(`OPENPLUGIN_SDK`). Windows and Linux are built by `.github/workflows/rust-builds.yml`.
