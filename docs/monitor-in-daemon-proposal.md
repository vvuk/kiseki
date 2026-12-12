# Monitor in the daemon: proposal

Status: DECIDED 2026-12-11 (K-666). The direction and the six decisions
of section 12 are the user's, each as recommended; the rest is the design
the builder follows (details marked OPEN stay open). Slices 1 (K-667),
2 (K-668) and 3 (K-669) built on the simulator (as-built notes in section
11); nothing run on hardware (hwtest 382).

Reverses: `docs/decisions.md` Daemon section, "The monitor
stays a separate tool; the daemon reverse-proxies its web feed" (2026-12-06,
decision 8 of `docs/daemon-front-door-proposal.md`, which rejected option
(c), "link the feed as a library") and "The telemetry tap and
`kiseki-monitor` stay separate from the daemon API" (2026-11-28). "The host
renders nothing" still holds: the browser and the terminal render. Section
10 lists the text to change.

Older text that differs: K-368 (draft, from a 2026-12-03 user note)
planned the snapshots as a topic on the daemon's `/api/ws` with
`kiseki-monitor` kept for the TUI and record/replay. This proposal keeps
the feed on its own path (`/monitor/ws`, unchanged for the page, outside
the API and its stability rules) and retires the binary; K-368 is
superseded.

## 1. What it is and is not

| is | is not |
|---|---|
| the tap's snapshots go from the sampler to an in-process feed (history, `/monitor/ws`, `/monitor/history`) on the daemon's own TCP port, under its token and Origin rules | a change of the stream format (`FORMAT` 1, the same lines) or of the sampler's lock rules |
| the history bounded by a byte budget, on by default in the daemon | a public API: the feed stays a diagnostic stream (`docs/monitor.md`) |
| a panic in the feed contained (DECIDED, decision 1): feed off, printing continues | a change to the panic rule for any other thread |
| the terminal UI and recording moved to `kiseki-cli monitor`; replay to `kiseki-printer replay` | device-side counters (still ksk-7h4j) |

## 2. Today (as built)

```text
sampler (kiseki-machine, clock participant)          kiseki-monitor (own process)
  machine lock -> Snapshot -> JSON line  --Unix/TCP socket-->  source -> History -> Hub -> /ws, /history
                                                                                ^
kiseki-printer TCP port: /monitor/ws, /monitor/history --reverse proxy (proxy.rs)-+
```

* Tap: `crates/kiseki-machine/src/telemetry.rs` (1028 lines): sampler, the
  socket listeners (`Listen`, `claim_socket_path`, non-blocking clients,
  8 at most), the event ring. Samples at 20 Hz only while a client is
  connected; otherwise a few-field look every 500 ms.
* Monitor: `crates/kiseki-monitor` (2815 lines: `history.rs` 651,
  `source.rs` 480, `tui.rs` 981, `web.rs` 362, `main.rs` 317).
* Proxy: `crates/kiseki-printer/src/proxy.rs` (399 lines) and its routing
  in `server.rs`; `--monitor`, `--no-monitor`; test
  `tests/integration/monitor_proxy.rs` (646 lines).
* Deployment: two systemd units (`docs/user/examples/kiseki-monitor.service`),
  two ports (8780, 8765), the tap socket.

## 3. Structure after

```text
kiseki-printer (one process)
  sampler (kiseki-machine, participant; unchanged lock rules; a panic halts as today)
     | try_send(FeedItem)  bounded channel, never blocks the sampler
     v
  "monitor-feed" thread (contained)  -> History (byte budget) -> Hub
                                                                  |
  api-http connection threads: /monitor/ws, /monitor/history  <---+  (feed code run contained)
```

### 3.1 Crates (PROPOSED)

