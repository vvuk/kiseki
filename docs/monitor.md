# Monitor: telemetry tap, the daemon's feed, `kiseki-cli monitor`

Live statistics while a print runs: queue health, segment rates, motion,
links, clocks, heaters, events. Bean ksk-5pdk.

User decisions (2026-11-28): the host renders nothing and spends as close
to nothing as possible on the monitor; there is a terminal UI (useful over
ssh) and a web UI with real charts (part 2: `web/`, see "Web UI" below).
Decided by the user on 2026-12-11 (`docs/monitor-in-daemon-proposal.md`):
the feed runs **in the daemon process** and is served on its TCP port;
the terminal UI and recording are `kiseki-cli monitor`; a recording is
served by `kiseki-printer replay`. There is no `kiseki-monitor` binary and
no raw telemetry socket any more (slice 3). This page describes what is
built.

The tap is a **diagnostic stream, not the host's public API**
(`docs/extensions-and-api.md`): fields may change with any release.

## Parts

| part | where | what |
|---|---|---|
| stream format | `crates/kiseki-telemetry` | record types (serde), `FORMAT` |
| tap | `crates/kiseki-machine/src/telemetry.rs` | sampler thread, `Machine::telemetry_snapshot`, `Machine::telemetry_hello`; hands lines to an in-process sink |
| host | `kiseki-printer` (daemon: on unless `--no-telemetry`; a one-shot with `--telemetry --listen ADDR`) | starts the tap and the feed |
| daemon feed | `crates/kiseki-printer/src/monitor.rs` | the `monitor-feed` thread, history, `/monitor/ws` and `/monitor/history` on the TCP port; panics contained |
| monitor library | `crates/kiseki-monitor` | `history`, `feed` (hub, WebSocket loop, range reply), `recording` (gzip files, replay pacing); no binary |
| terminal client | `crates/kiseki-cli` (`monitor`, `monitor_cmd.rs`, `monitor_tui.rs`) | WebSocket reader, TUI, `--plain`, `--record` |
| replay | `crates/kiseki-printer/src/replay.rs` (`kiseki-printer replay FILE`) | the feed code over a recording, plus the web app's files |
| in-process sink | `telemetry.rs` `TapOptions::sink` | the sampler's `try_send` channel to the feed |

## Running

```sh
# Simulated Trident print, held to real time so it can be watched (the
# daemon has the feed by default; a one-shot needs --telemetry --listen):
kiseki-printer --config configs/printers/trident-manta-ebb36.kdl --sim \
    --telemetry --listen 127.0.0.1:8780 --pace 1 run configs/printers/test-print.gcode
# In another terminal (same machine, or --url HOST:PORT; --token-file FILE
# where the daemon needs a token):
kiseki-cli monitor
# Summary lines instead of the UI; record (gzip when the name ends in .gz):
kiseki-cli monitor --plain --record run.jsonl.gz
# Replay a recording: the web app and the feed on 127.0.0.1:8780 (build
# web/ first), then watch it in a browser or with kiseki-cli monitor:
kiseki-printer replay run.jsonl.gz --speed 4
```

`kiseki-cli monitor [--plain] [--record FILE[.gz]] [--url [ws://]HOST:PORT[/PATH]]
[--token-file FILE]` reads `/monitor/ws` of the daemon's TCP port (default
`127.0.0.1:8780`; `--url` also takes the feed path). A daemon with no TCP
port (`--no-listen`) has no monitor client. The first line of
`--token-file` is sent as `Authorization: Bearer`; a port that needs a
token and gets none says so (`401`) in the status line. There is no TLS: a
tunnel gives it. The reader reconnects every second while the daemon is
away (a connect gives up after 2 s); a daemon restart is a new stream (a
new hello): the history is dropped and the TUI starts over.

