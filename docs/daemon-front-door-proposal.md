# Daemon front door: token, monitor stream, control page: proposal

Status: **design accepted, not built** (feature ksk-htax, daemon slice
4, epic ksk-a7ay). Decisions 7 and 8 were DECIDED by the user on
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
| Unix socket | mode 0600 in `$XDG_RUNTIME_DIR`; `kiseki-cli` reaches the daemon only through it |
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
| create, list, remove | `kiseki-printer token add NAME` (32 random bytes, printed once), `kiseki-printer token list` (names only), `kiseki-printer token remove NAME`; one-shot subcommands with the daemon's `--config`/`--data`, working on the file whether or not the daemon runs |
| several tokens | named, one per device or person, so one can be removed alone; the name appears in the log |
| when required | on every TCP request when the listener is bound to a non-loopback address (also requests arriving from 127.0.0.1 on a wildcard bind, so a local proxy cannot bypass it); on a loopback bind only with `--require-token`; never on the Unix socket (its file mode is the guard) |
| no token configured | a non-loopback bind with an empty or missing token file **refuses to start**: "no API tokens: create one with `kiseki-printer token add NAME`" |
| browsers | `POST /api/login` with the token in the body (Origin rule applied) answers `204` and sets `kiseki_token=<token>; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000`; `POST /api/logout` clears it; `GET /api/auth` says `{required, ok, name}`. The cookie goes with the WebSocket handshake, uploads and the monitor paths alike; page script never holds the token |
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

**`kiseki-cli`** stays a Unix-socket client (remote use: ssh). A TCP
transport with a token can be added later if asked; nothing here
prevents it.

## 4. The monitor's stream through the daemon's port (DECIDED 2026-12-06, decision 8: option a)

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
| heater target, all off, fan | yes | yes, through the console injection path (the allow-list already takes heater and fan changes) | all off only | all off only (the machine has already turned heaters off) | no |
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
* **Virtual time** (`kiseki-printer/tests/daemon.rs`): `machine.jog`
  inside limits, outside (refused, nothing moved), unhomed axis
  refused, the console's G90/G91 state unchanged after a jog;
  `heater.set_target` above `max_target` refused, during a print taken
  through the injection path; `fan.set`; `heater.off_all` while faulted.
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
   directory, managed by `kiseki-printer token add|list|remove`;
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
