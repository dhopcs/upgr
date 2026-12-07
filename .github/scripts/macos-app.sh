#!/usr/bin/env bash
# Builds upgr.app from the two macOS release binaries and packs it into a
# disk image with a link to /Applications, ready to drag over.
#
# Usage: macos-app.sh VERSION AARCH64_BINARY X86_64_BINARY OUT_DIR
# Env (all optional, together): sign and notarize instead of signing ad hoc
#   APPLE_SIGNING_IDENTITY  e.g. "Developer ID Application: Name (TEAMID)",
#                           already in the keychain
#   APPLE_ID, APPLE_TEAM_ID, APPLE_APP_PASSWORD  for notarytool
# Runs on macOS only: it needs lipo, sips, iconutil, codesign and hdiutil.
set -euo pipefail

version=$1 arm=$2 intel=$3 out=$4
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app="$work/dmg/upgr.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

# One binary for Apple silicon and Intel Macs.
lipo -create -output "$app/Contents/MacOS/upgr" "$arm" "$intel"
sed "s/@VERSION@/$version/g" "$root/assets/macos/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# The icon, at every size the Finder and Dock ask for.
iconset="$work/upgr.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z $size $size "$root/assets/icons/upgr.png" --out "$iconset/icon_${size}x${size}.png" > /dev/null
  double=$((size * 2))
  sips -z $double $double "$root/assets/icons/upgr.png" --out "$iconset/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/upgr.icns"

if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$app"
else
  # Ad hoc: enough to run on Apple silicon. Gatekeeper still asks people to
  # confirm opening an app from an unidentified developer.
  codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"

ln -s /Applications "$work/dmg/Applications"
dmg="$out/upgr-universal-apple-darwin.dmg"
mkdir -p "$out"
hdiutil create -volname upgr -srcfolder "$work/dmg" -fs HFS+ -format UDZO -ov "$dmg" > /dev/null

if [ -n "${APPLE_SIGNING_IDENTITY:-}" ] && [ -n "${APPLE_ID:-}" ]; then
  codesign --force --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$dmg"
  xcrun notarytool submit "$dmg" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" \
    --password "$APPLE_APP_PASSWORD" --wait
  xcrun stapler staple "$dmg"
fi
echo "$dmg"