`--record` asks for `cap=0`: the hello and the events come, the backlog's
snapshots do not, so a recording holds the live stream only. After a
reconnect the backlog's events are written unless the recording has them
already (the events from the gap are kept; the last 4096 event lines are
remembered, so an older one the backlog still holds can be written twice),
and a hello only if it differs from the last. It is written until `q`, Ctrl-C, SIGTERM, or the
end of a replay (`--plain` exits by itself when a replay says `ended`); the
gzip trailer is written then.

`--pace N` (N >= 0.01) holds a virtual-time simulation to N times real time (a daemon
participant sleeps in real time while it holds the run token, so the
interleaving is that of an unpaced run with the same daemon). Without it a
simulation runs as fast as the CPU allows and the monitor sees snapshots
every 50 ms of *virtual* time, far faster than real time (they are dropped
when the monitor cannot read them fast enough). `--realtime` (real-time
simulation) works with the tap too.

At most 8 feed WebSockets are served at once; a ninth is `503`.

### TUI

Default when stdin and stdout are terminals (`--plain` or no terminal: a
summary line per second, ending with the longest motion pass and longest link send of the last second; `kiseki-cli monitor`). Panels: header (printer, machine state, job,
progress gauge, ETA, window, dropped snapshots); queued motion per device
over time with the guarantee line; per-motor queue fill heat strip (segments
outstanding / queue depth, red = low, the worst moment per column) for the
selected device; toolhead speed and planned-ahead over time; segments/s per
device (1 s mean) against the link limit with sparklines, merge share, step
rates and directions per motor; links and clocks table (bytes and messages
per second over 1 s, clock ppm, uncertainty, round trip, drops, relay counts,
the tap's own lock hold in the title); the queue chart plots the least queued
motion of each interval; a fan shows the duty it runs at, and while held
on (heater link or cooling backstop) the heater's name, or `(held)`
without one;
heater temperatures and targets over time; events. Keys: `space`/`p` pause
the display (data keeps arriving), `+`/`-` window 10 s .. 30 min, `tab`/`d`
next device, `q`/`esc`/Ctrl-C quit. Below 120x40 a compact layout (queue
chart, heat strip, speed sparkline, thermal line, events) fits 80x24.

### Web (the daemon's port, or `kiseki-printer replay`)

One port, three kinds of request. The feed and the range are answered as
below; every other path is a file of the built web app (the daemon's
`--static DIR`, else the first `web/dist` with an `index.html` next to the
binary or up to three directories above it, else the source tree's
`web/dist`; without any, a placeholder page that says how to build it).

**`GET /monitor/ws[?full_s=60&every_s=1&cap=3600]`** is a WebSocket, one JSON text
message per record (the tap's lines unchanged, plus one record only the
monitor writes). A new client gets, in this order:

0. `{"type":"monitor","mode":"live"|"replay","status":"...","ended":bool,"session":N,"dropped":N}`
   (`feed::MonitorStatus`, checked against the page's types by
   `tests/schema.rs`), the monitor's own state, written only by the monitor
   and sent again whenever it changes: what the feed is (`live`, or `replay` with `ended`); `session`,
   bumped whenever the monitor starts a new stream (a different hello, or
   `seq`/time going backwards: a second print with an identical hello, a
   restarted host); `dropped`, gaps in the tap's `seq` as the monitor
   received it at full rate (thinning is never counted). On a new session
   this record goes out **before** the new stream's hello and snapshots, so
   a page clears on it. Earlier sessions are not kept: the history, the
   backlog and `/history` hold the current session only;
1. the `hello` (absent only before the feed has seen one);
2. a bounded backlog of snapshots, oldest first: every snapshot of the
   last `full_s` seconds (default 60; the web page asks for 600) at full
   rate as far as the history holds them so, then **two per `every_s`
   seconds** (default 1) before that, at most `cap` (default 3600, largest
   20000; the oldest are left out first). Thinning never picks: each bucket
   becomes a synthetic snapshot at its first time carrying every numeric
   field's minimum and one at its last time carrying every maximum
   (`history::thin`), so a queue dip or a lock-hold spike survives, and
   cumulative counters stay exact at both ends (rates over a bucket are its
   mean). Positions (`toolhead_mm`, `extruder_mm`, `usteps`), the job and
   the state come from the real first and last snapshot. A page must not
   count `seq` gaps in the backlog as drops;
3. every event kept (500 at most), oldest first;
4. **`{"type":"backlog_end"}`**: everything before it is history, everything
   after is live;
5. live records as they arrive.

A snapshot may arrive in both the backlog and the live part (a record
arriving during the copy): key snapshots by `seq`. A new `hello` in the live
part is a new stream (a different printer or a restarted host): clear. The
monitor sends a `hello` only when the stream is new: a reconnect to the same
tap sends nothing, and a restarted tap that sent no hello gets the stored one
re-sent before its first snapshot. A slow client loses live records (256
queued per client) and is disconnected after a 2 s blocked write.

**`GET /monitor/history?from=T&to=T[&step=S]`** answers with NDJSON
(`application/x-ndjson`), the same lines: every snapshot with
`from <= t_s <= to` (the tap's `t_s`, seconds), thinned to two (minima,
maxima, as above) per `step` seconds, and the events of the range, ordered
by `t_s`. Without `step` it is chosen so that at most 3600 snapshots come
back; with it at most 20000. The UI's zoom-out and scroll-back use it (the
feed keeps 5 minutes at full rate and, in the daemon's default budget,
about an hour as per-second minima and maxima). A bad number is `400`.

