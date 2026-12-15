# Daemon front door: token, monitor stream, control page: proposal

Status: **design accepted**; the token (section 3, slice 4 of section 9,
ksk-a8pp) is built on the simulator and the in-process servers (section
12), the monitor proxy (section 4, slice 5, ksk-nqme) on in-process
servers with a stub and the real monitor's web server (section 13), and
the control page gaps (section 5, slice 6, ksk-rzgh) built on the
simulator (section 14). Decisions 7 and 8 were DECIDED by the user on
2026-12-06 (section 10); everything else here is PROPOSED. The main subject of slice 4 is the remote API object
model, in [api-object-model-proposal.md](api-object-model-proposal.md);
this document covers the rest of the slice and comes after it in the
slice plan (section 9).

Sources: [daemon-proposal.md](daemon-proposal.md) sections 4, 9, 10
(decisions 5 and 8), 12, 15; [monitor.md](monitor.md);
`crates/kiseki-printer/src/server.rs` (listeners, `own_origins`,
`origin_allowed`, `upload`), `crates/kiseki-printer/src/main.rs`
(`--listen`, `--allow-origin`, `--no-listen`), `crates/kiseki-httpd`,
`crates/kiseki-monitor/src/web.rs`, `crates/kiseki-cli/src/client.rs`,
`web/src/routes/Control.svelte`, `web/src/lib/control/view.svelte.ts`,
`web/src/lib/monitor/feed.ts`.

## 1. What exists today

| piece | as built |
|---|---|
| TCP port | `--listen ADDR:PORT`, default `127.0.0.1:8780`; serves `/api/ws` (WebSocket), `PUT /api/files/NAME` (upload), static files of the web app; `--no-listen` leaves the Unix socket alone |
| Origin rule | WebSocket and upload refuse a browser `Origin` that is not the address this connection reached (plus loopback spellings) or one given with `--allow-origin`; no `Origin` (not a browser) is accepted |
| non-loopback bind | allowed, prints "reachable from the network and has no authentication" |
| Unix socket | mode 0600 in `$XDG_RUNTIME_DIR`; `ks` reaches the daemon only through it |
| monitor | `kiseki-monitor --web` on its own port (default `127.0.0.1:8765`): `/ws` (no Origin check, read-only), `/history`, the same static web app; the Monitor page connects to the server that served it |

## 2. Threat model (stated by the user, 2026-12-06)

The daemon runs only inside a trusted intranet. There is no TLS, and
none is planned in the daemon. No client on the network is assumed to
be hostile. The token stops **accidents and casual access**: a page or
script aimed at the wrong printer, another person on the network
opening the printer's address. It does **not** stop someone who can see
LAN traffic (the token travels in clear text) or a hostile device on
the network. Where that matters, keep the daemon on loopback and reach
it through `ssh -L` or a TLS reverse proxy on the printer host (then
`--require-token`, section 3).

Safety: on an exposed bind, a client without a token can neither heat
nor move nor read state. Device-side thermal limits, the host-loss
timeout and the physical power switch are unchanged and are what make
the printer safe. A missing or failed daemon is covered by them, not by
anything here.

## 3. Token (DECIDED 2026-12-06, decision 7)

Simplest design that does the job: no scopes, no rate limiting, no
expiry.

