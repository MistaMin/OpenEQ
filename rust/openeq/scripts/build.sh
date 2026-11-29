#!/bin/sh
# Builds the OpenEQ bundles (Rust port) into dist/: VST3, Audio Unit, CLAP, LV2 and, when an AAX
# SDK is found, AAX. The identity is the JUCE build's (bundle id com.OpenEQ.OpenEQ, AU Opq1/Opeq).
#   scripts/build.sh            (OE_FORMATS=clap,vst3 OE_ARCHS=arm64 scripts/build.sh to narrow it)
# OPENPLUGIN_SDK, or ../../../../Dependencies/OpenPluginSDK, must be a checkout of the revision
# Cargo.toml pins. Signing comes only
# from the environment (see the SDK's scripts/build_plugin.sh --help).
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SDK="$(cd "${OPENPLUGIN_SDK:-$ROOT/../../../../Dependencies/OpenPluginSDK}" && pwd)"
# Cargo takes the crates from Git; the shells come from this checkout. They must be the same revision.
rev="$(sed -n 's/^openplugin = .*rev = "\([0-9a-f]*\)".*/\1/p' "$ROOT/Cargo.toml" | head -1)"
have="$(git -C "$SDK" rev-parse HEAD)"
[ -n "$rev" ] && [ "$have" = "$rev" ] || { echo "$SDK is at $have, but Cargo.toml pins $rev; check out that revision" >&2; exit 1; }
find_sdk() {
  if [ -n "$1" ] && [ -d "$1" ]; then echo "$1"; return 0; fi
  shift
  for base in "$ROOT/../../.." "$ROOT/../../../../Dependencies" "$ROOT/../../../../Dev Projects" "$ROOT/../../../Water Channel/third_party" "$HOME/SDKs"; do
    for rel in "$@"; do [ -d "$base/$rel" ] && { (cd "$base/$rel" && pwd); return 0; }; done
  done
  return 1
}
FORMATS="${OE_FORMATS:-vst3,au,clap,lv2}"
VST3_SDK="$(find_sdk "$VST3_SDK" vst3sdk)" || VST3_SDK=""
AU_SDK="$(find_sdk "$AU_SDK" AudioUnitSDK)" || AU_SDK=""
if [ -z "${OE_FORMATS:-}" ] && AAX_SDK="$(find_sdk "$AAX_SDK" aax-sdk-2-8-1)"; then FORMATS="$FORMATS,aax"; else AAX_SDK=""; fi
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
VERSION="${VERSION%%-*}"
"$SDK/scripts/build_plugin.sh" --manifest-path "$ROOT/Cargo.toml" --name OpenEQ --version "$VERSION" \
  --bundle-id com.OpenEQ.OpenEQ --manufacturer OpenEQ \
  --ttl-bin lv2_ttl --editor --formats "$FORMATS" --archs "${OE_ARCHS:-universal}" \
  ${VST3_SDK:+--vst3-sdk "$VST3_SDK"} ${AU_SDK:+--au-sdk "$AU_SDK"} ${AAX_SDK:+--aax-sdk "$AAX_SDK"} \
  --out "$ROOT/dist" --work-dir "$ROOT/build"