| crate | change |
|---|---|
| `kiseki-telemetry` | unchanged: the format types only (`kiseki-machine` keeps a serde-only dependency) |
| `kiseki-monitor` | becomes a library only: `history` (as now, line-first entries, byte budget), `feed` (today's `web.rs` minus static files and the aliases: `Hub`, the WebSocket loop over an accepted `tungstenite` socket, the range reply), `recording` (gzip reader and writer, replay pacing from `source.rs`). The binary, `main.rs`, `tui.rs`, the socket reader and the `ratatui`/`ctrlc` dependencies go. Keeping the name avoids a rename across docs and tests; renaming it `kiseki-feed` is a free choice for the builder |
| `kiseki-machine` | `telemetry.rs`: the sampler gets an in-process sink (below); the socket listeners go (decision 4) |
| `kiseki-printer` | `monitor.rs` (new): owns the feed thread, the containment and the routes; `proxy.rs` deleted; flags; `replay` one-shot |
| `kiseki-cli` | `monitor` command: TUI (moved `tui.rs`), `--plain`, `--record`, over `/monitor/ws` |

### 3.2 The sink

`TapOptions` gains `sink: Option<Sink>`; `Sink` wraps a
`SyncSender<FeedItem>` (`FeedItem` = the `Record` and its line,
`Arc<str>`; 64 deep). The sampler treats a sink as a client that is always
connected: it samples at 20 Hz while the sink lives, sends the hello when
it starts on a machine (a daemon session, a reconnect) and every event and
snapshot with `try_send`. A full channel drops a snapshot (counted in the
feed's `dropped`, exactly as a slow socket client drops one today); hello
and events wait in a small queue in the sampler (at most 64, as the event
ring) and go first on the next tick. A disconnected channel (the feed
stopped or failed) removes the sink: the sampler is back to its 500 ms
watch. The sampler never takes a feed lock; the feed never takes the
machine lock. That is the whole boundary.

`BoundTap` keeps the sink across `detach` and `start`, as it keeps the
listeners today, so a `session.reconnect` gives the feed a new hello and a
`seq` starting at 1: `History::push` already starts a new session on a
different hello or a `seq` going backwards.

### 3.3 Feed thread and routes

* `monitor-feed`: a plain OS thread (real time, never a clock participant:
  it reads a channel and never sleeps on the clock, so virtual-time runs
  stay deterministic as with today's sampler). Per item: one
  `History::push` (lock held for the push), `Hub::set_stream`,
  `Hub::broadcast` (per-client `try_send`, 256 deep, as now).
* `/monitor/ws` and `/monitor/history` are answered on the daemon's
  connection thread by `kiseki_monitor::feed`, after the daemon's token,
  Origin and method checks (the order of section 13 of
  `docs/daemon-front-door-proposal.md`, minus the upstream connect). The
  history request's numeric query keys are parsed as today.
* Bounds: 8 feed WebSockets at once (the tap's and the proxy's bound;
  the ninth `503 busy`), each one connection place of the 64 and one
  thread (the proxy took two). `/monitor/history` with thinning runs at
  most 2 at once (a third `503 busy`): a zoom-out over 2 hours re-parses
  thousands of lines.
* Pings every 30 s stay: they no longer serve a proxy, but they find a
  client gone without a FIN (a suspended laptop) within one write timeout
  instead of TCP's retransmission limit, freeing its place.
* The `monitor` record (`MonitorStatus`): `mode` `live`, `status` the
  feed's state (`running`; on a session change `new session`), `ended`
  false, `session`, `dropped`. The "host away" state no longer exists in
  the daemon (the feed lives in the host); the page keeps handling it for
  `kiseki-printer replay`'s `ended`.

## 4. Panics (safety-relevant: decision 1)

Today every thread of the daemon process, the monitor proxy's included,
halts the machine and exits 70 on a panic (`main.rs` panic hook records the
thread and starts the exit timer; daemon threads also halt through their
`FatalGuard`). The feed is new code in that process: history folding,
JSON thinning, WebSocket framing for untrusted clients.

**DECIDED (decision 1, option b): contain it.**

| piece | rule |
|---|---|
| what is contained | the `monitor-feed` thread's body, and the feed calls on a connection thread (`/monitor/ws` loop, `/monitor/history` reply), each run as `contain(|| ...)` |
| `contain` | sets a thread-local "contained" mark, runs the closure under `catch_unwind(AssertUnwindSafe(..))`, clears the mark |
| panic hook | when the mark is set: print the panic (the default hook), record nothing, start no exit timer; otherwise as today |
| after a caught panic | the feed's state becomes `Failed(message)` (an atomic plus a `OnceLock` message, no lock shared with anything else); the feed thread ends, dropping the channel's receiver, so the sampler drops its sink; every feed client's queue is dropped (their loops end); a daemon `warn` event ("monitor failed: ...; telemetry off until the daemon restarts; printing is not affected") goes to the log and the control page |
| afterwards | `/monitor/ws` and `/monitor/history` answer `503` `{code: "io", message: "the monitor failed (...): restart the daemon to get it back"}`; no automatic restart (a panic is a bug; a restart loop hides it) |
| why `AssertUnwindSafe` is sound here | nothing the feed touches is read again after a caught panic: the history, the hub and the client queues are abandoned whole (a poisoned history lock is never taken again because the state is `Failed` first) |
| what is not contained | the sampler (it holds the machine lock: a panic there poisons the machine's state; it halts as today); the daemon's own connection code around the feed call; `abort`s: allocation failure, stack overflow, a panic while panicking. The byte budget (section 5) is what bounds allocation |

Requirements on the code: the feed calls into nothing of the machine or
the daemon core; its locks (history, hub clients, hub status) are its own;
the connection place and token registration are RAII guards outside
`contain`, so they are released by the normal return after the catch.

Option (a), not chosen: no containment; a feed panic halts the
machine like any thread (consistent, nothing new to review; a monitor bug
ends a print). Section 12, decision 1.

## 5. Memory

Measured on the sample recording
(`crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz`, Trident, three
devices): a snapshot line is **2548 bytes** on average (1467 snapshots).
The parsed `Snapshot` struct next to it is unmeasured; `docs/monitor.md`
estimates about 5 KB for both.

Note on today's numbers: `docs/monitor.md` says 13200 snapshots, about 65
MB, at the defaults; the code keeps up to 6000 full-rate entries and
`2 x OLD_CAP` = 14400 decimated ones (`history.rs`, `push_snap`), so up to
20400: about 52 MB as lines alone, about 100 MB at monitor.md's 5 KB. The
builder corrects monitor.md with a measured figure.

**Rules (the 32 MB default DECIDED, decision 3):**

* The daemon's history keeps **lines only** (`Entry { t_s, seq, line,
  snap: Option<Arc<Snapshot>> }`, `snap` `None` in the daemon; thinning
  parses lines when it folds). The TUI in `kiseki-cli` keeps the parsed
  snapshots it draws (its own copy, its own process).
* A **byte budget** instead of counts: `--telemetry-history-mb N`
  (daemon, default **32**, 4 to 1024). The full-rate tier keeps at most
  5 minutes or half the budget, whichever is smaller; the decimated tier
  (a min/max pair per second) the rest, oldest dropped first. Counted:
  line bytes plus a fixed per-entry overhead (about 100 bytes); events
  (500 at most) are outside the budget.
* Why 32 MB: the smallest likely host is a 512 MB board (Pi Zero 2 W
  class) next to a daemon whose own resident size is unmeasured; 32 MB is
  6 % of that. On the Trident it holds the full 5 minutes (15 MB) and about
  55 minutes of per-second minima and maxima; on the two-device Ender
  (shorter lines, unmeasured) more. A user who wants 2 hours sets 64.
  Decision 3.

## 6. CPU

| work | where | bound |
|---|---|---|
| sampler copy under the machine lock | sampler (unchanged) | 20 Hz while the feed lives, i.e. always in the daemon with telemetry on (today: only while a monitor is connected, which the example unit made always). `tap.hold_us`; hwtest 141 requires `hold_max_us` < 500 us on a Pi 5 |
| JSON of a snapshot | sampler, after the lock | once per snapshot, as today |
| history push | `monitor-feed` | one per record; thinning when a 1 s bucket closes: at most one `squash` per second over 20 lines (parse, fold, serialise two) |
| broadcast | `monitor-feed` | an `Arc` clone per client (8 at most); no per-client serialisation |
| WebSocket framing and writes | connection threads | per client, 20 lines/s of 2.5 KB: about 50 KB/s each, 400 KB/s at 8 |
| backlog on connect | connection thread | pointers under the lock; thinning of the older part outside it; with the page's `every_s=1` the decimated tier is already one pair per second, so nothing to fold |
| `/monitor/history` zoom-out | connection thread | parse and fold of every line in range (up to 14400 at 2 h): unmeasured, estimated 0.2 to 1 s of one core on a Pi; 2 at once at most |

None of these threads has real-time priority (the link threads do); on a
4-core host the planner and the link threads keep their cores. Measuring it
is a hardware test (slice 4): on the Trident's host while printing, with 8
feed clients and repeated 2-hour zoom-outs, the queue minimum
(`queued_min_interval_s`) against the guarantee, `tap.hold_max_us`, the
daemon's CPU and resident size, and that nothing else changes.

Lowering the feed threads' priority (`nice` per thread) is left out: it
needs `setpriority` on a thread id, i.e. new `unsafe` or a dependency, and
the measurement may show it is not needed. OPEN, after the hwtest.

## 7. Flags and config

| flag | after |
|---|---|
| daemon telemetry | **on by default** (decision 2): the sampler with its sink and the feed; `--no-telemetry` turns both off and `/monitor/*` answers `404` with "telemetry is off (--no-telemetry)" |
| `--telemetry-history-mb N` | daemon; default 32 |
| `--monitor ADDR`, `--no-monitor` | removed; `--no-monitor` refused with a hint to `--no-telemetry` (API 0: no stability promise) |
| `--telemetry[=PATH\|ADDR:PORT]` | removed (decision 4): the one-shot form becomes `kiseki-printer ... --telemetry --listen ADDR run FILE` (the feed on the one-shot's port; `--telemetry` without `--listen` is refused: nothing would read it) |
| `kiseki-printer replay FILE [--speed N] [--no-skip] [--listen ADDR] [--static DIR]` | new one-shot (decision 5): serves the web app and the feed of a recording on loopback (default `127.0.0.1:8780`), no machine, no config |
| `kiseki-cli monitor [--plain] [--record FILE] [--url URL] [--token-file F]` | new: TUI or summary lines over `/monitor/ws` (decision 6); `--record` writes the hello, events and live records (it asks for `cap=0`: no backlog snapshots in a recording) |

No printer config node: the feed is a property of the daemon process, not
of the printer.

## 8. Behaviour on fault, stop, host loss and restart

| case | behaviour |
|---|---|
| machine fault, estop | the feed keeps running; the events and snapshots show it (as today) |
| `session.reconnect` | the tap detaches and restarts on the new machine with the same sink; the feed starts a new session (new hello or `seq` from 1); pages reset on the `monitor` record's `session` |
| daemon SIGINT/SIGTERM | the sampler's last snapshot goes to the sink, the feed thread drains it, then the server's shutdown closes feed clients with the rest |
| daemon restart (supervisor) | history is gone (it was in memory; the separate monitor kept it across a daemon restart today, with "host away"): accepted, stated in the user guide |
| device host-loss | unrelated to the feed |
| feed panic | section 4 |
| slow or stuck client | live records dropped after 256 queued, disconnected after a 2 s blocked write (as today); never back-pressure on the feed thread or the sampler |
| `kiseki-printer replay` ends | `ended: true` in the `monitor` record; it keeps serving until stopped |

## 9. Tests (simulator, in virtual time and in-process)

| test | where |
|---|---|
| sampler with a sink: hello on start, events queued, snapshots dropped on a full channel and counted, sink removed on a closed channel (back to the 500 ms watch); the determinism pair (tapped twice identical; tapped vs untapped within 1 ms) with a sink instead of a socket client | `kiseki-machine/tests/integration/telemetry.rs` |
| history byte budget: never above the budget, full-rate tier within its half, min/max kept; line-only entries thin to the same result as parsed ones | `kiseki-monitor` unit tests |
| feed through the daemon: a sim daemon with telemetry, a print; a WebSocket client gets monitor, hello, backlog, `backlog_end`, live snapshots; `/monitor/history` range; `401`, `403`, `405`, the ninth client `503`; `--no-telemetry` `404`; a `session.reconnect` gives a new session | `kiseki-printer/tests/integration/monitor_feed.rs` (replaces `monitor_proxy.rs`) |
| containment: `inject_panic("monitor-feed")` and a panic injected in a client's feed loop (test hook) during a sim print: the job completes, the machine never halts, the exit code is 0 at shutdown, the `warn` event is logged, `/monitor/*` answer `503`, the sampler is back to watching; and the opposite: a panic injected in the sampler still halts and exits 70 | `kiseki-printer/tests/integration/panic_hook.rs` |
| `kiseki-cli monitor --plain` and `--record` against an in-process daemon; the TUI render snapshots moved | `kiseki-cli` |
| `kiseki-printer replay` of the sample recording: hello, backlog, `ended` | `kiseki-printer` |
| web: the banner texts (`404` off, `503` failed or busy), no `502` | `web/` vitest |

The schema test (`MonitorStatus` against the page's types) stays with the
library.

## 10. What is deleted, what is edited

Deleted: `crates/kiseki-printer/src/proxy.rs` and its routing, the `502`
paths and the proxy's 8-place counter, `tests/integration/monitor_proxy.rs`;
`--monitor`, `--no-monitor`; `kiseki-monitor`'s binary, `main.rs`, the
`/ws` and `/history` paths, static-file serving and the placeholder page
(the daemon and `replay` serve the web app), `PING_EVERY`'s proxy reason;
`docs/user/examples/kiseki-monitor.service`; `kiseki-monitor` in
`scripts/deploy.sh`; (decision 4) the tap's socket listeners,
`Listen`, `claim_socket_path`, `kiseki_telemetry::default_socket` and their
tests (about 350 lines of `telemetry.rs`). hwtest 312 (the monitor unit
under systemd) is closed as obsolete.

Web: `feed.ts` banner texts and comment, `vite.config.ts` (the dev server
proxies `/monitor/` to the daemon), the comments naming `kiseki-monitor
--web` (`auth.svelte.ts`, `routes.ts`, `types.ts`, `schema-check.ts`). The
Monitor page itself is unchanged.

Docs: `docs/monitor.md` (parts, running, web, cost and isolation, memory
figure), `docs/user/01`, `06`, `07`, `docs/dev/02`, `09`, `12-status.md`,
`docs/development.md`, `docs/binaries-proposal.md`, `docs/daemon-proposal.md`
and `docs/daemon-front-door-proposal.md` sections 4 and 13 (a pointer
here, their text kept as history).

`docs/decisions.md` (changed with this decision, 2026-12-11):

| line (Daemon section) | change |
|---|---|
| "The monitor stays a separate tool; the daemon reverse-proxies its web feed on its own port (user, 2026-12-06)" | replaced: the monitor's feed runs in the daemon process (user, 2026-12-11) |
| "The telemetry tap and `kiseki-monitor` stay separate from the daemon API; the host renders nothing" | "the feed stays a diagnostic stream, not the daemon API; the host renders nothing" |
| "A panic in any daemon thread halts the machine and exits." | decision 1 (b): an exception for the monitor feed, which turns the feed off |
| "Binaries: ... `kiseki-cli` is only the client of a running daemon" | unchanged (decision 5 (a)) |

## 11. Staged build plan

| slice | what | crates | size (rough) |
|---|---|---|---|
| 1 | library and sink: `kiseki-monitor` reshaped (line-first entries, byte budget, `feed` module without static files, `recording`); the sampler's sink; tests of both. The binary still builds on top (it becomes a thin user of the library) so nothing is lost in between | `kiseki-monitor`, `kiseki-machine` | +350 / -200 |
| 2 | the daemon serves the feed: `monitor.rs`, the feed thread, containment and the hook's mark (decision 1), flags, routes; proxy deleted; `monitor_feed.rs`, panic tests; web banners and dev proxy; docs | `kiseki-printer`, `web/` | +550 / -1000 |
| 3 | client tools and removals: `kiseki-cli monitor` (TUI moved, `--plain`, `--record`, a WebSocket client), `kiseki-printer replay`, the `kiseki-monitor` binary and the socket tap deleted (decision 4), the systemd example and deploy line; user guide | `kiseki-cli`, `kiseki-printer`, `kiseki-monitor`, `kiseki-machine` | +700 / -1600 |
| 4 | hwtest: the feed in the daemon on the Trident's host while printing (section 6 list), and the Ender's | `hardware-test` | (bench) |

Slices 1 to 3 are each one branch; 2 needs 1, 3 needs 2.

Slice 1 as built (K-667): `kiseki_machine::telemetry::{Sink, FeedItem}` with
`TapOptions::sink` (channel 64 deep; the hello is held apart until the sink takes it, so a
backlog never pushes it out; events wait in a queue of 64 behind it, the
oldest dropped when it overflows; a snapshot is dropped while either waits
or the channel is full; the sink survives `detach`/`start`, queued items of
the old run are dropped by `detach`);
`kiseki_monitor::history` with `Entry { t_s, seq, line, snap: Option<..> }`,
`History::with_budget(bytes)` (lines only; `parsed` and `budget` fields;
`BUDGET_MIN`/`BUDGET_DEFAULT`/`BUDGET_MAX` 4/32/1024 MB; `with_budget`
clamps to the bounds), `feed` (`Hub`,
`MonitorStatus`, `serve_websocket`, `serve_range`, paths `/monitor/ws` and
`/monitor/history`), `recording` (`Recorder`, readers, `Pacer`). `web.rs`
stays as the binary's thin front (static files, `/ws`, `/history`) until
slice 3. Line-only entries thin from their lines through the same fold (read
as JSON values, so a `null` for a non-finite field folds like a parsed one); a
line parsed again can differ from the snapshot it came from in the last
digit of a long decimal (`serde_json` without `float_roundtrip`: turning it on
shifts the TUI's render snapshots by a pixel, so it is left off).

Slice 2 as built (K-668): `crates/kiseki-printer/src/monitor.rs` (`Feed`:
`start`, `admit`, `serve_websocket`, `serve_range`, `failed`, `shutdown`;
`contain` and `contained`; `MAX_CLIENTS` 8, `MAX_RANGES` 2), routed in
`server.rs` after the token check, then Origin (`403`), a complete head
(`400`), method (`405`: `GET` for the WebSocket, `GET`/`HEAD` for the
range), the feed's bounds or its failure (`503`); without a feed `404`
"telemetry is off (--no-telemetry)" (also on a one-shot's port until slice
3 gives the one-shots `--telemetry --listen`). The process's panic hook is
`kiseki_printer::panic_hook` (the same function in `main.rs` and the tests),
which records nothing for a contained panic. After a caught panic the
failure callback (`Feed::on_failure`, the daemon's `note`) logs the warn
event; `kiseki_monitor::feed::Hub::disconnect_all` (new, works on a
poisoned lock) drops the clients and closes the hub, so a client whose
handshake was under way at the failure is closed, not registered. A
`panic = "abort"` build is a compile error (containment needs unwinding).
`--no-listen` runs no feed (decision 6: no monitor client without the
port) and refuses `--telemetry-history-mb`. The 2-at-once bound covers every
`/monitor/history` request, not only thinning ones (any range may thin).
The `monitor` record's `status` stays `running` (no `new session` text:
the record's `session` already tells a page). `--telemetry[=...]` stays
in the daemon until slice 3 and adds the raw socket beside the sink;
`--monitor`/`--no-monitor` are refused with a hint to `--no-telemetry`.
Test hooks (feature `test-hooks`): `Feed::inject_panic(Inject::Thread |
Inject::Client)` and `DaemonHandle::inject_panic("kiseki-telemetry")` (the
sampler, through the job status it reads). Tests:
`kiseki-printer/tests/integration/monitor_feed.rs` and `panic_hook.rs`.

Slice 3 as built (K-669): `kiseki-cli monitor [--plain] [--record
FILE[.gz]] [--url [ws://]HOST:PORT[/PATH]] [--token-file FILE]`
(`monitor_cmd.rs`: a reader thread over `tungstenite::client` with
`Authorization: Bearer`, reconnecting every second, a `401`/`403`/`404`/`503`
explained in the status line; `monitor_tui.rs` is the old `tui.rs`, its
render snapshots in `kiseki-cli/tests/monitor-snapshots/`; `monitor` joined
`COMMANDS` and the macro-name warning list `CLIENT_WORDS`). `--record`
asks for `cap=0` and, after a reconnect, writes neither the backlog's
events nor an unchanged hello; `--plain` ends by itself when the feed says
`replay` `ended`. `kiseki-printer replay FILE [--speed N] [--no-skip]
[--listen ADDR:PORT] [--static DIR]` (`replay.rs`; default
`127.0.0.1:8780`, loopback warning otherwise): a threadless
`monitor::Feed` (`Feed::detached`, `push`, `set_status`) filled by one
paced thread (`recording::Pacer`) and the daemon's own `admit` bounds,
with `kiseki_httpd::static_file` for the app; `mode` `replay`, `ended`
at the end, the server keeps serving. A one-shot has the feed with
`--telemetry --listen ADDR` (`--telemetry` is a flag again, one-shots
only; the daemon refuses it; `--telemetry=...` is refused with a hint;
the one-shot's port serves the feed and a placeholder, no app). Removed:
the `kiseki-monitor` binary (`main.rs`, `source.rs`, `web.rs`, the
placeholder page, `ratatui` and `ctrlc` from the crate), the tap's
`Listen`, listeners, clients, event ring, `claim_socket_path`,
`MAX_CLIENTS`/`MAX_BACKLOG` and their tests, `TapOptions::listen`,
`BoundTap::socket_paths`, `kiseki_telemetry::default_socket`, the
systemd example and the deploy line; `tap.clients` is now 1 while the
sink is attached. The sample recording stays in `kiseki-monitor/testdata/`.

## 12. Decisions (DECIDED by the user, 2026-12-11, each as recommended)

1. **A panic in the feed** (safety rule). (a) halts the machine and exits,
   like every daemon thread; (b) is contained: logged, feed off until the
   daemon restarts, printing continues (section 4). **DECIDED (b)**: the
   feed shares no lock with the machine and is abandoned whole, so a
   diagnostic bug need not end a print; the sampler, which does hold the
   machine lock, still halts.
2. **Telemetry default in the daemon.** (a) on, `--no-telemetry` to turn
   off; (b) off, `--telemetry` to turn on. **DECIDED (a)**: the Monitor
   page works without setup, and the always-on cost is the sampler's 20 Hz
   copy that the recommended two-unit setup already paid.
3. **History memory default.** (a) 32 MB byte budget; (b) 64 MB (about 2
   hours on the Trident); (c) counts as today (up to about 52 MB of lines
   on the Trident, more on bigger printers). **DECIDED (a)**: fits a 512
   MB host with room; full 5 minutes plus about an hour of minima and
   maxima.
4. **The raw tap socket.** (a) removed: every reader uses `/monitor/ws`
   (one-shots with `--telemetry --listen`); (b) kept as an extra for
   one-shots and external tools. **DECIDED (a)**: one wire and one
   reader to keep in step, about 350 lines and the socket-path safety code
   gone.
5. **Where replay is served.** (a) `kiseki-printer replay FILE`, a
   one-shot that serves the web app and the recording's feed;
   (b) `kiseki-cli monitor --replay`, with a stated exception to "kiseki-cli
   is only the client of a running daemon". **DECIDED (a)**: the server
   code is already in `kiseki-printer`, and the binaries rule stays whole;
   the TUI watches a replay by connecting to it like to a daemon.
6. **How `kiseki-cli monitor` reaches the feed.** (a) the daemon's TCP
   port (`/monitor/ws`, token when the port needs one); (b) the Unix
   socket, through a new API method that streams the feed lines.
   **DECIDED (a)**: no new API surface, the same path as the page;
   a daemon run with `--no-listen` has no monitor client then, which is
   stated.
