# Security audit

Date: 2026-12-15  
Repository: `sloncek/rusty-teams`  
Reviewed revision: `cd00fe0fa4b7b3e3b68cc0a2e02a7b8326938d6c`

## Scope

Targeted static review of MCP authorization and write review, local configuration installation, release signing and GitHub Actions. No runtime tests, dependency vulnerability scan or exploitation were performed. Findings require validation in the relevant deployment.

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

## Hardening observations

- GitHub Actions references several actions by mutable version tags. Pin third-party actions to reviewed full commit SHAs and automate updates, especially in the release job with contents write access and signing credentials. See [release workflow](.github/workflows/build.yml#L216-L232) and [signing step](.github/workflows/build.yml#L334-L354). This is a supply-chain hardening recommendation; no compromised action was identified.
- Existing safeguards include [loopback binding](crates/mcp/src/server.rs#L42-L46), [host, origin and bearer checks](crates/mcp/src/auth.rs#L39-L71), and [Ed25519 update verification](crates/app-base/src/release_signature.rs#L47-L90). Keyless builds have different local staging behavior, as documented in that module.

## Priorities

1. Clarify the intended trust boundary for clients sharing a token and address grant isolation if required.
2. Harden temporary-file and backup creation, and test credential permissions.
3. Pin release workflow dependencies and run automated dependency auditing in CI.

## Disclosure

The repository is public. This report contains code references and defensive recommendations only. Follow [SECURITY.md](SECURITY.md) for private reporting of any confirmed upstream vulnerability.
