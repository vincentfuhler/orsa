#!/bin/sh
# Builds the macOS release of ORSA as a DMG that holds only ORSA.app and an alias to
# /Applications. Everything the assistant needs is inside the app:
#   Contents/MacOS/orsa-mcp               the MCP server
#   Contents/Resources/orsa-mcp/          CLAUDE.md, prompts/chat.md, LICENSE
#   Contents/Resources/License.txt        ORSA's license (GPL-3.0)
# At start ORSA copies Resources/orsa-mcp to ~/Library/Application Support/ORSA/orsa-mcp and
# works there, so the signed bundle stays untouched (see mslicer/src/system/assistant_chat.rs).
#
# Usage:
#   scripts/release_macos.sh <version> <path to orsa-mcp checkout, built with
#                                       `cargo build --release -p mslicer-mcp`>
# Optional environment:
#   SIGN_ID         codesign identity, e.g. "Developer ID Application: …" (default: ad-hoc "-")
#   NOTARY_PROFILE  keychain profile of `xcrun notarytool store-credentials`; if set, the app
#                   and the DMG are notarized and stapled (needs a Developer ID in SIGN_ID)
set -eu
VERSION=${1:?version, e.g. 0.1.0}
MCP_SRC=${2:?path to the orsa-mcp checkout}
SIGN_ID=${SIGN_ID:--}
NOTARY_PROFILE=${NOTARY_PROFILE:-}
cd "$(dirname "$0")/.."

MCP_BIN="$MCP_SRC/target/release/orsa-mcp"
[ -x "$MCP_BIN" ] || { echo "missing $MCP_BIN (cargo build --release -p mslicer-mcp)" >&2; exit 1; }
ARCH=$(uname -m)
NAME="ORSA-$VERSION-macos-$ARCH"
OUT=target/release-dist
STAGE="$OUT/stage"
rm -rf "$OUT"
mkdir -p "$STAGE"

# App bundle (cargo build + Info.plist), then the release version and the MCP server
# ORSA_VERSION: version shown in the app and written by bundle_macos_ai.sh into Info.plist
ORSA_VERSION=$VERSION scripts/bundle_macos_ai.sh >/dev/null
APP="$STAGE/ORSA.app"
cp -R target/release/ORSA.app "$APP"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" \
    -c "Set :CFBundleVersion $VERSION" "$APP/Contents/Info.plist"
cp "$MCP_BIN" "$APP/Contents/MacOS/orsa-mcp"

# Assistant prompts and licenses inside the bundle (before signing: they are sealed with it)
RES="$APP/Contents/Resources"
mkdir -p "$RES/orsa-mcp/prompts"
cp "$MCP_SRC/CLAUDE.md" "$RES/orsa-mcp/CLAUDE.md"
cp "$MCP_SRC/prompts/chat.md" "$RES/orsa-mcp/prompts/chat.md"
cp "$MCP_SRC/LICENSE" "$RES/orsa-mcp/LICENSE"
cp License.txt "$RES/License.txt"

# Signing: inner binary first, then the bundle (hardened runtime for notarization)
sign() {
    if [ "$SIGN_ID" = "-" ]; then
        codesign --force --sign - "$1"
    else
        codesign --force --options runtime --timestamp --sign "$SIGN_ID" "$1"
    fi
}
sign "$APP/Contents/MacOS/orsa-mcp"
sign "$APP"
codesign --verify --strict --deep "$APP"

if [ -n "$NOTARY_PROFILE" ]; then
    ditto -c -k --keepParent "$APP" "$OUT/app.zip"
    xcrun notarytool submit "$OUT/app.zip" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$APP"
    rm "$OUT/app.zip"
fi

ln -s /Applications "$STAGE/Applications"
DMG="$OUT/$NAME.dmg"
hdiutil create -quiet -volname "ORSA $VERSION" -srcfolder "$STAGE" -fs HFS+ -format UDZO "$DMG"
[ "$SIGN_ID" = "-" ] || codesign --force --timestamp --sign "$SIGN_ID" "$DMG"
if [ -n "$NOTARY_PROFILE" ]; then
    xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$DMG"
fi
(cd "$OUT" && shasum -a 256 "$NAME.dmg" | tee "$NAME.dmg.sha256")
