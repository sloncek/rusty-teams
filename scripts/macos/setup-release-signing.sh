#!/usr/bin/env bash
set -euo pipefail
umask 077

keychain="$RUNNER_TEMP/rusty-teams-release.keychain-db"
certificate="$RUNNER_TEMP/rusty-teams-certificate.p12"
notary_key="$RUNNER_TEMP/rusty-teams-notary.p8"
trap 'rm -f "$certificate" "$notary_key"' EXIT

case "${MACOS_REQUIRE_SIGNING:-}" in
  ''|true|false) ;;
  *) echo 'MACOS_REQUIRE_SIGNING must be true or false' >&2; exit 1 ;;
esac

credentials="${MACOS_CERTIFICATE_P12_BASE64:-}${MACOS_CERTIFICATE_PASSWORD:-}${MACOS_CODESIGN_IDENTITY:-}${MACOS_NOTARY_KEY_BASE64:-}${MACOS_NOTARY_KEY_ID:-}${MACOS_NOTARY_ISSUER_ID:-}"
if [[ -z "$credentials" ]]; then
  default_require=true
  if [[ "${GITHUB_REF_NAME:-}" == *-* ]]; then default_require=false; fi
  if [[ "${MACOS_REQUIRE_SIGNING:-$default_require}" == true ]]; then
    echo 'Release signing is required but credentials are missing' >&2
    exit 1
  fi
  echo '::warning::Apple signing credentials are absent; producing an ad-hoc signed release.'
  exit 0
fi

for name in MACOS_CERTIFICATE_P12_BASE64 MACOS_CERTIFICATE_PASSWORD MACOS_CODESIGN_IDENTITY \
  MACOS_NOTARY_KEY_BASE64 MACOS_NOTARY_KEY_ID MACOS_NOTARY_ISSUER_ID; do
  if [[ -z "${!name:-}" ]]; then
    echo "Incomplete Apple signing configuration: $name is missing" >&2
    exit 1
  fi
done
if [[ "$MACOS_CODESIGN_IDENTITY" == *$'\n'* || "$MACOS_CODESIGN_IDENTITY" == *$'\r'* ]]; then
  echo 'Invalid signing identity' >&2
  exit 1
fi

printf '%s' "$MACOS_CERTIFICATE_P12_BASE64" | base64 -D > "$certificate"
printf '%s' "$MACOS_NOTARY_KEY_BASE64" | base64 -D > "$notary_key"
password="$(openssl rand -hex 24)"
security create-keychain -p "$password" "$keychain"
security set-keychain-settings -lut 21600 "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$certificate" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" \
  -T /usr/bin/codesign -T /usr/bin/security
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
security find-identity -v -p codesigning "$keychain" | grep -F -- "$MACOS_CODESIGN_IDENTITY" >/dev/null
xcrun notarytool store-credentials rusty-teams-release --key "$notary_key" \
  --key-id "$MACOS_NOTARY_KEY_ID" --issuer "$MACOS_NOTARY_ISSUER_ID" --keychain "$keychain"
printf 'identity=%s\nnotary_profile=rusty-teams-release\nkeychain=%s\n' \
  "$MACOS_CODESIGN_IDENTITY" "$keychain" >> "$GITHUB_OUTPUT"
