---
status: proposed
date: 2026-12-16
---

# ADR 0043: Sign in with Safari on macOS

## Context

A Mac may have only Safari installed. Safari has no Chromium debugging endpoint, and Safari WebDriver automation windows cannot be used for ordinary interactive sign-in.

## Decision

Use Apple Events to control dedicated single-tab Safari windows. Require the user to enable JavaScript from Apple Events and grant Automation permission. Check the Safari process and window identity, and restrict page scripts to Teams origins. Poll for realtime events and reinstall scripts after navigation because Apple Events do not support document-start injection.

## Consequences

- Safari uses the user's regular profile and stays visible. Its cookies and storage are shared with ordinary Safari browsing. Signing out of Rusty Teams does not sign out of Safari.
- Named account instances and personal Teams require Chromium or Firefox. Safari is blocked for those contexts until their identity can be verified safely.
- Realtime reconnection may have a short gap after navigation. Safari permissions and live sign-in require a graphical macOS test.
