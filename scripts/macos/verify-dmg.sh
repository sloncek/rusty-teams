#!/usr/bin/env bash
set -euo pipefail

image="${1:?Usage: verify-dmg.sh <image.dmg>}"
expected_arch="${MACOS_EXPECTED_ARCH:-arm64}"
mount="$(mktemp -d "${TMPDIR:-/tmp}/rusty-teams-mount.XXXXXX")"
mounted=false
cleanup() {
  if [[ "$mounted" == true ]]; then
    hdiutil detach -quiet "$mount" || return
  fi
  rmdir "$mount"
}
trap cleanup EXIT

hdiutil verify -quiet "$image"
hdiutil attach -quiet -readonly -nobrowse -mountpoint "$mount" "$image"
mounted=true
app="$mount/Rusty Teams.app"
[[ -L "$mount/Applications" && "$(readlink "$mount/Applications")" == /Applications ]] || {
  echo 'Missing Applications link' >&2
  exit 1
}
plist="$app/Contents/Info.plist"
[[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$plist")" == app.rusty-teams.teams ]] || {
  echo 'Unexpected bundle identifier' >&2; exit 1;
}
binary="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$plist")"
[[ "$binary" != */* && -n "$binary" ]] || { echo 'Invalid executable name' >&2; exit 1; }
[[ "$(lipo -archs "$app/Contents/MacOS/$binary")" == "$expected_arch" ]] || { echo 'Unexpected architecture' >&2; exit 1; }
codesign --verify --deep --strict --verbose=2 "$app"
echo "Verified $image ($expected_arch)"
