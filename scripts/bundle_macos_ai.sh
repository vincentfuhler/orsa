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
    <!-- Doppelklick/„Öffnen mit“: Dateien kommen als Apple Event (siehe system/open_files.rs) -->
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key><string>3D-Modell</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key><array><string>stl</string><string>obj</string></array>
            <key>LSItemContentTypes</key><array><string>public.standard-tesselated-geometry-format</string><string>public.geometry-definition-format</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Slice-Datei</string>
            <key>CFBundleTypeRole</key><string>Viewer</string>
            <key>LSHandlerRank</key><string>Default</string>
            <key>CFBundleTypeExtensions</key><array><string>goo</string><string>ctb</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>ORSA-Projekt</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Owner</string>
            <key>CFBundleTypeExtensions</key><array><string>mslicer</string></array>
        </dict>
    </array>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
echo "$APP"
