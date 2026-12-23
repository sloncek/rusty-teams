---
status: proposed
date: 2026-12-22
---

# 0058: Windows Messenger uses an isolated WebView2 profile

## Context

Messenger is an optional tab alongside Teams. Windows already uses WebView2, but the Teams sign-in profile carries Microsoft session state and must not be shared with Messenger.

## Decision

Render the standalone Messenger site in a dedicated WebView2 environment. Store its profile under the current Rusty Teams account, organization and Teams user. The tab is only available in work Teams contexts, which supply all three identifiers. Do not enable Microsoft OS single sign-on or share the Teams WebView, cookies, scripts or bridges. Allow only HTTPS navigation to the Messenger site and the Facebook hosts required by its sign-in flow, including for embedded frames. Block downloads, external app launches and pop-up windows. Close the surface while screen sharing, retaining the account-scoped profile for reopening afterwards. Hide the native view while a Teams modal is open or the main window is hidden, without reloading Messenger when it becomes visible again.

Signing out of Rusty Teams removes the current account's Messenger profiles along with its local Teams data; profiles for other local accounts are untouched. On macOS, sign-out detaches their directory first, so retries to remove the persistent WebKit stores cannot touch a new profile.

On macOS and Windows, screen capture waits for the main window to close Messenger before capture starts. On macOS, this also precedes opening the system picker, which can begin capture before delivering its selected source. A main window already closed into the macOS tray has no surface to close. The pane stays closed while preparing or sharing; if the desktop does not acknowledge the request, capture does not start.

Demo mode shows an offline message instead of opening a Messenger view or accessing any Messenger profile. Normal work-account sessions continue to use their isolated native views.

## Consequences

Messenger keeps its own session across app restarts and account or organization changes cannot reuse another profile. The Messenger host allowlist is separate from the Microsoft allowlist and must be tested when either changes. The Messenger tab fails closed if WebView2 cannot enforce the navigation, download, external-app or pop-up policy; users must update the runtime and restart Rusty Teams. Real-account sign-in and MFA still require an authorized manual test.
