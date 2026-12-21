---
status: proposed
date: 2026-12-16
---

# 0057: Use a private WebKit host for macOS work sign-in

## Context

Safari automation requires a developer setting and shares the browser profile. A Mac with only Safari should be able to sign in to a work account without Apple Events.

## Decision

Run WKWebView in a child instance of the application so AppKit owns its main thread independently of GPUI. Exchange commands and events over private pipes. Use a separate persistent WebKit data store for each account profile. Restrict script execution and messages to Teams origins and the main frame, and limit top-level sign-in navigation to Microsoft identity hosts. Preserve the existing account identity check and narrowly scoped MSAL cookie handling.

Keep the existing browser path for personal Teams, whose cookie-only identity flow differs from work Teams. Unsupported identity-provider redirects are blocked and surfaced to the user. Guest sign-in recovery through the new host needs further work.

## Consequences

Work sign-in no longer needs Safari automation permission. Microsoft may restrict embedded sign-in under organizational policy. Live sign-in, MFA, session restoration and guest recovery require validation with an authorized account. Local ad-hoc builds do not provide Apple notarization.
