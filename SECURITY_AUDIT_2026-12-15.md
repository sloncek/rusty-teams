# Security audit

Date: 2026-12-15  
Repository: `sloncek/rusty-teams`  
Reviewed revision: `cd00fe0fa4b7b3e3b68cc0a2e02a7b8326938d6c`

## Scope

Targeted static review of MCP authorization and write review, local configuration installation, agent wakeups, release signing and GitHub Actions. A second independent AppSec review examined the original findings and identified two additional candidates. No runtime tests, dependency vulnerability scan or exploitation were performed. Findings require validation in the relevant deployment.

## Findings

### 1. Agent names are not authenticated during temporary write grants

**Severity — Medium, conditional.** A client that already holds the shared MCP bearer token can supply an agent name. Temporary grants compare that name with the granted name, and matching requests can bypass the usual review step. This matters when multiple clients share the token and the user expects a grant to apply to only one of them. With no grant and review enabled, the default review remains in effect.

Evidence — [write request](crates/mcp/src/tools.rs#L765-L767), [reaction request](crates/mcp/src/tools.rs#L896-L898), [grant comparison](crates/mcp/src/hub.rs#L395-L400), [direct delivery](crates/app/src/agent_direct.rs#L123-L150).

Recommendation — Bind grants to an authenticated client identity or independently scoped credential. If clients cannot be distinguished reliably, describe grants as shared among token holders and avoid promising per-agent isolation. Add a test covering two clients claiming the same name.

### 2. Configuration writes can follow pre-existing temporary-file symlinks

**Severity — Low, conditional.** The installer uses a predictable sibling temporary path and opens it with create and truncate. A local actor able to modify the configuration directory could redirect the write through a symlink. Practical impact depends on directory ownership and the privileges of the installer.

Evidence — [temporary path and backup](crates/mcp/src/install/file.rs#L23-L38), [file open and write](crates/mcp/src/install/file.rs#L46-L60).

Recommendation — Create a randomized temporary file exclusively in the destination directory, reject symlinks where appropriate, and atomically replace the destination. Apply equivalent protections to backups. Test pre-existing symlinks and concurrent writes.

### 3. Existing configuration permissions may expose the MCP bearer token

**Severity — Low, conditional.** Installed entries contain the bearer token. The writer initially requests restrictive Unix permissions for new temporary files but restores the existing destination's permissions before renaming. If the destination is readable by other local users, the token may become readable too. Access also depends on parent-directory permissions and platform ACLs.

Evidence — [bearer entry](crates/mcp/src/install/entry.rs#L13-L18), [serialized header](crates/mcp/src/install/entry.rs#L32-L36), [permission handling](crates/mcp/src/install/file.rs#L51-L60).

Recommendation — Warn about permissive destination permissions or securely restrict access with user awareness. Consider storing credentials separately where clients support it. Check backup permissions and Windows ACLs as well.

### 4. Pending direct writes may outlive permission revocation

**Severity — Medium, unconfirmed timing issue.** The MCP request records whether review is needed when the proposal is created. The direct-delivery path subsequently selects proposals marked direct and appears to deliver them without rechecking the current grant or policy. If permission is revoked or expires between those steps, a queued proposal may still be sent. The practical timing window and behavior after policy changes need an integration test.

Evidence — [initial decision](crates/mcp/src/tools.rs#L765-L767), [direct queue selection](crates/app-state/src/agent_api/mod.rs#L345-L365), [delivery](crates/app/src/agent_direct.rs#L97-L150), [grant revocation](crates/mcp/src/hub.rs#L379-L400).

Recommendation — Recheck current write access and review requirements immediately before delivery. Move proposals to review or discard them when authorization has changed. Test revocation and expiry while a proposal is queued.

### 5. Wakeup scheduling may cross client boundaries

**Severity — Medium, conditional and unconfirmed in integration.** The scheduler checks that a supplied session ID belongs to an application session. The execution path then uses that session and the supplied prompt. A client with the shared MCP token and knowledge of another session ID may be able to schedule work in that session. Impact depends on whether clients are mutually trusted and on the tools available to the resumed agent.

Evidence — [session check and scheduling](crates/mcp/src/hub.rs#L321-L339), [wakeup dispatch](crates/app-state/src/agents/runs/wakeups.rs#L123-L163).

Recommendation — Associate sessions and scheduled wakeups with an authenticated client identity. If shared-token clients are intentionally equally trusted, document that assumption. Test cross-client scheduling and cancellation with distinct client credentials.

## Hardening observations

- GitHub Actions references several actions by mutable version tags. Pin third-party actions to reviewed full commit SHAs and automate updates, especially in the release job with contents write access and signing credentials. See [release workflow](.github/workflows/build.yml#L216-L232) and [signing step](.github/workflows/build.yml#L334-L354). This is a supply-chain hardening recommendation; no compromised action was identified.
- Existing safeguards include [loopback binding](crates/mcp/src/server.rs#L42-L46), [host, origin and bearer checks](crates/mcp/src/auth.rs#L39-L71), and [Ed25519 update verification](crates/app-base/src/release_signature.rs#L47-L90). Keyless builds have different local staging behavior, as documented in that module.

## Priorities

1. Clarify the intended trust boundary for clients sharing a token, including grants and wakeups.
2. Test permission revocation and expiry before direct delivery, and cross-client wakeup scheduling. Resolve confirmed issues before enabling shared-client write access.
3. Harden temporary-file and backup creation, and test credential permissions.
4. Pin release workflow dependencies and run automated dependency auditing in CI.

## Disclosure

The repository is public. This report contains code references and defensive recommendations only. Follow [SECURITY.md](SECURITY.md) for private reporting of any confirmed upstream vulnerability.

## Supply-chain audit and remediation

The baseline `Cargo.lock` at the revision above was checked with `cargo-audit` 0.23.0 against [RustSec advisory-db](https://github.com/RustSec/advisory-db) commit `e6a4960f44887d97ef7978baf51dbfcb12c89ef2`. No target filters or ignored advisories were used. The baseline had 13 vulnerability matches, 12 unsound warnings and 15 unmaintained warnings. Matches indicate affected package versions, and do not establish that every affected function is reachable in this application.

| Package before update | RustSec advisories |
| --- | --- |
| libsqlite3-sys 0.35.0 | [0459](https://rustsec.org/advisories/RUSTSEC-2026-0459.html) |
| quick-xml 0.37.5 | [0194](https://rustsec.org/advisories/RUSTSEC-2026-0194.html), [0195](https://rustsec.org/advisories/RUSTSEC-2026-0195.html) |
| rmcp 3.5.1 | [0457](https://rustsec.org/advisories/RUSTSEC-2026-0457.html), [0461](https://rustsec.org/advisories/RUSTSEC-2026-0461.html), [0462](https://rustsec.org/advisories/RUSTSEC-2026-0462.html) |
| rustls-webpki 0.103.15 | [0382](https://rustsec.org/advisories/RUSTSEC-2026-0382.html) |
| serde_json 1.0.151 | [0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html), [0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html), [0659](https://rustsec.org/advisories/RUSTSEC-2026-0659.html) |
| url 2.5.8 | [0592](https://rustsec.org/advisories/RUSTSEC-2026-0592.html) |
| webpki-roots and webpki-root-certs 1.0.9 | [0381](https://rustsec.org/advisories/RUSTSEC-2026-0381.html), [0383](https://rustsec.org/advisories/RUSTSEC-2026-0383.html) |

The updated lockfile reports zero vulnerability matches against the same database. One unsound warning remains for transitive `glib` 0.18.5 ([RUSTSEC-2024-0429](https://rustsec.org/advisories/RUSTSEC-2024-0429.html)); addressing it requires a larger GTK dependency migration. Fifteen unmaintained warnings remain. These warnings and platform-specific reachability warrant follow-up.

The known malicious `arrayref` 0.3.10 release is described in [RUSTSEC-2026-0260](https://rustsec.org/advisories/RUSTSEC-2026-0260.html). The lockfile uses 0.3.9, which the advisory marks unaffected. The review found no confirmed backdoor. Advisory matching and targeted source inspection cannot establish the absence of unknown malicious code or verify every binary dependency.

The remediation pins SHA-256 digests for the reviewed WebRTC release archives, checks downloaded archives and extracted cache contents, pins the Linux LLVM installer digest, and removes the network fetch from the flake tag script. WebRTC digests were compared with the upstream release metadata. Custom WebRTC directories remain explicitly trusted inputs. Only the pinned release profile is supported by the verified downloader; `LK_DEBUG_WEBRTC=true` requires a separately reviewed digest or a trusted custom directory. Other mutable GitHub Action references still warrant pinning and provenance controls.

A read-only [dependency audit workflow](.github/workflows/security-audit.yml) runs on pull requests, main pushes and weekly. It verifies the pinned cargo-audit release before execution. The default audit fails on vulnerability matches and reports warnings separately.

## Application findings after remediation

- Findings 2 and 3 are mitigated by exclusive temporary creation, restrictive Unix permissions and rejection of unsafe existing backups. Windows ACL behavior still needs platform testing.
- Finding 4 is mitigated by rechecking policy and grants before dispatch. A short race remains between dispatch and network delivery.
- Findings 1 and 5 retain a shared-token trust boundary. The trust assumption is documented; separate authenticated client identities and per-client wakeup isolation remain future work. Only share the token with trusted clients.

## Verification

- `cargo test -p mcp --lib --locked` passed 61 tests on Linux.
- `cargo check -p chatsvc --locked`, four targeted CalDAV XML tests and all 537 chatsvc library tests passed on Linux.
- Four flake script tests and three isolated WebRTC verification tests passed. A Linux release archive passed digest and extracted-cache verification. That full verification took about three minutes in the test environment.
- The updated lockfile passed the vulnerability check against the same RustSec database. The remaining `glib` unsound warning and unmaintained warnings are described above.
- A full desktop build, Windows ACL tests and end-to-end network-delivery tests were not run locally.

## Apple Silicon deployment

The macOS CI job explicitly checks for an ARM64 runner and runs the MCP and chatsvc library tests alongside the app type check. The project targets macOS 14 or newer and pins the `mac-arm64-release` WebRTC archive. CI uses hosted Apple Silicon hardware and does not establish M6-specific runtime compatibility. Test microphone, camera, screen sharing, Keychain prompts and inherited filesystem ACLs on the intended Mac before relying on them. The MCP bearer token is stored in configuration and SQLite metadata, so keep those files private.