A WebSocket client that has had nothing for 30 s (`feed::PING_EVERY`) is
sent a ping (the daemon's sampler sends 20 Hz always; a finished replay
sends nothing). Neither a ping nor a record finds a client gone without a
FIN (a suspended laptop, a phone off the network) at once: a write to it
succeeds into the local send buffer. The stream fills that buffer (how
soon depends on the socket's buffer size), the next write blocks, and
after the 2 s write timeout the client is dropped and its places freed.
There is no read deadline on the client.

Static files: `index.html` and other unhashed files are sent with
`Cache-Control: no-cache`, files under `/assets/` (content-hashed names)
with `public, max-age=31536000, immutable`; the feed and the range with
`no-store`.

Memory: the daemon's history holds lines only (no parsed snapshots; the
line is about 2.5 KB on the sample recording's Trident), bounded by a byte
budget (below); `kiseki-cli monitor` keeps its own parsed copy, bounded by
the history's counts (up to 6000 full-rate entries and 14400 decimated
ones, `2 x OLD_CAP`, about 52 MB of lines alone at the Trident's line
size, more with the parsed structs) in its own process. The history lock is
held only to copy pointers, so a new client cannot stall the feed.

### The feed in the daemon

`kiseki-printer` (the daemon) has telemetry on by default
(`--no-telemetry` turns it off; `--no-listen`, with no TCP port to serve it
on, runs no feed; a one-shot `run`/`exec` has it with `--telemetry` and
`--listen ADDR`, and `--telemetry` alone is refused: nothing would read it): its tap has the in-process sink, which the
sampler treats as a client that is always connected (20 Hz), and the
`monitor-feed` thread (`crates/kiseki-printer/src/monitor.rs`, a plain OS
thread, never a clock participant) pushes every record into a line-only
history and fans it out to the WebSocket clients. The routes are answered
on the daemon's TCP port by `kiseki_monitor::feed` after the daemon's
token check, Origin rule (a page of another site cannot read the feed) and
method check (`GET` for the WebSocket, `GET` or `HEAD` for the range):

| case | answer |
|---|---|
| `--no-telemetry` (and a one-shot without `--telemetry`) | `404` `{code: "not-found", message: "telemetry is off (--no-telemetry)"}` |
| no valid token where one is needed | `401`, as `/api/` |
| `Origin` not the daemon's own (or allowed) | `403` |
| non-`GET` WebSocket, non-`GET`/`HEAD` range | `405` |
| 8 feed WebSockets open, or 2 range requests running | `503` `busy` ("too many monitor connections (8)", "too many monitor history requests (2)") |
| the feed failed (below) | `503` `io` "the monitor failed (...): restart the daemon to get it back" |

