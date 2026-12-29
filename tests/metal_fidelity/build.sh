#!/bin/sh
# Build an unsigned iOS app. Capture stdout from the foreground launch.
set -eu
app="${1:?provide an output directory}/MetalFidelity.app"
src=$(dirname "$0")
mkdir -p "$app"
xcrun --sdk iphoneos clang -arch arm64 -miphoneos-version-min=13.0 \
    -fobjc-arc -Wall -Wextra -Werror -Wl,-no_adhoc_codesign \
    -framework OpenGLES -framework UIKit -framework Foundation -framework Metal \
    "$src/main.m" "$src/es3.m" "$src/instructions.s" -o "$app/MetalFidelity"
cp "$src/Info.plist" "$app/Info.plist"
plutil -lint "$app/Info.plist"
