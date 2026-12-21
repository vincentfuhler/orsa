#!/bin/sh
# Baut ORSA – Open Resin Slicing Assistant (GUI, basierend auf mslicer von Connor Slade) und
# verpackt sie als macOS-App-Bundle target/release/ORSA.app (eigene Bundle-ID, damit sie neben
# dem offiziellen mslicer existiert). Das Cargo-Binary heißt weiter `mslicer`, im Bundle `orsa`.
#
# Aufruf: scripts/bundle_macos_ai.sh [--install]
#   --install  kopiert das fertige Bundle zusätzlich nach /Applications/ORSA.app (erst unter
#              einem temporären Namen, dann per mv ausgetauscht; die alte App bleibt bis zum
#              Erfolg erhalten) und meldet es bei Launch Services an (lsregister -f), damit
#              Fusion, SolidCraft und „Öffnen mit“ die neue Version finden.
set -eu
INSTALL=0
for arg in "$@"; do
    case "$arg" in
        --install) INSTALL=1 ;;
        -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
        *) echo "Unbekannte Option: $arg" >&2; exit 2 ;;
    esac
done
cd "$(dirname "$0")/.."
# ORSA-Version: `ORSA_VERSION` aus der Umgebung (CI/Release), sonst mslicer/orsa-version.txt –
# dieselbe Quelle wie build.rs, damit App und Info.plist übereinstimmen.
ORSA_VERSION=${ORSA_VERSION:-$(tr -d '[:space:]' < mslicer/orsa-version.txt)}
ORSA_VERSION=${ORSA_VERSION#v}
export ORSA_VERSION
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
VERSION=$ORSA_VERSION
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
            <key>CFBundleTypeName</key><string>3MF-Modell</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key><array><string>3mf</string></array>
            <!-- je nach installierten Apps wird .3mf als com.microsoft.3mf oder z. B.
                 com.bambulab.3mf (Bambu Studio) erkannt -->
            <key>LSItemContentTypes</key><array><string>com.microsoft.3mf</string><string>com.bambulab.3mf</string></array>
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
    <!-- Falls keine andere App den 3MF-Typ exportiert: Endung .3mf → com.microsoft.3mf -->
    <key>UTImportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key><string>com.microsoft.3mf</string>
            <key>UTTypeDescription</key><string>3D Manufacturing Format</string>
            <key>UTTypeConformsTo</key><array><string>public.data</string><string>public.3d-content</string></array>
            <key>UTTypeTagSpecification</key>
            <dict>
                <key>public.filename-extension</key><array><string>3mf</string></array>
                <key>public.mime-type</key><array><string>model/3mf</string></array>
            </dict>
        </dict>
    </array>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true

if [ "$INSTALL" = 1 ]; then
    DEST=/Applications/ORSA.app
    TMP="/Applications/.ORSA.app.install-$$"
    OLD="/Applications/.ORSA.app.old-$$"
    LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
    rm -rf "$TMP" "$OLD"
    trap 'rm -rf "$TMP"' EXIT
    # 1) vollständige Kopie unter temporärem Namen (ditto erhält Signatur und Attribute)
    ditto "$APP" "$TMP"
    # 2) austauschen: alte App beiseite, neue an ihren Platz; bei Fehler alte zurück
    if [ -e "$DEST" ]; then
        mv "$DEST" "$OLD"
    fi
    if mv "$TMP" "$DEST"; then
        rm -rf "$OLD"
    else
        echo "Installation fehlgeschlagen, alte Version wird wiederhergestellt" >&2
        [ -e "$OLD" ] && mv "$OLD" "$DEST"
        exit 1
    fi
    trap - EXIT
    "$LSREGISTER" -f "$DEST"
    echo "$DEST"
else
    echo "$APP"
fi