Each feed WebSocket is one of the server's 64 connection places and one
thread. The `monitor` record says `mode` `live`, `status` `running`.

History: `--telemetry-history-mb N` (default 32, 4 to 1024): line bytes
plus 100 bytes per entry; the full-rate tier keeps at most 5 minutes or
half the budget, the decimated tier (a min/max pair per second) the rest,
oldest dropped first; events (500 at most) are outside the budget. With the
measured 2548-byte Trident line, 32 MB holds the full 5 minutes (about
15 MB) and about 55 minutes of minima and maxima. The history lives in
memory only: a daemon restart starts empty. A `session.reconnect` starts a
new stream (a new hello), which the pages see as a new session.

Panics (safety rule, `docs/decisions.md`, decision 1 of 2026-12-11): every
piece of feed code runs inside `monitor::contain`, which sets a
thread-local mark and catches the unwind: the feed thread's whole body,
and on a connection thread the WebSocket loop and the range reply. The
daemon's panic hook (`kiseki_printer::panic_hook`) prints a panic with the
mark set and records nothing else, so it neither starts the exit timer nor
halts the machine. After a caught panic the feed is failed for good: the
clients' queues are dropped (their loops end), the feed thread ends (so
the sampler loses its sink and falls back to its 500 ms watch), both paths
answer `503`, and a `warn` event "monitor failed: ...; telemetry off until
the daemon restarts; printing is not affected" goes to the log and the
control page; no automatic restart. The feed shares no lock with the
machine or the daemon core; the sampler only `try_send`s to it. A panic
anywhere else, the sampler included (it holds the machine lock), halts the
machine and exits 70 as before. An abort (allocation failure, stack
overflow) is not contained; the byte budget bounds the feed's memory.

### Web UI (`web/`)

A Svelte 5 + TypeScript app (`web/README.md`: build, dev server, checks).
Hash-routed app shell (`#/monitor`; `#/control` is the daemon's page,
fed by `kiseki-printer` and not by the monitor: `docs/user/06-running-kiseki.md`;
a configuration section later). Colour has a fixed meaning: one colour per device on every chart,
amber for a warning (guarantee line, a drop), red for a fault; series
within one panel (motors, heaters) use a separate palette. Dark and light
follow the system; the "Theme" button forces one (remembered per browser).

* **Status strip** (always at the top): one tile per device with the
  queued motion now and its least over the last 10 s against the guarantee
  (red below it, amber within 1.2x), speed and planned-ahead, each heater
  (temperature, target, duty; amber more than 10 °C off target), each
  device's link (round trip, drops; red when failed), each with a 60 s
  sparkline. Answers "is this print healthy?" at a glance.
* **Empty states**: without a stream the page says whether it waits for
  the monitor or for the host, and how to start a print with telemetry.
* **Header**: printer, machine state, connection (`live`, `loading` the
  backlog, `reconnecting` with backoff 0.5 s to 8 s, `host away` when the
  monitor has lost the tap, `replay`/`replay ended`), job file and state
  (heater it waits for), progress bar, layer, Z, elapsed, remaining, line.
* **Toolbar**: window 30 s / 2 min / 10 min / all (keys 1-4, also after
  clicking a button), pause (space: the whole page freezes, charts,
  numbers and bars together; data keeps arriving), zoom out (`-`), reset
  zoom (Esc), device show/hide, real drops only: "snapshots missing (tap)"
  from the monitor's `dropped`, "lost on the way to this page" from `seq`
  gaps in live records. Dragging across a chart zooms every chart to that
  range; a range older than the page holds is fetched from `/history`
  with one request per zoom (only the chart the drag started on acts,
  never two requests at once, a range already asked for is not asked
  again).
