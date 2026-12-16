# macOS releases

The build produces an Apple Silicon `.app`, ZIP and compressed DMG. The DMG
contains `Rusty Teams.app` and a link to Applications. The minimum macOS
version is 14. The DMG check mounts the image read-only and verifies the bundle,
architecture and code signature.

## Test locally

On an Apple Silicon Mac with Xcode Command Line Tools and Rust installed, run
from the repository root:

```bash
scripts/build-macos.sh crates/app teams
release_dir=target/aarch64-apple-darwin/release
bash scripts/package-macos-dmg.sh "$release_dir/Rusty Teams.app" "$release_dir/teams-macos-arm64.dmg"
bash scripts/macos/verify-dmg.sh "$release_dir/teams-macos-arm64.dmg"
```

Without Apple credentials the application is ad-hoc signed. This is suitable
for local testing. macOS Gatekeeper may warn when a downloaded copy is opened.

## GitHub Actions

Pull requests changing the packaging files run the read-only **macOS DMG check**
and upload an ad-hoc DMG as an Actions artifact. The existing **Build** workflow
also uploads the ZIP and DMG. A new `v*` tag publishes both with the other
platform assets. The release step requires the macOS DMG to be present.

Create a version tag only after the release commit and its CI have been reviewed:

```bash
git switch main
git pull --ff-only origin main
git tag vX.Y.Z
git push origin vX.Y.Z
```

Replace `X.Y.Z` with the intended unused version. The tag starts the full
multi-platform release workflow.

## Developer ID signing and notarization

For distribution outside local testing, configure a Developer ID Application
certificate with its private key and an App Store Connect **Team API key**
authorized for notarization. Individual API keys are not supported by this
configuration. Add these repository Actions secrets:

| Secret | Value |
|---|---|
| `MACOS_CERTIFICATE_P12_BASE64` | Base64-encoded password-protected `.p12` export |
| `MACOS_CERTIFICATE_PASSWORD` | Password for the `.p12` |
| `MACOS_NOTARY_KEY_BASE64` | Base64-encoded App Store Connect `.p8` key |
| `MACOS_NOTARY_KEY_ID` | API key ID |
| `MACOS_NOTARY_ISSUER_ID` | API issuer ID |

Set repository Actions variable `MACOS_CODESIGN_IDENTITY` to the exact
`Developer ID Application: …` identity. Stable tags require signing by default.
Prerelease tags may use ad-hoc signing with a warning. Set
`MACOS_REQUIRE_SIGNING` to `true` to require signing for all tags, or `false`
for internal ad-hoc releases. A partially configured signing setup fails. Keep
the keys in GitHub Secrets and never commit them.

For configured releases, the workflow signs and notarizes the app, staples its
ticket, then signs and notarizes the DMG and staples its ticket. Temporary
credentials are removed from the runner after the job. See Apple's
[notarization documentation](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution).
