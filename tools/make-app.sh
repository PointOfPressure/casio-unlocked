#!/bin/bash
# Makes "Casio Unlocked.app" and its zip from a finished macOS build. Run it on a Mac.
#   tools/make-app.sh BINARY [OUT]     BINARY: target/release/casio-unlocked, or a universal one made with lipo
# Uses only what macOS has: sips, iconutil, codesign, ditto. The signature is ad-hoc (no Apple account), not notarised.
set -euo pipefail
cd "$(dirname "$0")/.."
BIN=${1:?the built casio-unlocked}; OUT=${2:-dist}
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# A library from Homebrew would be missing on other Macs.
if otool -L "$BIN" | tail -n +2 | grep -E '/(usr/local|opt)/'; then echo "$BIN needs the libraries above, which other Macs don't have" >&2; exit 1; fi
A="$OUT/Casio Unlocked.app"
rm -rf "$A"; mkdir -p "$A/Contents/MacOS" "$A/Contents/Resources"
cp "$BIN" "$A/Contents/MacOS/casio-unlocked"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT; mkdir "$T/icon.iconset"
for n in 16 32 128 256; do sips -z $n $n assets/icon-256.png --out "$T/icon.iconset/icon_${n}x$n.png" >/dev/null; done
for n in 16 32 128; do sips -z $((n*2)) $((n*2)) assets/icon-256.png --out "$T/icon.iconset/icon_${n}x$n@2x.png" >/dev/null; done
iconutil -c icns "$T/icon.iconset" -o "$A/Contents/Resources/icon.icns"
cat > "$A/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Casio Unlocked</string>
<key>CFBundleIdentifier</key><string>dev.sayer.casio-unlocked</string>
<key>CFBundleExecutable</key><string>casio-unlocked</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$V</string>
<key>CFBundleVersion</key><string>$V</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
plutil -lint "$A/Contents/Info.plist"
codesign --force --sign - "$A"
codesign --verify --strict "$A"
Z="casio-unlocked-macos-$(lipo -archs "$BIN" | tr ' ' '-').zip"
(cd "$OUT" && rm -f "$Z" && ditto -c -k --keepParent "Casio Unlocked.app" "$Z" && shasum -a 256 "$Z")
