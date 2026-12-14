#!/bin/sh
# Baut ORSA – Open Resin Slicing Assistant (GUI, basierend auf mslicer von Connor Slade) und
# verpackt sie als macOS-App-Bundle target/release/ORSA.app (eigene Bundle-ID, damit sie neben
# dem offiziellen mslicer existiert). Das Cargo-Binary heißt weiter `mslicer`, im Bundle `orsa`.
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p mslicer
APP=target/release/ORSA.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/mslicer "$APP/Contents/MacOS/orsa"
# Icon: ORSA.icns, falls vorhanden, sonst das Icon von mslicer als Platzhalter
if [ -f mslicer/assets/orsa/ORSA.icns ]; then
    cp mslicer/assets/orsa/ORSA.icns "$APP/Contents/Resources/ORSA.icns"
else
    cp dist/mslicer.app/Contents/Resources/icon.icns "$APP/Contents/Resources/ORSA.icns"
fi
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' mslicer/Cargo.toml | head -1)
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>orsa</string>
    <key>CFBundleIdentifier</key><string>de.heptacom.orsa</string>
    <key>CFBundleName</key><string>ORSA</string>
    <key>CFBundleDisplayName</key><string>ORSA</string>
    <key>CFBundleDevelopmentRegion</key><string>de</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleIconFile</key><string>ORSA.icns</string>
    <key>CFBundleShortVersionString</key><string>${VERSION}</string>
    <key>CFBundleVersion</key><string>${VERSION}</string>
    <key>NSHumanReadableCopyright</key><string>ORSA basiert auf mslicer von Connor Slade (GPL-3.0). Nicht mit Anthropic verbunden.</string>
    <key>LSMinimumSystemVersion</key><string>10.15</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
echo "$APP"
