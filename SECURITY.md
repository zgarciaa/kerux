# Security policy

## Supported versions

Kerux has no releases yet. Until v0.1, only the `main` branch is supported;
after it, the latest release.

## Reporting a vulnerability

Report it privately through GitHub:
[Security → Report a vulnerability](https://github.com/zgarciaa/kerux/security/advisories/new).
Do not open a public issue, pull request or discussion for it.

Include what you can: the affected version or commit, the platform, the
steps or a collection that reproduces it, and the impact you see. You should
get an answer within a week. Once a fix is ready, it is released and the
advisory is published, with credit to you unless you prefer otherwise.

## What is in scope

Kerux handles requests, responses and secrets on the user's machine. Of
particular interest:

- secrets (tokens, passwords, keys) reaching collection files, logs, history
  or anything else on disk outside the OS keychain;
- TLS verification that can be bypassed without the user asking for it;
- collection files, imports (Postman, cURL) or responses that crash the app,
  run code or read or write files they should not;
- any network call the app makes on its own.