* **Queue health**: least queued motion per interval per device
  (`queued_min_interval_s`), dashed the least since start, the guarantee
  as a threshold line; per device the labelled pairs now / least / time
  below the guarantee. "No motion queued" over the chart while idle.
* **Segment queues**: per motor, `outstanding / queue_depth` as a heat
  strip over the window (least fill per 3 px column, device colour from
  light to full; blank while no run streams) and the current fill. Few
  segments queued is normal (merged segments are long): starvation shows
  in Queue health, in time, not here.
* **Toolhead**: the last 30 s of the XY path, square, coloured by speed,
  travel (no extrusion between two samples) thin and dashed, fitted to
  the path (the hello carries no bed size yet: bean ksk-tcro).
* **Motors**: step rate per motor (1 s mean, signed).
* **Motion**: toolhead speed; segments/s per device (1 s rate from the
  `segments` counters), scaled to the data (an off-scale link limit is an
  edge label) with link use as a percentage of each link's limit below it;
  planned ahead against
  the lookahead window; merged share; window, pending, moves.
* **Links and clocks**: tx/rx bytes/s (1 s rates from the counters),
  clock round trip and uncertainty per device (1 s means); a table (stacked
  label/value pairs on a phone) with messages/s,
  drift, RTT (window minimum), drop counters, link state; relay counts.
* **Thermal**: temperature with dashed target per heater, duty; fans
  (the duty they run at; while a heater link holds one on, a muted tag
  names the heater, with the set duty in its tooltip).
* **Events**: newest first; selecting one zooms to +-15 s around it. Every
  chart marks events on its time axis (grey info, amber warn, red fault).
* **Host cost**: the tap's lock hold per snapshot and its maximum against
  the 500 us budget of hardware test 141.

Legends show the newest value of each series ("now") and, while hovering,
the values at the cursor; the crosshair is synchronised across charts.
Charts are created once per stream (or device set or theme) and fed
decimated data (min and max per 2 px column) at most 20 times a second;
the page keeps 30 min at full rate and beyond that thins the oldest half,
every four samples into two (minima at the first time, maxima at the
last; positions picked), so no dip is ever thinned away. The page resets
on a new `session` in the monitor record, and as a fallback (an older
monitor) when `seq` or time go backwards outside the held range. Rates are computed client-side over 1 s from the
cumulative counters. A hello with an unknown `format` shows a message and
nothing else.

### Record and replay

