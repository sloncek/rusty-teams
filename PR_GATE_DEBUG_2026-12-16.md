# PR gate debug — 2026-12-16

## Scope and evidence

PR #1 was open and ready for review at head `d0ff578fe0c286401672b33b7cc01e2b995dab6f`. The base branch is `main`.

- [Legacy run](https://github.com/sloncek/rusty-teams/actions/runs/49736827037) used `pull_request_target`, ended in `startup_failure`, and returned zero jobs. No test or script ran in that attempt.
- [Replacement run](https://github.com/sloncek/rusty-teams/actions/runs/49736831100) used `pull_request`, completed successfully, and had a successful `Ready for review` job.
- The replacement job log says the gate was skipped for a closed, exempt or draft PR. The PR is open, not a draft, and has `author_association=OWNER`; the existing exemption rule explains the skip. A green check here does not prove that the PR body passed all readiness rules.
- The workflow on `main` still declares `pull_request_target`. GitHub runs that event from the base branch, so the old run can continue to appear while this PR is open.
- [GitHub's security documentation](https://docs.github.com/en/actions/reference/security/securely-using-pull_request_target) describes default blocking of `pull_request_target` for affected public repositories. This is consistent with the observed startup failures. The integration could not retrieve a check-suite annotation or the applicable Actions event policy, so the exact policy decision remains unconfirmed.
- Branch protection settings returned HTTP 403 to the integration. No conclusion was drawn about the repository's required check configuration.

## Remediation

Use a read-only `pull_request` workflow for the readiness check. Keep write operations in a separate default-branch `workflow_run` workflow that validates the source workflow, current head and repository before using PR metadata. Never execute PR code or downloaded artifacts with the write token. The default-branch automation also handles issue events and manual sweeps.

The old target workflow cannot be removed from the base branch by changing this PR alone. Once merged, verify a fresh PR event and the privileged automation. Confirm required checks refer to `Ready for review` and the desired test jobs. Do not globally enable elevated fork permissions to suppress the old startup failure.

## Verification and limitations

The replacement gate and Rust dependency audit passed on the recorded head. The full test matrix was still running when this report was written. Readiness rules are intentionally skipped for owners, members, collaborators, bots and the explicit skip label. Run the rules directly when validating an exempt PR. The new privileged automation is not live until its workflow is on the default branch. A workflow_run can follow a failed run as well as a successful one, so the automation recomputes readiness from current GitHub metadata.

## Independent review and follow-up

CI and security reviewers confirmed the evidence and recommended separating read-only checks from privileged writes, checking the source and current head, and verifying the new automation after merge. The workflow now uses a read-only token for PR checks. The privileged workflow checks out the default branch only and never consumes PR artifacts.

For PRs missing from the workflow-run association, the automation queries open PRs by head repository and branch and verifies the current SHA and base repository. Regression tests cover the fallback and stale heads. A short race remains between the final SHA check and GitHub label/comment writes.

The readiness rules were also evaluated directly against PR #1 with the reviewed script and current PR metadata, bypassing the owner exemption for this local check. The result was an empty list of missing requirements. The read-only workflow still follows the existing exemption policy.

A read-only PR workflow can be modified by a PR author. Protect workflow and gate-script changes with required human review where branch protection permits. The exact branch protection settings were unavailable to the integration.
