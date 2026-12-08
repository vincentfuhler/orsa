#!/bin/sh
# Baut die mslicer-GUI (Fork mslicer-ai-live) und verpackt sie als macOS-App-Bundle
# target/release/mslicer-ai.app (eigene Bundle-ID, damit sie neben dem offiziellen mslicer existiert).
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p mslicer
APP=target/release/mslicer-ai.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/mslicer "$APP/Contents/MacOS/mslicer"
cp dist/mslicer.app/Contents/Resources/icon.icns "$APP/Contents/Resources/icon.icns"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' mslicer/Cargo.toml | head -1)
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>mslicer</string>
    <key>CFBundleIdentifier</key><string>de.heptacom.mslicer-ai</string>
    <key>CFBundleName</key><string>mslicer-ai</string>
    <key>CFBundleDisplayName</key><string>mslicer-ai</string>
    <key>CFBundleDevelopmentRegion</key><string>de</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleIconFile</key><string>icon.icns</string>
    <key>CFBundleShortVersionString</key><string>${VERSION}</string>
    <key>CFBundleVersion</key><string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key><string>10.15</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
echo "$APP"