`kiseki-cli monitor --record FILE` writes every line received (the hello
included, no backlog snapshots); gzip when FILE ends in `.gz`.
`kiseki-printer replay FILE [--speed N] [--no-skip] [--listen ADDR:PORT]
[--static DIR]` (gzip detected; default `127.0.0.1:8780`, no machine and
no config) plays a recording through the same feed code the daemon uses
(a history with the default 32 MB budget), at the recorded spacing
divided by `--speed` (default 1; 0: as fast as possible); gaps over 2 s are
skipped, said in the `monitor` record's `status` (`--no-skip` plays them).
The `monitor` record says `mode` `replay` and, once the recording is over,
`ended` `true`; the server then keeps serving until stopped (SIGINT or
SIGTERM). It serves the web app's files too, so the Monitor page works
offline (no token, no `/api/`: the Control page has nothing to talk to);
`kiseki-cli monitor --url 127.0.0.1:8780` watches it as a daemon. A
file whose first line is not a monitor record is refused at start ("not a
recording"). A non-loopback `--listen` prints a warning: no
authentication, and no `Origin` check either (the recording is read-only
and public by its nature). SIGINT or SIGTERM stops playing within about
100 ms even in the middle of a long wait. Lines over
1 MiB are refused. Sample: `crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz`
(about 75 s of a simulated Trident print: the end of heat-up, layer 1 and
part of layer 2 of `configs/printers/test-print.gcode`; snapshots before
t = 150 s removed, the events kept).

## Stream format (`FORMAT` 1)

Newline-delimited JSON, one object per line, each with `"type"`: `hello`,
`snap`, `event` (and `backlog_end`, written only by the feed). Readers ignore unknown fields and default missing ones,
so fields are added without a format change; `FORMAT` changes when a field
changes meaning or is removed, unless a reading rule covers both meanings
exactly. One such rule: `fans[].duty` was the set duty before
`fans[].set_duty` existed, so a reader takes the running duty as
`set_duty` absent and `forced` ? 1 : `duty`, and the set duty as
`set_duty` if present, else `duty` (`kiseki-cli monitor` and the web Monitor
page both do). Units are in the names: `_s` seconds, `_us`
microseconds, `_mm` millimetres, `_c` °C, `_per_s` per second; duties and
shares 0..1. Unknown or non-finite numbers are `null`. Times `t_s` are
host monotonic seconds since the tap started (virtual seconds in a
simulation: hello `virtual_time`). Rates are over the interval since the
previous snapshot *of this tap* (the first snapshot after a client
connects has none): **one 50 ms interval is bursty** (credit comes back in
quarters of the queue; a link shows 0 B/s, then a burst), so average
client-side over about 1 s, as the TUI does. Counters named "since machine
bring-up" are the machine's lifetime counters (homing included), not
counted from when a client connected, and are never reset; the one reset
field is `queued_min_interval_s`.

### `hello` (first record of every connection)

| field | meaning |
|---|---|
| `format` | `FORMAT` |
| `source` | writer, e.g. `kiseki-cli 0.1.0` |
| `printer` | config file stem |
| `virtual_time` | the host runs in virtual time |
| `interval_s` | nominal snapshot interval (0.05) |
| `min_queue_time_s` | queued-time guarantee per device |
| `max_planned_ahead_s` | lookahead window time |
| `horizon_s` | commit horizon |
| `devices[]` | `name`, `board`, `link` (`usb`, `can`, `uart`, `sim`), `queue_depth` (segments per motor), `motion_hz`, `seg_rate_queue_per_s` (per moving motor, from the guarantee), `seg_rate_link_per_s` (device link), `motors[]` (`name`, `index`, `usteps_per_mm`) |
| `heaters[]`, `fans[]` | names, snapshot order |
| `fan_heaters[]` | the heater each fan is linked to (`null`: none), same order as `fans[]`; absent from an older stream |

After the hello a new client gets the last 64 events (see `event`).

### `snap`

| field | meaning |
|---|---|
| `seq` | 1, 2, ... per tap; a gap is a dropped snapshot |
| `t_s` | see above |
| `print_time_s` | print time of the streaming run as the planner counts it, `null` without one. With input shaping or pressure advance on, the devices run the common delay `D` (typically 10 to 20 ms) behind it; the positions in the same snapshot are the real, delayed ones |
| `state` | machine state as printed (`ready (motors enabled)`, `faulted (reason)`, `shut down`, ...) |
| `job` | `null`, or `name`, `state` (`printing`, `pausing`, `paused`, `done`, `cancelled`, `failed: ...`), `line` (executed), `total_lines`, `layer`, `progress` (executed bytes share), `z_mm`, `elapsed_s`, `paused_s`, `remaining_s`, `waiting` (display text of a wait: `heating hotend` for M109/M190, `waiting for sensor chamber` or `waiting for heater bed` for `TEMPERATURE_WAIT`) |
| `motion.idle` | nothing queued or moving |
| `motion.ahead_s` | motion queued ahead of the devices (committed + planned) |
| `motion.pending` | items not yet in the lookahead window |
| `motion.window` | moves in the lookahead window |
| `motion.toolhead_mm` | X, Y, Z now (`null` per unhomed axis), from the streams and clock models |
| `motion.extruder_mm` | extruder position (machine frame) |
| `motion.speed_mm_s` | XYZ speed over the interval (homed axes only; none when no axis is homed or when an axis became homed in the interval: a position set by bring-up or homing is not a speed) |
| `motion.moves`, `runs`, `planned_s` | since machine bring-up |
| `motion.segments`, `segments_per_s` | sent, all devices |
| `motion.merged_share` | pieces absorbed by merging / (absorbed + segments generated), moves since machine bring-up |
| `motion.last_fault` | last fault or abort while a run streamed |
| `motion.pass_max_us`, `motion.wake_late_max_us` | stall diagnostics (K-698), per snapshot interval (reset at each snapshot): the longest single motion-thread pass, and the largest lateness of a wake (the instant the thread came out of its wait minus the wake the pass before returned, the 1 s watchdog cap included; 0 when kicked earlier; not measured while it waited for a kick only). Both are taken before the wait for the daemon's state lock, so that wait counts in them. A pass blocked in a link write shows in the next snapshot, which is itself delayed by the lock the pass holds. Absent (`null`) in older recordings; in a simulation they are virtual time |
| `devices[].queued_s` | least queued motion over the device's motors at the last measurement (`null`: no run streams) |
| `devices[].min_queued_s` | least since machine bring-up (compare with `min_queue_time_s`) |
| `devices[].queued_min_interval_s` | least queued motion over **every** feed measurement since the previous snapshot (reset by the tap; `null`: none in the interval): sampling `queued_s` at 20 Hz misses dips between samples, this does not |
| `devices[].below_guarantee_s` | time below the guarantee since machine bring-up |
| `devices[].segments`, `segments_per_s` | sent |
| `devices[].link` | host side of the link: `tx_msgs`, `tx_bytes`, `rx_msgs`, `rx_bytes` (datagrams, before link framing) and their `_per_s`; `prio_written`, `prio_failed`, `alive_dropped`, `stop_dropped`, `prio_max_wait_s` (stop/keepalive writer), `inbox_dropped` (received datagrams the client did not read), `failed`; per interval `send_us` (total time inside the link's `send` calls, priority writes too) and `send_max_us` (longest single send), and `tx_timeouts` (serial writes that timed out since the link opened; `null` for links that do not count them) |
| `devices[].inflight`, `devices[].inflight_max_interval` | requests in flight (limit 128) at the snapshot (`null`: no run streams) and the most seen right after the sends of a motion pass during the interval |
| `devices[].clock` | `ppm` (rate error), `uncertainty_us` (`null` until the model has two samples), `samples`, `rtt_us` (newest clock exchange), `min_rtt_us` (window) |
| `devices[].motors[]` | `outstanding` (sent, not reported completed; `null`: no run), `credit` (depth - outstanding), `waiting` (generated, not sent), `usteps` (position now), `steps_per_s` (signed: direction) |
| `relay` | `stops` forwarded, `alive_forwarded` keepalives |
| `heaters[]` | `temp_c`, `target_c`, `duty` (applied) |
| `fans[]` | `duty` (the duty the fan runs at; while `forced` at least the held duty: the heater link's `on-duty`, 1 by default and for the cooling backstop), `set_duty` (what was set: M106, a rule), `forced` (the heater link, or the device's cooling backstop, holds the fan on whatever was set); both duties are fractions of the fan's `max-power` |
| `tap` | the tap itself: `hold_us` (real time the machine lock was held for this snapshot's copy), `hold_max_us` (largest since the tap started), `clients` (1 while the feed is attached) |

### `event`

`t_s`, `level` (`info`, `warn`, `fault`), `source` (`machine`, `job`,
`queue`, `device N`), `message`. Derived by the tap from consecutive
snapshots: machine state changes, job state changes, a new `last_fault`
(fault when the machine is faulted, else warn), a device first falling
below the guarantee, a link failing. They are derived whether or not a
feed is attached, so a late feed sees what happened before it started: the
tap keeps a queue of the last 64 events and hands it over after the hello
(before the first snapshot). With no sink the tap looks at the machine
every 500 ms (state, last fault, guarantee counters, link failures), so a
fault is dated to within 500 ms, a transient shorter than that can be
missed, and anything sticky (a fault, a failed link) cannot.
The first look emits the current machine and job state.

## Cost and isolation

* **No tap, no cost**: without a tap (`--no-telemetry`; a one-shot
  without `--telemetry`) nothing is constructed; the
  only additions on the machine's paths are counter arithmetic (hub rx
  counters are atomics bumped *after* the stop relay has seen the
  datagram, so nothing sits in front of the relay).
* **Tap, no sink**: every 500 ms one short machine-lock hold for a few
  fields (the event queue), on a daemon thread (a daemon participant in a
  virtual world).
* **With a sink**: every 50 ms the sampler takes the queue lock (one
  length read) and the machine lock once for a copy: counters, the
  per-motor stream fill, the motors' live positions (the same evaluation
  `Machine::position` does), clock model numbers (`ClockModel::min_rtt`
  scans the 128-sample window), heater and fan fields, hub counters. That
  lock is the one the motion thread holds while it plans and feeds; the
  motion thread can wait for it for at most that copy. The copy is
  timed (real time, in virtual runs too) and reported in every snapshot as
  `tap.hold_us` and `tap.hold_max_us`; hardware test 141 reads it on a Pi 5
  and requires `hold_max_us` under 500. Estimated 5 to 15 us on a desktop
  and 20 to 60 us on a Pi 5 for the Trident (a dozen small allocations;
  no I/O, no link lock).
  Rates, events and JSON run after the lock is released.
* **Never back-pressure**: the sink is a bounded channel the sampler only
  `try_send`s into (64 deep); a snapshot is dropped when it is full or
  hello and events still wait (the feed counts the `seq` gap); a feed
  that is gone removes the sink. A slow WebSocket client loses live
  records in its own queue and never slows the feed thread.
* **Cannot fault the machine**: the tap only reads; the feed's panics are
  contained (above).
* **Feed bounds**: 8 feed WebSockets and 2 range requests at once.
* **Counters added for it**: hub links count written bytes (under the
  existing per-message stats lock) and received datagrams/bytes (atomics); the segment generator counts merged pieces; the queue
  totals generated segments and merged pieces as moves commit.
* **Daemon**: the in-process sink is always attached, so the
  daemon samples at 20 Hz whenever a machine is up (the cost below "With
  clients"), whether or not a page is open.
* **Determinism**: the tap is off unless asked for (on by default in the
  daemon). With it on, the run
  stays deterministic (the sampler is an ordinary participant) but is not
  the same interleaving as an untapped run: the sampler takes the machine
  lock, which costs no virtual time but can reorder events at the same
  instant. `crates/kiseki-machine/tests/integration/telemetry.rs` runs the same
  scenario twice tapped (identical plan, queue minima, guarantee times,
  sync checkpoints), twice with no tap constructed (identical in all of
  that), and compares tapped with untapped (identical plan, queue minima
  within 1 ms). `--pace` only stretches real time (it sleeps holding the
  token, at most 5 s a step); its wakeups reorder events like the tap's.

## Not covered (yet)

* **Device-side counters** (a wire change, later phase, bean ksk-7h4j):
  motion tick time against its budget, tick overruns, step-slot use per
  tick, CAN interrupt latency, main-loop headroom, device queue
  underruns as the device sees them.
* **Transport counters below the hub**: `SerialLinkStats` (CRC, COBS,
  overflow, write timeouts) and `CanLinkStats` (loss events, duplicates,
  malformed, foreign frames) live inside the split link halves owned by
  the hub's reader and writer threads; exposing them needs a shared stats
  handle from `SplitLink` (bean ksk-7h4j). CAN has no retransmits to count.
* **Planner internals** that are not counters: per-move junction speeds
  and limits (which limit bounded a move), lookahead replans. Cheap to add
  as counters if wanted.
* **Wall-clock timestamps**: `t_s` is monotonic; recordings carry no date.
* **Control**: the tap is read-only; pause/cancel are on the CLI and, for
  a printer run by `kiseki-printer`, on its API.
