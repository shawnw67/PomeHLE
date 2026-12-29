#!/bin/bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Builds a signed PomeHLE release APK locally.
#
# Usage: dev-scripts/build-android-uf.sh [KEYSTORE]
#
# KEYSTORE defaults to the one made by dev-scripts/setup-android-signing.sh.
# The keystore password is asked for and only passed to Gradle. Set GRADLE to
# the gradle executable if it isn't on the PATH. The Android SDK, NDK and Rust
# target need to be set up as for any Android build (see dev-docs/building.md).

set -e

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
KEYSTORE="${1:-$HOME/Documents/PomeHLE-signing/PomeHLE_UF.keystore}"
KEY_ALIAS="${POMEHLE_KEY_ALIAS:-pomehle}"
LEGACY_KEYSTORE="$HOME/Documents/touchHLE-signing/Podroid_UF.keystore"
GRADLE="${GRADLE:-gradle}"

if [ "$#" -eq 0 ] && [ ! -f "$KEYSTORE" ] && [ -f "$LEGACY_KEYSTORE" ]; then
    KEYSTORE="$LEGACY_KEYSTORE"
fi
if [ "$KEYSTORE" = "$LEGACY_KEYSTORE" ]; then
    KEY_ALIAS="${POMEHLE_KEY_ALIAS:-touchhle-uf}"
fi

if [ ! -f "$KEYSTORE" ]; then
    echo "No keystore at $KEYSTORE" >&2
    exit 1
fi

read -r -s -p "Keystore password (input is hidden): " POMEHLE_KEYSTORE_PASSWORD
echo
export POMEHLE_KEYSTORE_PASSWORD
export POMEHLE_KEYSTORE_FILE="$KEYSTORE"
export POMEHLE_KEY_ALIAS="$KEY_ALIAS"
export POMEHLE_BRANDING=UF

cd "$ROOT/android"
# Make Gradle merge the native libraries again: it has been seen packaging the
# Rust library from a previous build.
rm -f app/src/main/jniLibs/arm64-v8a/libPomeHLE.so \
    app/src/main/jniLibs/arm64-v8a/libPodroid.so \
    app/src/main/jniLibs/arm64-v8a/libtouchHLE.so
rm -rf app/build/intermediates/merged_jni_libs app/build/intermediates/merged_native_libs app/build/intermediates/stripped_native_libs
"$GRADLE" assembleRelease -q

VERSION="$(cd "$ROOT" && cargo run -q --package PomeHLE_version)"
# The launcher's update check looks for this name (see checkForUpdate).
OUT="$ROOT/PomeHLE_${VERSION}_Android_AArch64.apk"
cp app/build/outputs/apk/release/app-release.apk "$OUT"

# AGP omits V1/V2 signatures when minSdk >= 28 and V3 is enabled; explicitly
# sign with V1 + V2 + V3 via apksigner so OEM installers and sideloading tools
# that check V1/V2 signatures accept the APK without requiring re-signing.
APKSIGNER="$(find "${ANDROID_HOME:-$HOME/Library/Android/sdk}/build-tools" -name apksigner 2>/dev/null | sort -V | tail -n 1)"
if [ -z "$APKSIGNER" ]; then
    echo "Android build tools missing" >&2
    exit 1
else
    "$APKSIGNER" sign \
        --v1-signing-enabled true \
        --v2-signing-enabled true \
        --v3-signing-enabled true \
        --ks "$KEYSTORE" \
        --ks-key-alias "$KEY_ALIAS" \
        --ks-pass env:POMEHLE_KEYSTORE_PASSWORD \
        --key-pass env:POMEHLE_KEYSTORE_PASSWORD \
        "$OUT"
fi

echo
python3 "$ROOT/dev-scripts/repo_checks.py" --verify-apk "$OUT" \
    "${CARGO_TARGET_DIR:-$ROOT/target}/aarch64-linux-android/release/libPomeHLE.so" \
    "$(dirname "$APKSIGNER")"
echo "Built $OUT"
