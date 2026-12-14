#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin && "$(uname -m)" == arm64 ]] || { echo "Run on Apple Silicon macOS"; exit 1; }
export MACOSX_DEPLOYMENT_TARGET=12.0
version="$(awk -F '"' '/^version = / {print $2; exit}' Cargo.toml)"
cargo test --release --locked
cargo build --release --locked --target aarch64-apple-darwin
mkdir -p dist
work="$(mktemp -d "$PWD/dist/stage.XXXXXXXX")"
app="$work/Gridbox.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 target/aarch64-apple-darwin/release/gridbox "$app/Contents/MacOS/Gridbox"
cp assets/Gridbox.icns "$app/Contents/Resources/"
cp THIRD_PARTY.md "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Gridbox</string>
<key>CFBundleDisplayName</key><string>Gridbox</string>
<key>CFBundleIdentifier</key><string>io.github.cut-hand.gridbox</string>
<key>CFBundleExecutable</key><string>Gridbox</string>
<key>CFBundleIconFile</key><string>Gridbox.icns</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
lipo "$app/Contents/MacOS/Gridbox" -verify_arch arm64
codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"
ditto -c -k --keepParent "$app" "dist/Gridbox-$version-macOS-arm64.zip"
unzip -tq "dist/Gridbox-$version-macOS-arm64.zip"
echo "Built $app"
