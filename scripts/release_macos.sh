#!/bin/sh
# Builds the macOS release of ORSA as a DMG: ORSA.app (with the MCP server `orsa-mcp` inside
# Contents/MacOS) plus the folder `orsa-mcp/` with the assistant's prompts (CLAUDE.md,
# prompts/chat.md). The app finds that folder next to itself (see `default_cwd` in
# mslicer/src/system/assistant_chat.rs), so both are shipped together in the folder `ORSA/`.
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
mkdir -p "$STAGE/ORSA/orsa-mcp/prompts"

# App bundle (cargo build + Info.plist), then the release version and the MCP server
scripts/bundle_macos_ai.sh >/dev/null
APP="$STAGE/ORSA/ORSA.app"
cp -R target/release/ORSA.app "$APP"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" \
    -c "Set :CFBundleVersion $VERSION" "$APP/Contents/Info.plist"
cp "$MCP_BIN" "$APP/Contents/MacOS/orsa-mcp"

# Assistant prompts and licenses
cp "$MCP_SRC/CLAUDE.md" "$STAGE/ORSA/orsa-mcp/CLAUDE.md"
cp "$MCP_SRC/prompts/chat.md" "$STAGE/ORSA/orsa-mcp/prompts/chat.md"
cp "$MCP_SRC/LICENSE" "$STAGE/ORSA/orsa-mcp/LICENSE"
cp License.txt "$STAGE/ORSA/License.txt"
cat > "$STAGE/ORSA/Read me.txt" <<TXT
ORSA $VERSION – Open Resin Slicing Assistant
Based on mslicer by Connor Slade (GPL-3.0). Not affiliated with mslicer or Anthropic.

Install: drag this whole "ORSA" folder into Applications (keep ORSA.app and the
"orsa-mcp" folder together – the assistant chat reads its instructions from there).

The assistant needs the Claude Code CLI, installed with the native installer
(https://docs.claude.com/en/docs/claude-code/setup) and signed in. Without it,
ORSA works as a regular slicer.

Source code: https://github.com/vincentfuhler/orsa and https://github.com/vincentfuhler/orsa-mcp
TXT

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
