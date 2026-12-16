#!/usr/bin/env bash
set -euo pipefail

app="${1:?Usage: package-macos-dmg.sh <app-bundle> <output.dmg>}"
output="${2:?Usage: package-macos-dmg.sh <app-bundle> <output.dmg>}"
[[ -d "$app/Contents" ]] || { echo "Missing app bundle: $app" >&2; exit 1; }
[[ "$output" == *.dmg ]] || { echo "Output must end in .dmg" >&2; exit 1; }
if [[ -n "${MACOS_NOTARY_PROFILE:-}" && -z "${MACOS_CODESIGN_IDENTITY:-}" ]]; then
  echo "Notarization requires a signing identity" >&2
  exit 1
fi

temporary="$(mktemp -d "${TMPDIR:-/tmp}/rusty-teams-dmg.XXXXXX")"
trap 'rm -rf "$temporary"' EXIT
mkdir "$temporary/payload"
ditto "$app" "$temporary/payload/Rusty Teams.app"
ln -s /Applications "$temporary/payload/Applications"
hdiutil create -quiet -volname 'Rusty Teams' -srcfolder "$temporary/payload" \
  -format UDZO "$temporary/Rusty-Teams.dmg"
hdiutil verify -quiet "$temporary/Rusty-Teams.dmg"

if [[ -n "${MACOS_CODESIGN_IDENTITY:-}" ]]; then
  if [[ -n "${MACOS_KEYCHAIN_PATH:-}" ]]; then
    codesign --keychain "$MACOS_KEYCHAIN_PATH" --force --timestamp --sign "$MACOS_CODESIGN_IDENTITY" "$temporary/Rusty-Teams.dmg"
  else
    codesign --force --timestamp --sign "$MACOS_CODESIGN_IDENTITY" "$temporary/Rusty-Teams.dmg"
  fi
  codesign --verify --verbose=2 "$temporary/Rusty-Teams.dmg"
fi
if [[ -n "${MACOS_NOTARY_PROFILE:-}" ]]; then
  if [[ -n "${MACOS_KEYCHAIN_PATH:-}" ]]; then
    xcrun notarytool submit "$temporary/Rusty-Teams.dmg" \
      --keychain-profile "$MACOS_NOTARY_PROFILE" --keychain "$MACOS_KEYCHAIN_PATH" --wait
  else
    xcrun notarytool submit "$temporary/Rusty-Teams.dmg" \
      --keychain-profile "$MACOS_NOTARY_PROFILE" --wait
  fi
  xcrun stapler staple "$temporary/Rusty-Teams.dmg"
  xcrun stapler validate "$temporary/Rusty-Teams.dmg"
fi
mkdir -p "$(dirname "$output")"
mv -f "$temporary/Rusty-Teams.dmg" "$output"
echo "Created $output"
