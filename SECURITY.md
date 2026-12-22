# Security

## Report a vulnerability

Report it privately: [Security > Report a vulnerability](https://github.com/danieldaeschle/rusty-teams/security/advisories/new).

Do not open a public issue or pull request for it before a fix is released.

| Include | Example |
|---|---|
| Version and OS | `0.9.0 on Linux` |
| What an attacker can do | Read the session token, run a command |
| Who can trigger it | Anyone who can message the victim |
| Steps or proof | `file:line`, a crafted message, a log excerpt without real tokens |

No real account data in the report: no tokens, chats, names or ids.

## Supported versions

Only the latest release gets security fixes.

## Verify a download

Every release asset is built by `.github/workflows/build.yml` from the tagged commit. The release job signs a build provenance attestation for each asset and lists all assets in `SHA256SUMS`.

Check that a file came from this repository's workflow, unchanged:

```bash
gh attestation verify rusty-teams-<version>-windows-amd64.exe --repo sloncek/rusty-teams
```

The output names the workflow, the tag and the commit. The same works on an installed `teams.exe`, which is the release file as downloaded or as the self-update installed it. For the release packages (AppImage, deb, rpm, `.flatpak`, `.pkg.tar.zst`), verify the downloaded package file; files unpacked from it are not release assets. Builds from source, such as the Nix flake or a distribution repository, are not release assets and cannot be verified this way.

Check against the checksum list, from the folder with the downloaded files:

```bash
sha256sum -c SHA256SUMS --ignore-missing
```

Releases up to 0.10.1 have neither.

A stable fork release also signs the Windows and Linux update binaries. The `.sig` file verifies the binary and the `.tag.sig` file binds it to the release tag. The updater checks both again before installing the verified bytes and rejects older releases or pre-releases on the stable channel. Accounts sharing an install use a filesystem lock to keep staging, verification, installation and rollback from overlapping.

The updater writes the verified executable beside the installed executable, not inside the staging directory. Self-update refuses directories with shared write access or permissions it cannot verify. It does not install unsigned staged debug symbols. Previously staged files without a version signature must be downloaded again. Builds without a verification key cannot self-update; install a signed release manually to start receiving automatic updates. Run local Windows builds directly rather than placing them in the release staging directory.
