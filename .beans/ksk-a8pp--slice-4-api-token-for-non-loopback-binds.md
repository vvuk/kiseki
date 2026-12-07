---
# ksk-a8pp
title: 'Slice 4: API token for non-loopback binds'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:19:12Z
updated_at: 2026-12-07T20:02:25Z
parent: ksk-htax
blocked_by:
    - ksk-zj0g
---

docs/daemon-front-door-proposal.md section 3 (PROPOSED; decision 7). <data>/tokens (0600), kiseki-printer token add|list|remove, required on exposed binds (refuse to start without one), --require-token on loopback, cookie login for browsers, Bearer for others, re-read on change and SIGHUP, removed tokens close their connections; ErrorCode unauthorized; web login view. About 700 lines.

## Summary of Changes

Built on the simulator and the in-process servers (docs/daemon-front-door-proposal.md section 12):

- kiseki-printer `auth` module: `<data>/tokens` (0600, `NAME TOKEN`, 32 bytes of /dev/urandom as hex, written whole via a 0600 temp file and rename; group/other access, malformed lines, duplicates refused without ever naming a token), `Tokens` with a constant-time check and change detection (inode, size, mode, times).
- `kiseki-printer token add NAME | list | remove NAME` (token printed once on stdout); `--require-token`; a non-loopback `--listen` without a usable token refuses to start before bring-up; SIGHUP also re-reads the token file.
- server: every `/api/` path but `/api/auth`, `/api/login`, `/api/logout` needs Bearer or the `kiseki_token_<port>` cookie where required; a fixed 401 (new `ErrorCode::Unauthorized`) after at most the head, no upgrade, no body read; login sets `HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000` (no Secure: no TLS); Origin rule kept; watcher thread `api-tokens` re-reads within 1 s and closes connections of removed tokens; refusals logged at most once a minute, logins logged by name.
- kiseki-httpd: `PeekedHead` (bounded whole-head peek, cookies, Bearer), `reply_with`.
- kiseki-api: `AuthStatus`, `LoginRequest`, path constants, fixture.
- web: auth store, login form, logout button, `/api/auth` re-asked after a closed socket or a 401 upload; dev proxy for `/api`.
- Tests: tests/token.rs (7), unit tests in auth.rs, main.rs, kiseki-httpd; web auth, Login and view tests.
- Docs: front-door proposal section 12, user guide 06 (On the network: API tokens) and 02, status row, web/README.

## Fix round (review of 2026-12-07)

- `token add`/`remove` hold an exclusive lock on `<data>/.tokens.lock` for the whole read-modify-write (concurrent verbs keep every token; a removed token cannot come back).
- The whole head read has one 2 s deadline (peek plus the rest, the socket's read timeout included), so a refused or silent connection frees its place as documented.
- The revocation test wakes the watcher with a reload request instead of timing the 1 s poll.
- A token file that fails to parse keeps the tokens last read (logged once); only a mode error stops every token.
- A token file error also goes to the daemon's stderr once per change (the journal), not only the event log.
- The web asks for the login only on a `404`: a `5xx` or a failed request keeps the last status, shows "Cannot reach the daemon." and retries with the socket's backoff.
- The login form says in one line that without a token the page cannot stop the printer, and names the power switch and `kiseki-cli estop`.
- The cookie's name carries the bound port (`kiseki_token_<port>`).
- Shutdown's wake-up is a flag under the mutex (never lost); the revocation log counts one socket once.
- A token line must be 64 hex characters and a name may not look like one (a reversed line cannot load a secret as a name).
- Only a regular token file is opened (a FIFO is refused, not waited on).
- `PeekedHead::peek` waits on the socket's read timeout with one buffer, peeking only the bytes not looked at yet.
