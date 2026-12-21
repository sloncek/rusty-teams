<div align="center">
<img src="crates/app/assets/icon/teams-fast-256.png" alt="Rusty Teams logo" width="100">

# Rusty Teams — sloncek fork

An unofficial Rust desktop client for Microsoft Teams, with additional macOS sign-in and security work.

[Downloads](https://github.com/sloncek/rusty-teams/releases) · [Source project](https://github.com/danieldaeschle/rusty-teams) · [Security notes](#security) · [Build](#build-from-source)
</div>

## About this fork

This repository is a fork of [danieldaeschle/rusty-teams](https://github.com/danieldaeschle/rusty-teams). The original project provides the Rust desktop client, Teams integration, messaging, calling and platform support. Credit for the upstream application belongs to its maintainers and contributors.

This fork adds:

- An embedded WKWebView sign-in host for macOS work and school Teams accounts. It uses a separate WebKit profile and does not require Safari Apple Events automation.
- macOS profile removal and sign-in handling, with restrictions on navigation and script access.
- Security hardening for session handling, dependencies and build verification, plus tighter permissions and attribution in PR automation.
- Apple Silicon app and DMG packaging with verification, and documentation of security and CI reviews.

See [the security report](SECURITY_AUDIT_2026-12-15.md), [WebKit design](docs/decisions/0057-macos-webkit-sign-in.md) and [account design](docs/decisions/0030-accounts-run-side-by-side.md) for details. This branch incorporates upstream fixes for call audio, Bluetooth output changes, session renewal, cross-organization mentions and Chromium debugging-pipe isolation. Changes from upstream are integrated with the fork’s security and WebKit changes. This fork is independent of Microsoft and the upstream maintainers.

## Download and install

Use the [fork's GitHub Releases](https://github.com/sloncek/rusty-teams/releases). Choose an asset for your operating system and CPU. Availability depends on the release; check its attached files.

| Platform | Packages to look for |
| --- | --- |
| macOS 14+ / Apple Silicon | ARM64 DMG or app ZIP |
| Windows | x64 or ARM64 executable |
| Linux x86-64 | AppImage, deb, rpm, Flatpak, Arch package or tarball |

On macOS, open the DMG and drag Rusty Teams to Applications. Internal builds may be ad-hoc signed and are not Apple-notarized. macOS may block them. Verify the checksum and inspect the warning before deciding whether to allow the app in System Settings → Privacy & Security. No Apple Developer account is required to build an ad-hoc package.

If a SHA-256 file is attached, verify it before installing. On macOS use `shasum -a 256 FILE`; on Linux use `sha256sum FILE`; on Windows use `Get-FileHash FILE -Algorithm SHA256` in PowerShell. A checksum verifies file integrity against the published value and does not establish publisher identity.

## Sign in

On Apple Silicon, work and school accounts can use the embedded WebKit host without Safari automation. Complete Microsoft sign-in and MFA when prompted. Personal Teams and some identity-provider flows may require a supported external browser. Windows uses WebView2; Linux uses the configured browser transport.

Microsoft and your organization control access. Conditional Access, device compliance and embedded-browser restrictions can prevent sign-in. Contact your organization for an approved access method if blocked. The client cannot enroll a device or override these policies.

Guest organizations can be switched within an account where permitted. Independent accounts currently run in separate instances with `--account NAME`, using separate data directories. A single-window multi-account selector is not implemented.

## Features and limitations

The client includes chats, channels, notifications, search, calendar integration and native calling. Availability depends on the account and Microsoft service behavior. Audio and video were tested on the macOS WebKit build; other platforms and organizational policies require their own validation.

The upstream integration also includes camera cleanup, earlier microphone startup for unmuted meeting joins, and fixes for waking the hidden Teams view before sending pasted images. These changes still require platform-specific verification in this fork.

This is an unofficial client using Teams web services. Microsoft can change those services. Do not rely on it for regulated workflows without your organization's approval.

## Security

The app stores session data locally. Protect your user account and disk, and sign out when removing a profile. Separate profiles do not change the policies imposed by your organization.

Review [SECURITY.md](SECURITY.md) and the [fork's security tab](https://github.com/sloncek/rusty-teams/security) for reporting options. Avoid posting tokens, chat content or personal identifiers in public issues. Report sensitive findings privately through an available security channel.

## Build from source

Install the Rust toolchain and platform dependencies described in the [upstream build guide](https://github.com/danieldaeschle/rusty-teams#build-from-source). This checkout also contains platform scripts and CI configuration.

```bash
cargo run --release -p app
cargo run -p app -- --demo
```

On macOS, build and verify an Apple Silicon DMG with:

```bash
scripts/build-macos.sh crates/app teams
release_dir=target/aarch64-apple-darwin/release
bash scripts/package-macos-dmg.sh "$release_dir/Rusty Teams.app" "$release_dir/teams-macos-arm64.dmg"
bash scripts/macos/verify-dmg.sh "$release_dir/teams-macos-arm64.dmg"
```

Linux packaging lives in [packaging/linux](packaging/linux); Windows build scripts are in [scripts](scripts). The [build workflow](.github/workflows/build.yml) describes release packaging. Tests are defined in [test.yml](.github/workflows/test.yml).

## License and attribution

The project is distributed under the [MIT license](LICENSE). Upstream copyright and license notices are retained. The original source is [Rusty Teams by Daniel Daeschle and contributors](https://github.com/danieldaeschle/rusty-teams). Fork-specific changes are maintained in [sloncek/rusty-teams](https://github.com/sloncek/rusty-teams).
