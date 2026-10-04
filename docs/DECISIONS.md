# Decisions

A short running log of design decisions, newest last. Read it before starting
a new feature and reuse what is here instead of inventing a second way.

## Scope after 2.0 (2026-10-05)

Accepted, in this order (shortest work first): mail inbox, Redis/Valkey
engine, linking apps to databases, log viewer, virtual hosts, project
export/import, multiple PHP versions. Dropped: local HTTPS CA, Apache proxy
for Node apps, one-click WordPress/Laravel.

## Mail inbox (2026-10-05)

1. **One tool reads mail.** `mail/lamppost-mail` (Python, standard library)
   does all parsing; `lamppost mail ...` and the dashboard page both call it,
   the page with `--json`. No MIME parser in PHP.
2. **Dashboard pages find the prefix from their own path**
   (`dirname(__DIR__, 2)`), so they run in a throw-away prefix for tests.
3. **Dashboard pages call LAMPPost tools without a shell**: `proc_open` with
   an argument array, every argument validated first. Ids are file names
   matched against a fixed pattern, never paths.
4. **Untrusted HTML** is only ever shown in a sandboxed frame from its own
   address, with `Content-Security-Policy: sandbox ...; default-src 'none'`.
   The page itself is built with `textContent` and a nonce-only CSP.
5. **Anything in the dashboard that changes something** is a POST with the
   token from `mail/web-token` (0600), checks `Sec-Fetch-Site`/`Origin`, and
   every dashboard page with private data refuses foreign host names
   (`localhost`, `*.localhost`, `127.0.0.1`, `[::1]` only).
6. **Deleting mail is permanent** (no trash): caught mail is test data.
7. **Polling outside the panel follows Config › Power** by asking a tool:
   `lamppost mail status --json` returns `interval` (5 s, or 20 s when saving
   power). The battery rule is the panel's (`panel/src/power.rs`), repeated
   in `lamppost-mail`; `LAMPPOST_POWER=battery|ac` overrides it in both.
   Pages poll only while their tab is visible.
8. **Private by default**: files that can hold secrets are created 0600 in
   0700 folders; an update tightens what an older release left open.
9. **Tests** are shell scripts in `tests/`, run by `make test` and by CI on
   Fedora, Debian and Ubuntu containers. They use a temporary prefix and
   ports above 1024, and switch to `nobody` when started as root.