| aspect | proposal |
|---|---|
| where | `<data>/tokens` (the daemon's data directory), one `NAME TOKEN` per line, mode 0600; a file readable by group or others is refused with a message (as ssh does) |
| create, list, remove | `ks-printer token add --config CONFIG NAME` (32 random bytes, printed once), `ks-printer token list --config CONFIG` (names only), `ks-printer token remove --config CONFIG NAME`; one-shot subcommands with the daemon's config and `--data`, working on the file whether or not the daemon runs |
| several tokens | named, one per device or person, so one can be removed alone; the name appears in the log |
| when required | on every TCP request when the listener is bound to a non-loopback address (also requests arriving from 127.0.0.1 on a wildcard bind, so a local proxy cannot bypass it); on a loopback bind only with `--require-token`; never on the Unix socket (its file mode is the guard) |
| no token configured | a non-loopback bind with an empty or missing token file **refuses to start**: "no API tokens: create one with `ks-printer token add NAME`" (as written then; today `ks-printer token add --config CONFIG NAME`) |
| browsers | `POST /api/login` with the token in the body (Origin rule applied) answers `204` and sets `kiseki_token_<port>=<token>; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000` (the port: a browser scopes a cookie by host, not port, so two daemons on one host must not share one); `POST /api/logout` clears it; `GET /api/auth` says `{required, ok, name}`. The cookie goes with the WebSocket handshake, uploads and the monitor paths alike; page script never holds the token |
| other clients | `Authorization: Bearer <token>` on any request, the WebSocket handshake included |
| what is open without a token | static files of the web app (they hold no printer data) and the three `/api/auth`, `/api/login`, `/api/logout` paths; everything else answers `401` with an API error of the new code `unauthorized`; a WebSocket handshake is refused before the upgrade |
| Origin rule | unchanged and still applied: `SameSite` counts every port of the same host as the same site, so the Origin check is what keeps a page served by another program on the printer host out |
| compare | constant time (it costs nothing) |
| log | `info` event "token NAME logged in from ADDR"; a refused token: one `warn` event per minute at most, never the value |
| change, revoke | the server re-reads the file when its modification time or size changes (looked at once a second) and on `SIGHUP`; every connection authenticated with a removed token is closed (the server's closer registry gains the token name) within about a second |

Rejected ways for a browser to present the token: a query parameter
(ends up in logs and browser history), auth in the first WebSocket
message (does not cover uploads or the monitor's `/history`), a
WebSocket subprotocol header (WebSocket only).

**No emergency stop without a token** (PROPOSED): on a trusted network
it would only add a way for any device to end a print. Token holders,
loopback, the Unix socket (whose overflow path always takes an `estop`),
`SIGUSR1` and the power switch remain.

**`ks`** stays a Unix-socket client (remote use: ssh). A TCP
transport with a token can be added later if asked; nothing here
prevents it.

## 4. The monitor's stream through the daemon's port (DECIDED 2026-12-06, decision 8: option a)

> Superseded by the user on 2026-12-11: the feed moves into
> the daemon (option c), `docs/monitor-in-daemon-proposal.md` (DECIDED 2026-12-11).
> Its slice 2 (K-668) built that and removed the proxy: this section and
> section 13 are history; `proxy.rs`, `monitor_proxy.rs`, `--monitor` and
> `--no-monitor` are gone (`docs/monitor.md` "The feed in the daemon").

The OPEN question of daemon-proposal section 4 ("proxy or attach").

| option | what | for | against |
|---|---|---|---|
| **(a) reverse proxy** | the daemon forwards `/monitor/ws` and `/monitor/history` to a running `kiseki-monitor --web` on loopback | keeps the 2026-11-28 decision exactly (separate tool, host renders nothing); the daemon holds no history; the tap untouched; the monitor can crash or restart alone | a second process to run (a second systemd unit); one more hop |
| (b) spawn and supervise | the daemon starts the monitor and restarts it | one command to start | process supervision in the daemon, which systemd does better; still two processes |
| (c) link the feed as a library | the daemon reads the tap in-process and serves `/ws` itself | one process | the monitor's history (about 65 MB after 2 hours, monitor.md) and its thinning in the daemon's address space next to the planner; reverses the 2026-11-28 decision; two readers of the tap to keep in step |

**DECIDED (a).** How it works:

* `--monitor ADDR` (default `127.0.0.1:8765`, `--no-monitor` turns it
  off). The daemon checks Origin and token, reads the request head
  (16 KiB at most), drops `Cookie` and `Authorization`, rewrites
  `/monitor/ws` to `/ws` and `/monitor/history` to `/history`, connects
  to the monitor (1 s timeout), writes the head and then copies bytes
  both ways until either side closes. No WebSocket parsing: after the
  head it is a byte pipe.
* Server layer only: plain OS threads (two per proxied connection),
  real time, never participants of the clock, never touch the machine.
  They count against the 64 connections; at most 8 proxied at once
  (the tap's own client bound), one more answers `503`.
* `kiseki-monitor` also answers `/monitor/ws` and `/monitor/history`
  (aliases), so the Monitor page uses one path whichever server served
  it.
* **Monitor absent:** `502` with `{code: "io", message: "kiseki-monitor
  is not running at 127.0.0.1:8765 (start it with kiseki-monitor
  --web)"}`; the Monitor page shows that and keeps retrying with its
  existing backoff.
* The same token covers it; a removed token closes proxied connections
  too.
* The monitor's own port and the tap stay on loopback; their warnings
  for a non-loopback bind are unchanged.

## 5. Control page: what is there and what is missing

Today's `#/control` (`Control.svelte`, `view.svelte.ts`) already has:
state, positions, heater and fan readings, emergency stop, enable,
**home (all axes only)**, release, recover, reconnect, abort, config
reload, job progress with pause/resume/cancel, the live G-code offset,
exclude object on a plate view, **files (list, upload, delete, print,
refresh)**, the shared console and the event log. The calibration page
has the eddy probe procedure.

| wanted | page today | API today | missing |
|---|---|---|---|
| jog | nothing | `machine.force_move` (ignores limits, unhomes moved axes: a calibration tool); console `G91`/`G1` changes the console interpreter's modal state that every client shares | new `machine.jog {x?, y?, z?, e?, speed?}` (queued): a relative move in machine coordinates, only on homed axes and inside the limits (refused, nothing sent, otherwise), E only when the machine's extrude rules allow it, the console's modal state untouched. Page: step 0.1/1/10/50 mm, XY pad, Z, extrude/retract |
| homing | "Home" (all) | `machine.home {axes}` | per-axis buttons; page only |
| temperatures | readings | console `M104`/`M140`/`SET_HEATER_TEMPERATURE`, `TURN_OFF_HEATERS` | typed `heater.set_target {heater, target}` (the name extensions-proposal 3.1 already uses; refused above `max_target`) and `heater.off_all`; page: target input per heater, off, all off |
| fans | readings | console `M106`/`SET_FAN` | typed `fan.set {fan, duty}`; page: a slider per settable fan |
| files | list, upload, delete, print | `files.list`, `files.delete`, `PUT` | `GET /api/files/NAME` (download), small |
| macros | nothing | `macros.list` | visible macros as buttons with a parameter form, run through `gcode.run`; page only |

Behaviour by daemon state (the page enables a control from
`daemon.summary`; the daemon stays the authority and its refusal is
shown, as today):

| control | idle | printing / paused | faulted | estop latched | no-device, config-error, connecting |
|---|---|---|---|---|---|
| jog, home | yes (homed axes for jog) | no (moves are refused during a job; jogging while paused: OPEN) | no | no | no |
| heater target, fan | yes | yes, through the console injection path (the allow-list already takes heater and fan changes; to change to an action path apart from the job, decided 2026-12-12 and not built, K-682, [explicit-actions-proposal.md](explicit-actions-proposal.md)) | no | no | no |
| all off | idle only: nothing running, no eddy calibration session (as built, user decision 2026-12-07; section 14) | no | no (a fault turns every heater off) | no | no |
| files: upload, delete | yes | yes, not the running job's file (existing rule) | yes | yes | yes |
| print | yes | no | no | no | no |
| macros | yes | refused unless the macro is on the allow-list (existing rule) | no | no | no |
| emergency stop | always | always | always | always | always |

## 6. Behaviour on fault, restart and token change

| event | behaviour |
|---|---|
| machine fault, estop | as today; the token and proxy are unaffected |
| daemon restart | connections close; a browser keeps its cookie and reconnects without logging in again (the cookie is the token, checked against the file at each connection) |
| monitor restart | proxied connections close; the page reconnects to the daemon, which answers `502` until the monitor is back |
| token file edited | re-read within about a second or at `SIGHUP`; removed tokens' connections closed; new tokens usable at once |
| token file made group- or world-readable | refused at the next read: every token stops working until the mode is fixed (logged as an `error` event); at start the daemon refuses to start |
| removed token, live connection | closed; the page sees `401` on reconnect and shows the login form |

## 7. Testing

* **Real sockets** (`kiseki-printer/tests/server.rs`, short): exposed
  bind without tokens refuses to start; `401` without a token on
  `/api/ws`, `PUT`, `/monitor/*`; static files served without one;
  login sets the cookie, the cookie opens the WebSocket; Bearer works;
  a wrong Origin is still refused with a valid token; removing a token
  from the file closes its open WebSocket within 2 s; a group-readable
  file is refused; loopback bind needs nothing unless `--require-token`.
* **Proxy:** a stub monitor (a `kiseki-httpd` server in the test):
  bytes pass both ways, `Cookie` and `Authorization` are not forwarded,
  the path is rewritten; monitor absent gives `502`; the ninth proxied
  connection `503`. One test against a real `kiseki-monitor --replay`
  serving a sample recording.
* **Virtual time** (`kiseki-printer/tests/integration/daemon.rs`): `machine.jog`
  inside limits, outside (refused, nothing moved), unhomed axis
  refused, the console's G90/G91 state unchanged after a jog;
  `heater.set_target` above `max_target` refused, during a print taken
  through the injection path; `fan.set`; `heater.off_all` only while idle.
* **`web/`** (vitest): login flow (`/api/auth` then login, `401`
  handling), the control enable rules per summary, the Monitor page's
  `502` banner.

Hardware (future hwtest beans, not created now): a browser on the LAN
logs in and drives the SKR printer host; two browsers on the Monitor
page through the daemon during a print on the Pi, with the tap's
`hold_max_us` and the queue minima unchanged against no proxied client.

## 8. Costs

Host only; no flash, no device RAM, no wire change to devices. Token:
one file read at start and on change, a string compare per request.
Proxy: two threads and two sockets per proxied connection; the feed is
about 20 snapshots per second of a few KB per client plus a backlog of
up to about 9 MB at connect (monitor.md); CPU on a Pi not measured
(hwtest above). Control page methods: no new threads; jog is one queued
move.

## 9. Slice plan for all of slice 4

In order; each is one branch that lands on its own. Neighbours mostly
touch the same files (`kiseki-api` and its fixture, `server.rs`,
`web/src/lib/api`), so they go one after another, except where the
note below the table says otherwise.

| # | slice | crates | size | bean |
|---|---|---|---|---|
| 0 | **OM0** macro names renamed to the model's paths, derived from the toolhead shape ([api-object-model-proposal.md](api-object-model-proposal.md) 7.2) | `kiseki-config`, `kiseki-gcode`, shipped configs, `docs/user/09-macros.md` | about 300 | ksk-tumg |
| 1 | **OM1** object model and reads (same doc, section 10) | `kiseki-api`, `kiseki-printer` core, `kiseki-machine` (look readings), `kiseki-config` (name check) | about 1600 | ksk-sg3o |
| 2 | **OM1b** macros read the model through its schema | `kiseki-config`, `kiseki-gcode`, `kiseki-printer` | about 750 | ksk-sfui |
| 3 | **OM2** web pages and CLI on objects | `web/`, `kiseki-cli` | about 800 | ksk-zj0g |
| 4 | **Token** (section 3) | `kiseki-printer` server and main (`token` subcommand), `kiseki-api` (`unauthorized`), `web/` (login view) | about 700 | ksk-a8pp |
| 5 | **Front door** (section 4) | `kiseki-printer` server, `kiseki-monitor` web (aliases), `web/` (feed path, banner), docs (systemd unit example) | about 450 | ksk-nqme |
| 6 | **Control page gaps** (section 5) | `kiseki-api` (`machine.jog`, `heater.set_target`, `heater.off_all`, `fan.set`, download), `kiseki-printer` core and server, `web/` | about 1000 | ksk-rzgh |

OM0 is independent of the API and can land first while OM1 is built.
OM1b and OM2 both start from OM1 and touch different crates
(`kiseki-config`/`kiseki-gcode` against `web/`/`kiseki-cli`), so they
can run side by side. Slice 6 can run beside slice 5 (core and the
Control page against the server and the Monitor page) if the
`kiseki-api` fixture conflict is accepted at rebase. OM3 (extension
objects) waits for the extension host work. Total about 5600 lines.

## 10. Decisions (DECIDED by the user, 2026-12-06)

Numbers 1 to 6 are in
[api-object-model-proposal.md](api-object-model-proposal.md) section 11.

7. **Token.** DECIDED (a): named tokens in a 0600 file under the data
   directory, managed by `ks-printer token add|list|remove`;
   required on every TCP request of a non-loopback bind (the daemon
   refuses to start without one), optional on loopback
   (`--require-token`), never on the Unix socket; browsers log in once
   and hold an `HttpOnly`, `SameSite=Strict` cookie, other clients send
   `Authorization: Bearer`.
8. **The monitor's stream on the daemon's port.** DECIDED (a): the
   daemon reverse-proxies `/monitor/ws` and `/monitor/history` to a
   running `kiseki-monitor --web` on loopback, `502` when it is absent.

## 11. Where this differs from older text

| older text | this proposal |
|---|---|
| daemon-proposal section 4: the monitor page takes the monitor's address from a setting (default same host, port 8765) | the page uses `/monitor/ws` on whichever server served it; the daemon proxies |
| daemon-proposal section 4 / decision 8: tokens for LAN use in slice 4, mechanism not designed | section 3 |
| daemon-proposal section 9, slice 4 row: about 2500 lines in `kiseki-daemon`, `kiseki-httpd`, `kiseki-monitor`, `web/` | about 5600 over seven slices, with the object model first |
| monitor.md: `/ws` and `/history` | unchanged, plus the `/monitor/` aliases |

## 12. As built: the token (2026-12-07, ksk-a8pp)

Code: `crates/kiseki-printer/src/auth.rs` (the file, the verbs,
`Tokens`), `crates/kiseki-printer/src/server.rs` (`HttpAuth`, the three
auth paths, the watcher thread `api-tokens`, the closer registry with token
names), `crates/kiseki-printer/src/main.rs` (`--require-token`, the
`token` subcommand, the start check, SIGHUP), `kiseki-httpd`
(`PeekedHead`: the whole request head peeked without consuming it, cookies
and Bearer; `reply_with` for `Set-Cookie`), `kiseki-api` (`ErrorCode::
Unauthorized`, `AUTH_PATH`, `LOGIN_PATH`, `LOGOUT_PATH`, `TOKEN_COOKIE`,
`AuthStatus`, `LoginRequest`, in the fixture), `web/src/lib/auth.svelte.ts`,
`web/src/lib/Login.svelte`, the app shell. User guide:
[user/06-running-kiseki.md](user/06-running-kiseki.md) "On the network:
API tokens".

As section 3, with these details:

| aspect | as built |
|---|---|
| token | 32 bytes read from `/dev/urandom`, 64 lowercase hex characters; printed once on stdout by `token add` (the note on stderr does not repeat it) |
| file | `<data>/tokens`, a comment line then `NAME TOKEN` per line; written whole (a 0600 file beside it, renamed into place; the data directory created 0700 if missing); a token is exactly 64 hex characters (what `token add` prints) and a name is 1 to 64 of `A-Z a-z 0-9 . _ -` but not a token's shape (64 hex characters: a reversed `TOKEN NAME` line cannot load as a name and put a secret in the log); a malformed line, a name twice, a file over 64 KiB or one group or others may access is refused, with a message naming the line and never a token. Only a regular file is opened (a FIFO there is refused, not waited on). `token add` and `token remove` refuse a refused file too (they do not fix its mode) and hold an exclusive lock on `.<data>/tokens.lock` for the whole read-modify-write, so two verbs at once cannot lose an update or write a removed token back |
| `token` verbs | `ks-printer token add --config CONFIG NAME` / `token list CONFIG` / `token remove CONFIG NAME`, each with `[--data DIR]`; the config is not loaded (only its file name, for the default data directory); exit 0, 1 on an error, 64 on a usage error; `add` refuses an existing name (remove it first) |
| when required | the TCP port's bound address is not loopback (`0.0.0.0`, `::`, a LAN address), or `--require-token` (daemon only); the start check runs before the daemon spawns (no bring-up), on the address as given (resolved), and `server::start` checks the bound address again. A one-shot with `--listen` off loopback follows the same rule on its data directory (a private temporary one has no tokens); never with `--disable-web-auth` (daemon only; the listen address is not changed, the Origin rule off too, a warning at start; K-759 renamed it from `--disable-web-auth-token` and dropped the `0.0.0.0` default; a bare-IP `--listen` takes port 8780) |
| what needs it | every path under `/api/` but `/api/auth`, `/api/login`, `/api/logout`. Everything else is the web app's files (or `404`), served without a token |
| the check | once per connection, on its request head (at most 16 KiB, one 2 s deadline for the whole head read): `Authorization: Bearer` first, then the `kiseki_token_<port>` cookie, compared in constant time against every token (no early exit). The messages of an open WebSocket are not checked again, so an authenticated client's `estop` costs nothing more than before |
| refused | a fixed `401 Unauthorized` with `WWW-Authenticate: Bearer realm="kiseki"` and a fixed `{code: "unauthorized", ...}` body, after reading at most the request head: no WebSocket upgrade (the core never sees the connection), no upload body read, no per-request allocation beyond the head buffer. A refused connection holds one of the 64 connection places for at most the 2 s head wait: the peek and the rest of the head read share one deadline, so the socket's own 5 s read timeout does not extend it. A connection that sends nothing is served (or refused) within the same deadline |
| login | `POST /api/login`, body `{"token": "..."}` of at most 1 KiB with a `Content-Length` (`413` otherwise, unread), the Origin rule (`403`); `204` and `Set-Cookie: kiseki_token_<port>=<token>; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000` (the name carries the bound port, so two daemons on one host keep separate cookies). **No `Secure` attribute**: there is no TLS, and a `Secure` cookie would never be sent over plain HTTP. `POST /api/logout` (Origin rule) answers `204` with the cookie cleared (`Max-Age=0`). `GET /api/auth` answers `{required, ok, name}` for the request's own credentials |
| log | `info` "token NAME logged in from ADDR" at each login; refusals (a request without a valid token, a login with an unknown one) as one `warn` "api: refused ... (N refused since the last note; ...)" at most once a minute per server; a file change as `info` "api tokens: N usable; no longer valid: NAMES (K connections closed)", a refused file as `error`. A token file error also goes to the daemon's stderr (the journal) once per change, since the people who need it are logged out of the web page. No event carries a token |
| reload, revoke | the watcher thread looks at the file's inode, size, mode and times once a second and reads it again on a change (a `chmod` alone counts); SIGHUP wakes it at once (beside the config reload), and the wake-up is a flag under the mutex, so shutdown never waits a whole poll. Every connection is registered with the name of the token it was opened with (once: the log counts one socket as one connection); names no longer valid (removed, their token changed, every name when the file is refused) have their connections closed at once. A connection is tagged and then checked a second time, so a reload between its check and its tag still closes it. A file that fails to parse (an editor between truncate and write) keeps the tokens last read and is logged once: it revokes nothing; only a mode error stops every token. The revocation test wakes the watcher with a reload request, so it asserts no real-clock poll |
| Unix socket | unchanged: never a token |
| web | `GET /api/auth` at page load; the login form replaces the page while `required && !ok`; "Log out" in the bar while logged in. A browser does not see the status of a refused WebSocket handshake, so the control and calibration pages ask `/api/auth` again after every closed or failed connection (the socket's backoff bounds how often); an upload answered `401` does the same. Only a `404` (a server without the path) means no login is needed: a `5xx` or a failed request keeps the last known status (the login form is never hidden wrongly), shows "Cannot reach the daemon." and asks again with the same backoff. The login form says in one line that without a token the page cannot stop the printer, and names the power switch and `ks estop`. A server without `/api/auth` (`kiseki-monitor --web`) needs no login. The page never holds the token after the login request |

**No emergency stop without a token**: built as proposed (section 3,
marked PROPOSED there), with the login form's line on how to stop without
one. It awaits the user's confirmation; should the user prefer otherwise,
the change is to let `/api/estop`-style paths answer an unauthenticated
emergency stop, which this build does not do.

Not built here: the monitor paths (section 4, slice 5, ksk-nqme; built
since under the same check, section 13); a TCP mode for `ks`;
token expiry, scopes, rate limiting (section 3: none).

Tests: `crates/kiseki-printer/tests/integration/token.rs` (in-process servers on real
sockets, a config-error daemon on the real clock, one fixture printer in
virtual time): start refused off loopback without a token store, with an
empty file, on loopback with `--require-token`, with a mode-0644 file
(message without the token); `401` on the WebSocket (no token, a wrong
one, a cut one, a wrong cookie, a Basic header) with no client reaching
the core, on an upload announcing 100 MB (answered at once, nothing
written), on another `/api/` path; the placeholder page and `/api/auth`
open; Bearer opens the WebSocket and the upload; a valid token with a
foreign Origin still `403`; the Unix socket untouched; one refusal note
for seven refusals and no token in any event; the login (wrong token,
bad body, foreign Origin, oversized body, the exact cookie, `/api/auth`
with it, the WebSocket with it, logout); loopback without
`--require-token`; removing a token closes its WebSocket (and not
another's) and is logged as one connection; a token added after a reload
request works at once; a refused request whose head is cut short, and a
connection that sends nothing, are answered within the head wait; a token
file that stops being accepted reaches the daemon's stderr; an `estop`
over an authenticated WebSocket halts a daemon in virtual
time; the binary's `token add/list/remove` (mode 0600, the token only on
stdout, exit codes) and a daemon on `0.0.0.0` without a token exiting
before it binds anything. Unit tests in `auth.rs` (verbs, concurrent
adds keeping every token, file mode, malformed lines, a reversed line, a
FIFO, a parse failure keeping the tokens last read, the wake-up flag,
refresh, constant-time compare, `Debug` without the token),
`kiseki-httpd` (`PeekedHead`), `main.rs` (verb parsing, when a token is
required). Web (vitest): the login store against a fake daemon (only a
`404` means no login; a `5xx` keeps the status and is retried after the
backoff), the login form (jsdom, the no-emergency-stop line), the control
view asking again after a `401` upload and a lost socket; the fixture's
`auth` and `login` shapes in `schema-check.ts`.

## 13. As built: the monitor's stream (2026-12-07, ksk-nqme)

> Removed by K-668 (2026-12-11): the daemon serves the feed itself
> (section 4's note). The code and tests named below no longer exist.

Code: `crates/kiseki-printer/src/proxy.rs` (`Upstream`, the rebuilt
request, the byte pipe), `crates/kiseki-printer/src/server.rs` (routing
in `http_conn`, `monitor`, `Server::proxied`),
`crates/kiseki-printer/src/main.rs` (`--monitor`, `--no-monitor`),
`kiseki-httpd` (`PeekedHead::len`: the head's length, consumed before the
pipe), `crates/kiseki-monitor/src/web.rs` (the aliases, `PING_EVERY`),
`web/src/lib/monitor/feed.ts` (paths, `probeFeed`),
`web/src/lib/monitor/view.svelte.ts`, `web/src/routes/Monitor.svelte`
(the banner), `web/vite.config.ts`; the unit
`docs/user/examples/kiseki-monitor.service`. User guide:
[user/06-running-kiseki.md](user/06-running-kiseki.md) "The web pages".

As section 4, with these details:

| aspect | as built |
|---|---|
| flags | daemon only: `--monitor ADDR:PORT` (default `127.0.0.1:8765`), resolved at start and refused unless every address it names is loopback; `--no-monitor` (the two exclude each other). One-shots never forward. The start banner names the monitor address |
| routing | on the TCP port only; exactly `/monitor/ws` and `/monitor/history` (the query aside) are forwarded. Every path under `/monitor/` is behind the token check like `/api/`; one that is not forwarded (another name, or every one with `--no-monitor`) is then served as a web app file, i.e. `404` |
| order of checks | token (`401`, as section 12), then on the forwarded paths: Origin rule (`403`), a complete head (`400`), `GET` only, or `HEAD` on `/monitor/history` (`405`), on `/monitor/ws` a well-formed `Sec-WebSocket-Key` and `Sec-WebSocket-Version` (`400`), a place among the 8 proxied (`503`, `{code: "busy", "too many monitor connections (8)"}`); only then is the monitor connected to. Every refusal reads at most the head, within the head wait |
| request upstream | built from scratch, never copied: `GET /ws` or `GET /history` with the query reduced to the endpoint's own keys (`full_s`, `every_s`, `cap`; `from`, `to`, `step`) whose values are short numbers, `Host` the monitor's address, on `/ws` `Upgrade`, `Connection`, the key and the version; on `/history` `Connection: close`. `Cookie`, `Authorization`, `Origin` and every other header stay behind |
| no monitor | connect within 1 s; refused or timed out: `502 Bad Gateway`, `{code: "io", message: "kiseki-monitor is not running at 127.0.0.1:8765 (start it with kiseki-monitor --web)"}` (a timeout or another error says "cannot be reached" with the reason) |
| pipe | after the head, bytes both ways, no WebSocket parsing: monitor to client on the connection's thread, client to monitor on a second thread, one 16 KiB buffer each. A client's EOF is passed on to the monitor as a half-close, so a client that half-closes after its request (`nc -N`, some scripts) still gets its answer; the monitor's close then ends both directions. Both directions end when the monitor closes, either side is silent for 90 s, or a write blocks past the server's write timeout (a slow browser holds the monitor back through TCP, and the monitor drops or disconnects it as it does a direct client). The monitor pings a WebSocket client after 30 s with nothing sent and a browser answers each ping, so only a hung or stopped monitor, or a client gone without a FIN (a phone off the network, a suspended laptop), reaches the 90 s; such a client's place is freed then, not after TCP's retransmission limit. If the second thread cannot be started, both sockets are closed at once |
| bounds | a proxied connection holds one of the 64 connection places, one of the 8 proxied places and two threads; neither direction allocates per message |
| token, shutdown | the client's socket carries the token's name, so a removed token closes the proxied connection (one connection in the revocation log); the server's shutdown closes both sockets |
| monitor | `kiseki-monitor --web` answers `/monitor/ws` and `/monitor/history` exactly as `/ws` and `/history`; its own port, its warnings and its 8-client tap bound are unchanged |
| web | the Monitor page uses `/monitor/ws` and `/monitor/history` on the server that served it. A browser does not see a refused handshake's status, so after every closed or failed feed connection (bounded by the socket's backoff) the page asks `/api/auth` again (the login form follows a removed token) and `GET /monitor/history?from=0&to=0`: an answer means the monitor is there; otherwise a banner shows the `502`'s message, "Log in to see the monitor." (`401`), the `--no-monitor` note (`404`), the `503`'s message, or that the server does not answer; it goes when the feed opens. The dev server proxies the two paths to the monitor |
| service | `docs/user/examples/kiseki-monitor.service`: a user unit `kiseki-monitor --web 127.0.0.1:8765 --plain`, independent of the daemon's (either restarts alone) |

Tests: `crates/kiseki-printer/tests/integration/monitor_proxy.rs` (in-process
servers on real sockets, a stub monitor recording what reaches it, and
`kiseki_monitor::web::serve`): the rebuilt head (path, query, key; no
token, cookie or authorization) and bytes both ways, the place freed when
the client goes; `502` with the message for both paths and `404` with
`--no-monitor`; eight proxied, the ninth `503` without reaching the
monitor, the rest of the port unaffected, a freed place reused, the
shutdown closing all; `401` for both paths, a wrong token and another
`/monitor/` path, `403` for a foreign Origin, `400` for a non-WebSocket
request, `405` for `POST`, none reaching the monitor; a removed token
closing its proxied connection; a silent monitor, and a silent client
of a monitor that keeps sending, given up after the idle timeout
(shortened); a half-closing history client answered; the real monitor's
feed (hello, backlog, `backlog_end`, a live record), a quiet feed kept
open past three idle timeouts by the monitor's pings (both shortened),
and the history range through the daemon.
Unit tests in `proxy.rs` (the rebuilt heads, refusals including `HEAD`
on the WebSocket path, loopback only),
`kiseki-httpd` (`PeekedHead::len`), `main.rs` (the flags);
`kiseki-monitor/tests/web.rs` (the aliases, a quiet client pinged at
the interval `web::serve_with` is given). Web (vitest): `feed.test.ts`
(the paths, the banner text for each answer), `view.test.ts` (the banner
set by the probe, cleared when the feed opens, the latest of two probes
answering out of order kept).

Not tested: the 30 s and 90 s values themselves (the tests shorten
both); a failed start of the pipe's second thread; the banner in a
browser; a proxied feed on the Pi under load and the example unit under
systemd (hwtest 312).

## 14. As built: the control page gaps (2026-12-07, ksk-rzgh)

Code: `crates/kiseki-api` (`JogParams`, `HeaterSetTargetParams`,
`FanSetParams`, `JOG_SPEED`, `JOG_E_SPEED`, the four calls, `FanObj::rule`,
the methods per kind), `crates/kiseki-printer/src/core.rs` (`jog`,
`typed_line`, `inject_typed`, `off_all_not_idle`, `Command::off_all`, the
test hook `DaemonHandle::hold_commands`),
`crates/kiseki-printer/src/files.rs` (`open_download`,
`content_disposition`), `crates/kiseki-printer/src/server.rs` (`download`,
one branch in the request routing), `crates/kiseki-printer/src/model.rs`
(the fan's rule, `FanConfig::bound`), `web/src/lib/control/controls.ts`, `Macros.svelte`,
`view.svelte.ts`, `web/src/routes/Control.svelte`. User guide:
[user/06-running-kiseki.md](user/06-running-kiseki.md) "The web pages" and
"Scripting".

As section 5, with these details:

| aspect | as built |
|---|---|
| `machine.jog {x?, y?, z?, e?, speed?}` | queued; at least one distance; unknown fields refused. The queued pose plus the distances as one `Machine::queue_move`, then the motion runs to its end. Machine coordinates: no G-code offset; the console interpreter is not used, so its `G90`/`G91`, `M82`/`M83`, G-code E and offset bookkeeping are unchanged. The machine refuses (nothing queued) an unhomed axis, an end outside `position-min`/`position-max`, a cold extrusion, a machine not Ready (motors released), X/Y during an eddy calibration session. Speed: `speed` mm/s, default 20 mm/s along the path (`JOG_SPEED`), 2 mm/s filament for an extruder-only jog (`JOG_E_SPEED`), capped by the configured limits. Refused while a job prints or is paused (the queued rule: `state`). `machine.abort` ends it like `machine.force_move` |
| jogging while paused | refused (the OPEN point of section 5 taken the smaller way) |
| `heater.set_target {heater, target}` | superseded by K-683: an output action on the `daemon-actions` thread in every state ([explicit-actions-proposal.md](explicit-actions-proposal.md) section 14). Before it: queued when no job runs: the interpreter's `SET_HEATER_TEMPERATURE` (the machine refuses above `max-target`, an unknown name). While a job prints or is paused: checked at intake against the config (a configured name, 0 to `max-target`), then given to the job's runner as `SET_HEATER_TEMPERATURE HEATER="<name>" TARGET=<t>`, so the injection rules hold: at once, a hotend below its extrusion minimum refused while printing. Faulted: refused by the command thread; latched: refused at intake |
| `fan.set {fan, duty}` | superseded by K-683 as `heater.set_target`; before it: the same routes with `SET_FAN FAN="<name>" SPEED=<duty>`; duty 0 to 1; a fan with `with-motors` or `cool` refused by the machine |
| `heater.off_all` | a convenience, not a safety stop (the emergency stop is), and only while the printer is idle (user decision 2026-12-07; it replaces an earlier design of the same day that applied it at once in every state and cancelled heater changes queued before it). Queued: heater changes queued before it run first, so it wins over them in order. Taken at intake only when idle: summary `idle` (a machine as last seen Connected, Configured or Ready; no job printing, paused, starting (a queued `job.start`) or cancelling), no emergency stop latched, no eddy calibration session open, and nothing running on the command thread (any command: a console line may be a homing, a Z tilt, a mesh or a macro; `machine.home`, `probe.at`, `heater.calibrate`, `resonance.measure`, a jog likewise), a command already answered counting as ended. Commands queued and not started are allowed (in practice the queue holds commands only while one runs, so this matters for the instant around an answer). Otherwise refused `state` with the reason; faulted and latched included ("a fault turns every heater off"). The intake reads daemon state only, never the machine lock, so an `estop` behind it is not delayed. When it runs it checks again (no job, a machine Connected, Configured or Ready, no latch, no eddy session, which a command queued before it may have opened): not idle, the machine is faulted with the reason ("heater.off_all ran while the printer was not idle (...)", `Machine::halt`), which turns every heater off as every fault does, answered `fault`; already faulted: answered `fault`. Idle: `Machine::turn_off_heaters`, `info` event "heater.off_all by client N". A `heater.off_all` behind a queued `job.start` is refused at intake (printing from the `job.start` on), and jobs run on the command thread, so a queued all-off never meets a running job |
| answers | `OutputResult` for all four; since K-683 `fan.set` and `heater.set_target` also make a `console` entry each |
| `fans.<name>.rule` | new static field: `with-motors`, `cool` or `null` (set by hand), from `FanConfig::bound` (the rule the machine refuses `set_fan` by); the page shows a slider only for `null` |
| methods per kind | `machine.jog` on `machine`; `heater.set_target`, `heater.off_all` on `heater`; `fan.set` on `fan` |
| `GET /api/files/NAME` | also `HEAD`; behind the token like every `/api/` path; the upload's Origin rule (`403`); a listed G-code file only (valid name, G-code extension, regular file, not a symbolic link, the opened handle's inode the one looked at): `400` otherwise, `404` when absent; `200` with `Content-Type: text/plain; charset=utf-8`, `Content-Length`, `Content-Disposition: attachment` (`filename` with an ASCII fallback and `filename*` percent-encoded), `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`; streamed from the handle on the connection's thread (the socket's write timeout bounds a stalled reader). The running job's file may be downloaded |
| page | Machine panel: Home all and Home X/Y/Z; heater rows with a target field (0 to `max_target`), Set and Off; fan rows with a slider (5 % steps, sent on release; put back on the fan's duty after a refusal) or the rule; All heaters off (enabled only while idle as the page sees it: summary `idle`, `daemon.queue_running` null, no eddy calibration session; the tooltip says why otherwise). Jog buttons disabled while a jog runs (the view also sends no second one). Jog panel: step 0.1/1/10/50 mm, XY pad, Z+/Z−, Extrude/Retract 1/5/10 mm; each axis's buttons only when it is homed. Files: a Download link. Macros panel (only when a visible macro exists): one button per macro, a form for its parameters (numbers and booleans written bare, strings quoted with `\"` and `\\` escaped, a blank optional value left out, a blank required one refused on the page), run as a `gcode.run` line |
| enable rules | `controls.ts`, the table of section 5: idle everything; printing and paused heater, fan, macros; faulted (an emergency stop latches as faulted) nothing; all off as above (`allOffBlocked`); no device, config error, connecting, shut down nothing; emergency stop always |

Not built here: the monitor proxy (section 4, slice 5, ksk-nqme); a jog
speed control on the page; a heater-target preset list.

Tests: `crates/kiseki-printer/tests/integration/control_page.rs` (virtual time):
jog refused unhomed and with no distance, moves by the distances once
homed, refused outside the limits (Z below 0, X past its maximum with a
valid Y) with nothing moved, refused cold on E, the console's `G91` and
`G90` unchanged around a jog, no G-code offset in a jog;
`heater.set_target` above `max-target` and an unknown name refused, bed
and hotend set, `fan.set` and its refusals, `heater.off_all` idle; during
a print a bed target and a fan taken through the job, a hotend below the
extrusion minimum refused, above `max-target` refused, all off refused,
jog refused `state`; after an emergency stop a target and a fan refused,
all off refused (already off) and every target 0. The idle rule:
all off refused during a homing (the homing goes on, the target kept,
taken once idle) and during a heater calibration; refused behind a queued
`job.start`; queued behind a heater target and a console `M140` it runs
after them and a target queued after it is taken; queued behind an
`eddy.start` it finds a session open, faults the machine and every heater
ends off and undriven; an `estop` right behind a refused all-off during a
homing is answered as fast as one alone, and one behind a queued all-off
at once, cancelling it. The intake's max-target message and the jog's
speed check asserted. `model.rs` unit
test: the fan rules equal `FanConfig::bound`.
`crates/kiseki-printer/tests/integration/upload.rs`: the download (content, the
`Content-Disposition`, `HEAD`, `404`, a `.txt` and a path `400`, a foreign
Origin `403`). A slow reader is bounded per write (2 s), not in total: a
token holder trickling downloads can hold up to the server's 64
connection places (accepted under the section 2 threat model). `files.rs` unit test (the header, the names, a symbolic
link). Web (vitest): `controls.test.ts` (the enable rules per summary, all off only while idle,
the macro line, the fan slider's snap-back position), `view.test.ts` (the
typed requests and their params, one jog at a time, a refusal in the banner, a non-number not sent, a macro as a console
line, the download URL); the fixture's four methods in `schema-check.ts`.
Hardware: hwtest 315 (ksk-1qw4), not run.

