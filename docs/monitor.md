# Monitor: telemetry tap, the daemon's feed, `ks monitor`

Live statistics while a print runs: queue health, segment rates, motion,
links, clocks, heaters, events. The host renders nothing and spends as
little as possible on it. The feed runs **in the daemon process** on its
TCP port; the terminal view is `ks-tui`'s Monitor tab (`ks monitor` on
a terminal starts it); the one-line summary and recording are
`ks monitor --plain` and `--record`; a recording is served by
`ks-printer replay`; the web UI is `web/` ("Web UI" below).

The tap is a **diagnostic stream, not the host's public API**: fields may change with any release.

## Parts

| part | where | what |
|---|---|---|
| stream format | `crates/kiseki-telemetry` | record types (serde), `FORMAT` |
| tap | `crates/kiseki-machine/src/telemetry.rs` | sampler thread, `Machine::telemetry_snapshot`, `Machine::telemetry_hello`; hands lines to an in-process sink |
| host | `ks-printer` (daemon: on unless `--no-telemetry`; a one-shot with `--telemetry --listen ADDR`) | starts the tap and the feed |
| daemon feed | `crates/kiseki-printer/src/monitor.rs` | the `monitor-feed` thread, history, `/monitor/ws` and `/monitor/history` on the TCP port; panics contained |
| monitor library | `crates/kiseki-monitor` | `history`, `feed` (hub, WebSocket loop, range reply), `recording` (gzip files, replay pacing); no binary |
| terminal view | `crates/kiseki-tui` (`feed.rs`, `monitor.rs`) | `ks-tui`'s Monitor tab: its own feed connection on a helper thread, six panels ("Terminal view" below) |
| terminal client | `crates/kiseki-cli` (`monitor`, `monitor_cmd.rs`) | on a terminal: starts `ks-tui --tab monitor`; else WebSocket reader, `--plain`, `--record` |
| replay | `crates/kiseki-printer/src/replay.rs` (`ks-printer replay FILE`) | the feed code over a recording, plus the web app's files |
| in-process sink | `telemetry.rs` `TapOptions::sink` | the sampler's `try_send` channel to the feed |

## Running

Commands, options and keys (`ks monitor`, `--plain`, `--record`,
`ks-printer replay`, `--sim-pace`): [user/14c-other-command-line-tools.md](user/14c-other-command-line-tools.md)
"Telemetry and the monitor". Facts the feed relies on: a virtual-time
simulation without `--sim-pace N` runs as fast as the CPU allows, so the
feed sees snapshots every 50 ms of *virtual* time and drops what a client
cannot read; a recording writes the backlog's events on a reconnect unless
it has them (the last 4096 event lines are remembered); at most 8 feed
WebSockets are served at once (a ninth is `503`).

### Terminal view (`ks-tui`, Monitor tab)

The tab opens its own connection to `/monitor/ws` the first time it is
shown, on a helper thread (`feed.rs`); the main thread only takes what
the thread handed over, at most 400 records per poll. The address is
`--monitor-url` (default: the `--http` address; `none` turns it off);
the credential is `--token-file`, `--token` or `KISEKI_TOKEN`, else the
default password, sent only in the `Authorization` header (it is in no
state text, error or `Debug`). It goes to whatever host `--monitor-url`
names, in clear: `ws://` has no TLS. The request asks for 60 s of
backlog at full rate, then one snapshot a second, 1,800 at most
(`?full_s=60&every_s=1&cap=1800`).

Everything taken from the server is bounded, in bytes of what is held
(the parsed form included):

- the handshake's answer: 64 KiB within the 2 s connect wait;
- a message: 64 KiB (16 times the largest real snapshot, 4.0 KB with
  two devices and every field set; a longer one ends the connection) and 2,048 JSON objects
  and arrays, counted before it is parsed; a snapshot or hello names at
  most 32 devices of 32 motors, 64 heaters, 64 fans and 16 load cells, a
  snapshot no more than its hello, and a `load_cell` record at most 1,024
  readings and 64 marks of a cell the hello names. Anything over is not a
  record;
- an event's text: its message is cut to 256 bytes, its source and
  level to 64;
- the channel to the main thread: 1,024 records and 2 MiB. When it is
  full the thread stops reading the socket until there is room, so the
  backlog is never dropped for lack of room;
- the backlog: 4,000 records; live records: 200 a second, `load_cell`
  records included (one cell streaming adds 20 a second). Over these:
  dropped and counted. The backlog sends the `load_cell` records last,
  so over its cap they are what is dropped, not the events.

Dropped records and messages that are no record (not the feed's own
`monitor` line) are counted; Events' title shows both counts when not
zero.

All the tab holds of the feed is bounded by 42 MiB: the history's
snapshots, lines and parsed (20 MiB), a reconnect's backlog held apart
(6 MiB), the events of both (4 MiB), the `load_cell` records of both
(2 MiB, lines and parsed), the channel (2 MiB), the message
being read and parsed (2 MiB), and 6 MiB for what the allocator keeps of
the memory the messages churn through. A flood that fills every part
(real TCP, 60 KB messages, 120 s) grew `ks-tui` from 13 MB to 49 MB
resident.

Time: no complete message for 10 s ends the connection, whatever rate
the bytes trickle in at (the deadline is checked on every read of the
socket), so a message has at most 10 s from its first byte; waiting for
room in the channel does not count. Attempts back off from 1 s, doubling
to 30 s, back to 1 s after a connection that held 10 s and gave a
snapshot (a server that accepts and stays silent keeps backing off). A
refusal (`401`, `403`, `404`, a redirect) is said and asked again after
30 s; a redirect is said with where the server redirected and not
followed. `503` is retried. Leaving the tab's program shuts the socket
down at once; the thread ends within its 250 ms read poll. The lookup
of the feed's host name has no time limit (the system resolver); only
the feed's thread waits on it.

The tab keeps a `History` within its 20 MiB (the newest at full rate in
half of it, 300 s at most, then two a second, 30 min at most). The
telemetry hello names no instance, so a restarted daemon with the same
config sends the same hello as before. A reconnect with the hello held
therefore holds the new backlog apart until it shows a snapshot the
history holds at full rate, with the same `seq` and the same line: then
the history continues (with a pause kept) and the backlog's snapshots
held already are skipped. A backlog that passes the newest `seq` held, or
ends, without one is another stream: it replaces the history, a pause
is released, and Events says `feed reconnected: …, so the history held
was cleared (it may have been another run)`. A different hello, or a
`seq` that goes back within a stream, is a new stream too, said as
such. Until the backlog decides, nothing held reads live.

The data reads live only while records that add data (a newer snapshot,
a new event, after the backlog) came within 2 s; otherwise it is stale:
dimmed, and each panel's first row says `STALE: no data for …` with the
connection's state. A feed connected with no snapshot yet says so. A
value that is not finite or out of its plausible range is counted, said
and never drawn or used for a chart's scale.

The tab strip's right side names the feed's address on the Monitor tab,
and, for a host other than this computer, that the token or default
password goes there in clear. When the feed is not the session's daemon
(its address is not `--http`, or its hello names another printer than
the top bar), every panel's first rows say `feed: ADDRESS: not the
printer in the top bar; the stop acts on PRINTER`; a recording (the
feed's `monitor` line says `replay`) is said as `a recording, not live`
and never reads live. The emergency stop always acts on the session's
daemon, the printer in the top bar.

Panels (each basic and zoomed): Queue health (queued time per device,
the guarantee dotted; zoomed: a table with the least in the window and
ever, time below the guarantee, messages in flight), Toolhead speed
(speed, position, planning; zoomed adds planned ahead over the window,
segment and merge rates, the last fault), Segment queues
(each motor's outstanding segments on the picked device, segments a
second against the link's limit; zoomed: fill over the window and steps
a second), Heaters (temperature and target; zoomed adds power; a line
per load cell: its newest reading at the cursor or the end, the tare of
its approach and the counts from it while the approach ran, the readings
in the window and the readings and marks lost), Links
and clocks (round trip, jitter, drift per device, host timing; zoomed:
round trip and longest send, longest motion pass and latest wake over
the window) and Events. The stream does not carry each device's load
yet. Keys change only the display: Space pause, `[` `]` window
(10 s, 30 s, 60 s, 2 min, 5 min, 30 min), Left/Right cursor (moving it
pauses), Up/Down device, PgUp/PgDn Events.

### Web (the daemon's port, or `ks-printer replay`)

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
4. the `load_cell` records of the full-rate part (the last `full_s`
   seconds), oldest first, never thinned;
5. **`{"type":"backlog_end"}`**: everything before it is history, everything
   after is live;
6. live records as they arrive.

A snapshot may arrive in both the backlog and the live part (a record
arriving during the copy): key snapshots by `seq`, and `load_cell`
records by cell, `t_s` and first tick (a reconnect's backlog repeats
those held). A new `hello` in the live
part is a new stream (a different printer or a restarted host): clear. The
monitor sends a `hello` only when the stream is new: a reconnect to the same
tap sends nothing, and a restarted tap that sent no hello gets the stored one
re-sent before its first snapshot. A slow client loses live records (256
queued per client), never a `monitor` record or a new stream's `hello`,
which are queued in order past that bound (a client 512 lines behind is
disconnected, and gets the current ones on reconnecting); it is also
disconnected after a 2 s blocked write.

**`GET /monitor/history?from=T&to=T[&step=S]`** answers with NDJSON
(`application/x-ndjson`), the same lines: every snapshot with
`from <= t_s <= to` (the tap's `t_s`, seconds), thinned to two (minima,
maxima, as above) per `step` seconds, and the events of the range,
ordered by `t_s`. No `load_cell` records: the scroll-back draws
snapshots and events only. Without `step` it is chosen so that at most 3600 snapshots come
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
line is about 3.5 KB on a live Trident, 4.0 KB at most), bounded by a byte
budget (below); `ks monitor` keeps its own parsed copy, bounded by
the history's counts (up to 6000 full-rate entries and 14400 decimated
ones, `2 x OLD_CAP`, about 80 MB of lines alone at the Trident's largest line
size, more with the parsed structs) in its own process. The history lock is
held only to copy pointers, so a new client cannot stall the feed.

### The feed in the daemon

`ks-printer` (the daemon) has telemetry on by default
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
| no valid token or password where one is needed | `401`, as `/api/` |
| `Origin` not the daemon's own (or allowed) | `403` |
| non-`GET` WebSocket, non-`GET`/`HEAD` range | `405` |
| 8 feed WebSockets open, or 2 range requests running | `503` `busy` ("too many monitor connections (8)", "too many monitor history requests (2)") |
| the feed failed (below) | `503` `io` "the monitor failed (...): restart the daemon to get it back" |

Each feed WebSocket is one of the server's 64 connection places and one
thread. The `monitor` record says `mode` `live`, `status` `running`.

History: `--telemetry-history-mb N` (default 32, 4 to 1024): line bytes
plus 100 bytes per entry; the full-rate tier keeps at most 5 minutes or
half the budget, the decimated tier (a min/max pair per second) the rest,
oldest first; events (500 at most) and `load_cell` records (1 MiB of
lines, about 4 minutes of one cell streaming; the oldest dropped) are
outside the budget. 32 MB holds
about 55 minutes of a Trident. Memory only: a restart starts empty; a
`session.reconnect` starts a new stream.

Panics ([decisions.md](decisions.md)): all feed code runs inside
`monitor::contain`; the daemon's panic hook prints a contained panic and
neither halts the machine nor starts the exit timer. After a caught panic
the feed is failed for good: clients dropped, the feed thread ends (the
sampler loses its sink), both routes answer `503`, a `warn` event says
telemetry is off until the daemon restarts. The feed shares no lock with
the machine or the daemon core. A panic anywhere else, the sampler
included, halts the machine and exits 70. An abort (allocation failure,
stack overflow) is not contained; the byte budget bounds the feed's
memory.

### Web UI (`web/`)

A Svelte 5 + TypeScript app (`web/README.md`: build, dev server, checks).
The monitor is a set of panel types (group Diagnostics in the panel
library, `web/src/lib/monitor/panels/`), shipped as the **Monitor tab**
(`#/monitor`) and placeable on any tab; the daemon's own pages
(Dashboard, Calibrate) are other tabs of the same app
(`docs/user/06-running-kiseki.md`). Colour has a fixed meaning: one
colour per device on every chart, amber for a warning (guarantee line, a
drop), red for a fault; series within one panel (motors, heaters) use a
separate palette. Dark and light follow the system unless the settings
menu chose one; the charts take the scheme's colours when it changes.

**One feed per page.** The first monitor panel mounted opens the page's
one `/monitor/ws` connection (`monitor/hub.svelte.ts`,
`monitor/source.svelte.ts`); it closes, and its store is dropped, after
the last one unmounts, so a tab without monitor panels costs nothing.
Each tab has one time view (`view.svelte.ts`) shared by its monitor
panels: window, pause, zoom and the devices shown act on every chart of
that tab together (another tab keeps its own); a tab's view is kept on
this page after its last panel goes. Every chart fills its panel and
follows its size both ways.

**Why no stream** is said inside every monitor panel (`Gate.svelte`):
telemetry off (`404`), busy or failed (`503`, the daemon's message), not
logged in (`401`), no answer, connecting, waiting for the host, or a
stream format this page does not know. After a stream was seen, a lost
feed is one line and the charts stay.

* **Monitor controls**: the feed's state (`live`, `loading` the backlog,
  `reconnecting` with backoff 0.5 s to 8 s, `host away` when the
  monitor has lost the tap, `replay`/`replay ended`), the machine state
  (in a replay only: live, the top bar's pill has it), the printer, the
  job (file, state, the heater it waits for, progress bar; advanced:
  layer, Z, elapsed, remaining, line). The toolbar: window
  30 s / 2 min / 10 min / all, pause (the tab's charts, numbers and bars
  freeze together; data keeps arriving), zoom out, reset zoom, device
  show/hide, real drops only: "snapshots missing (tap)" from the
  monitor's `dropped`, "lost on the way to this page" from `seq` gaps in
  live records. Without this panel the default window (2 min), the drag
  zoom and the keys still work, but space and `p` do not pause (they
  still resume).
* **The view's state in every panel**: each other monitor panel of the
  tab shows a view that is not live in a chip with its undo ("Paused ·
  resume", "Zoomed … · reset", "n devices hidden · show"), so a frozen
  or filtered chart never looks live, with or without Monitor controls.
* **Keys**: 1-4 (window), space or `p` (pause, only on a tab with
  Monitor controls; resume anywhere), `-` (zoom out), Esc (reset zoom)
  act on the tab of the monitor panel that has the focus, or, when
  nothing has the focus, on the only tab with monitor panels; never in a
  field, a menu, a dialog or a question, never with a modifier, and
  space or Enter never on a button.
* **Header lines** show whole items or none: what does not fit is
  dropped from the end (Queue health's per-device figures are also
  below its chart). A threshold above a chart's scale is named in its
  legend line.
* **Zoom**: dragging across a chart zooms every chart of the tab to that
  range; a range older than the page holds is fetched from `/history`
  with one request per zoom (only the chart the drag started on acts,
  never two requests at once, a range already asked for is not asked
  again).
* **Health strip**: speed and planned-ahead, one tile per device with
  motors with the queued motion now and its least over the last 10 s
  against the guarantee (red below it, amber within 1.2x), each device's
  link (round trip, drops; red when failed), each with a 60 s sparkline.
  Answers "is this print healthy?" at a glance.
* A device without motors has no motion queue: the Health strip's queue
  tiles, Queue health, Segment queues and Motion leave it out.
* **Queue health**: least queued motion per interval per device
  (`queued_min_interval_s`), dashed the least since start, the guarantee
  as a threshold line; per device the labelled pairs now / least / time
  below the guarantee. "No motion queued" over the chart while idle.
* **Segment queues**: per motor, `outstanding / queue_depth` as a heat
  strip over the window (least fill per 3 px column, device colour from
  light to full; blank while no run streams) and the current fill. Few
  segments queued is normal (merged segments are long): starvation shows
  in Queue health, in time, not here.
* **Toolhead trace**: the last 30 s of the XY path, square, coloured by speed,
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
* **Load cell** (in the panel library, not on the default Monitor tab):
  each cell's raw counts, and the counts from the tare of each approach
  (from its tare to its end, so a `LOAD_CELL_READ` shows only raw
  counts) with the trigger threshold (both signs for `direction
  "either"`), on the readings' own times. These are raw counts; the
  device compares its filtered counts (a median and a run of `count`)
  with the threshold, so a single reading past the line need not
  trigger. The header has the newest reading and the tare applied to
  it, the readings and marks lost; below, the approaches' tares,
  triggers and ends in the window. Cells streaming at the same time
  share one time base, each with gaps at the others' readings, so
  zoomed in below the thinning threshold their lines are not drawn
  (approaches use one cell at a time). A cell streams
  only during `LOAD_CELL_READ`, homing and probing: otherwise the charts
  are empty. The page keeps 48,000 readings (10 minutes of one cell),
  dropping the oldest quarter beyond, and never thins them. A printer
  without a load cell says so.
* **Telemetry events** (a type of its own, beside the daemon's Events):
  newest first; selecting one zooms to +-15 s around it. Every
  chart marks events on its time axis (grey info, amber warn, red fault).
* **Host cost**: the tap's lock hold per snapshot and its maximum against
  the 500 us budget of hardware test 141.

Legends show the newest value of each series ("now") and, while hovering,
the values at the cursor; the crosshair is synchronised across the charts
of a tab.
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

`ks monitor --record FILE` writes every line received (the hello
included, no backlog snapshots); gzip when FILE ends in `.gz`.
`load_cell` records are recorded and replayed like snapshots (paced by
their `t_s`); a recording made before they existed has none and plays
as before.
`ks-printer replay FILE [--speed N] [--no-skip] [--listen ADDR:PORT]
[--static DIR]` (gzip detected; default `127.0.0.1:8780`, no machine and
no config) plays a recording through the same feed code the daemon uses
(a history with the default 32 MB budget), at the recorded spacing
divided by `--speed` (default 1; 0: as fast as possible); gaps over 2 s are
skipped, said in the `monitor` record's `status` (`--no-skip` plays them).
The `monitor` record says `mode` `replay` and, once the recording is over,
`ended` `true`; the server then keeps serving until stopped (SIGINT or
SIGTERM). It serves the web app's files too, so the Monitor page works
offline (no token, no `/api/`). The page tells from `/api/auth`
answering `404` that no printer API is behind it: it opens on the Monitor
tab, does not retry the API connection, says "No printer" and, once the
feed's `monitor` record says `replay`, "Recording" (played to its end
when `ended`) with a banner, and the emergency stop is disabled with
that reason; the Dashboard's panels show no state and their controls
are disabled;
`ks monitor --url 127.0.0.1:8780` watches it as a daemon. A file
whose first line is not a monitor record is refused; lines over 1 MiB are
refused. A non-loopback `--listen` warns: no authentication and no
`Origin` check (a recording is read-only). Sample:
`crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz`.

## Stream format (`FORMAT` 1)

Newline-delimited JSON, one object per line, each with `"type"`: `hello`,
`snap`, `event`, `load_cell` (and `backlog_end`, written only by the
feed). Readers ignore unknown fields and default missing ones, and skip
a record of an unknown type (an older `ks-tui` counts it as a message
that is no record), so fields and record types are added without a
format change; `FORMAT` changes when a field
changes meaning or is removed, unless a reading rule covers both meanings
exactly. One such rule: `fans[].duty` was the set duty before
`fans[].set_duty` existed, so a reader takes the running duty as
`set_duty` absent and `forced` ? 1 : `duty`, and the set duty as
`set_duty` if present, else `duty` (`ks monitor` and the web Monitor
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
| `source` | writer, e.g. `ks 0.1.0` |
| `printer` | config file stem |
| `virtual_time` | the host runs in virtual time |
| `interval_s` | nominal snapshot interval (0.05) |
| `min_queue_time_s` | queued-time guarantee per device |
| `max_planned_ahead_s` | lookahead window time |
| `horizon_s` | commit horizon |
| `devices[]` | `name`, `board`, `link` (`usb`, `can`, `uart`, `sim`), `queue_depth` (segments per motor), `motion_hz`, `seg_rate_queue_per_s` (per motor, the queue-time budget's sustained rate: 572 at depth 127, 334 at 64, with 100 ms), `seg_rate_link_per_s` (device link), `motors[]` (`name`, `index`, `usteps_per_mm`) |
| `heaters[]`, `fans[]` | names, snapshot order |
| `fan_heaters[]` | the heater each fan is linked to (`null`: none), same order as `fans[]`; absent from an older stream |
| `load_cells[]` | `name`, `device` (config name), `rate_sps`, `threshold` (counts from the tare), `direction` (`positive`, `negative`, `either`); absent from an older stream |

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
| `devices[].link` | host side of the link: `tx_msgs`, `tx_bytes`, `rx_msgs`, `rx_bytes` (datagrams, before link framing) and their `_per_s`; `prio_written`, `prio_failed`, `alive_dropped`, `stop_dropped`, `prio_max_wait_s` (stop/keepalive writer), `inbox_dropped` (received datagrams the client did not read), `failed`; per interval `send_us` (total time inside the link's `send` calls, priority writes too) and `send_max_us` (longest single send), and `tx_timeouts` (serial writes that timed out since the link opened; `null` for links that do not count them); per interval, the stop relay's maxima in µs: `rx_gap_max_us` (the link's reader between two reads that returned data; an idle device counts too), `prio_write_max_us` (one stop or keepalive write, inside the write call), `alive_in_gap_max_us` (a trigger's device: between two `trigger/alive` of one arming), `alive_write_gap_max_us` and `alive_latency_max_us` (a motor device: between two writes of one arming's `group/alive`, and from the `trigger/alive` read to the end of its write); each of these five is left out when it has no value (a daemon sets all five for every device whose link has a hub port) |
| `devices[].device_link` | the device side of the link, as last read from it (`kiseki/link/stats`, read when the tap starts, then every 10 s, at a keepalive fault and when a segment was lost; left out until then): `age_s` (since the read), line errors `line_overrun`, `line_framing`, `line_noise`, `line_parity`, receive overruns `rx_overruns`, `frames_dropped` (by the framing; what each link counts: [protocol.md](protocol.md), `kiseki/link/stats`), `rx_bad` (refused after the framing), `alive_unmatched` (`group/alive` for an arming the device does not hold), all since the device booted; `rx_gap_max_ms` (UART: the longest the receive task did not read its ring in the read's 10 s window, a quiet line not counted). A recording made before it existed has none |
| `devices[].inflight`, `devices[].inflight_max_interval` | requests in flight (limit 128) at the snapshot (`null`: no run streams) and the most seen right after the sends of a motion pass during the interval |
| `devices[].clock` | `ppm` (rate error), `uncertainty_us` (`null` until the model has two samples), `samples`, `rtt_us` (newest clock exchange), `min_rtt_us` (window) |
| `devices[].motors[]` | `outstanding` (sent, not reported completed; `null`: no run), `credit` (depth - outstanding), `waiting` (generated, not sent), `usteps` (position now), `steps_per_s` (signed: direction) |
| `relay` | `stops` forwarded, `alive_forwarded` keepalives |
| `heaters[]` | `temp_c`, `target_c`, `duty` (applied) |
| `fans[]` | `duty` (the duty the fan runs at; while `forced` at least the held duty: the heater link's `on-duty`, 1 by default and for the cooling backstop), `set_duty` (what was set: M106, a rule), `forced` (the heater link, or the device's cooling backstop, holds the fan on whatever was set); both duties are fractions of the fan's `max-power` |
| `tap` | the tap itself: `hold_us` (real time the machine lock was held for this snapshot's copy), `hold_max_us` (largest since the tap started), `clients` (1 while the feed is attached) |

### `load_cell`

The readings of one load cell since its previous record, written after
a snapshot while the cell streams (`LOAD_CELL_READ`, homing and probing
approaches, `LOAD_CELL_CALIBRATE_DELAY`); at most 256 readings a record
(more are split over records with the same `t_s`).

| field | meaning |
|---|---|
| `t_s` | when the tap took them from the machine (the snapshot's lock hold); homing holds the machine for a whole approach, and a bed mesh or Z tilt for the whole sequence, so their readings come after it |
| `name` | the cell (a hello `load_cells[].name`) |
| `sample_t_s[]` | per reading: when it was converted, its device tick through the device's clock model, on the `t_s` base (to the microsecond) |
| `ticks[]` | per reading: the device tick (the reader's tick minus the sample delay), unwrapped to 64 bits |
| `counts[]` | per reading: raw counts, sign-extended from 24 bits (`null`: a failed reading) |
| `dropped` | readings lost since the previous record: by the device or the host's inbox (put on the device's first cell), by the machine's buffer for the tap (2048), or refused by a full sink channel; a refused record's losses are counted in the cell's next record |
| `marks_dropped` | marks lost since the previous record: dropped by the machine's buffer with the readings they covered (256 marks at most), or refused by a full sink channel |
| `marks[]` | oldest first: `t_s`, `kind` (`tare`: taken at rest before an approach, with its `counts`; `trigger`: the device's trigger; `end`: the approach's stream stopped, whatever the outcome), `counts` |

A reading's tare is that of the newest `tare` or `end` mark at or before
its `sample_t_s`, over every record of its cell, when that mark is a
tare; otherwise it has none. A record's marks may apply to readings of
later records (a take split at 256 readings). When the machine's buffer
drops readings it drops the marks older than every reading it keeps,
except the tare in force at the oldest one, which then comes first, older
than the record's readings: every reading on the stream comes with the
tare that applied to it.

The machine holds readings for the tap only while a tap with a feed
takes them; the contact fit is not on the feed (the console note of each
approach has it).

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
  length read) and the machine lock once for a copy (counters, stream
  fill, live motor positions, clock model numbers, heaters, fans, hub
  counters, the load-cell readings held since the last copy). The motion thread can wait for that copy and no more; it is
  timed and reported in every snapshot as `tap.hold_us` and
  `tap.hold_max_us` (hardware test 141 requires `hold_max_us` under 500 on
  a Pi 5). Rates, events and JSON run after the lock is released.
* **Never back-pressure**: the sink is a bounded channel the sampler only
  `try_send`s into (64 deep); a snapshot is dropped when it is full or
  hello and events still wait (the feed counts the `seq` gap); a feed
  that is gone removes the sink. A slow WebSocket client loses live
  records in its own queue and never slows the feed thread.
* **Serving runs in the background**: a thread that serves a feed
  WebSocket or a range request lowers its own priority first, for as long
  as it serves (on Linux, 9 added to its nice value). Thinning and sending
  a history can keep a core busy, and a sampler taken off the CPU while it
  copies would hold the machine lock that much longer. On a saturated host
  a page can lose live records sooner for it.
* **Cannot fault the machine**: the tap only reads; the feed's panics are
  contained (above).
* **Feed bounds**: 8 feed WebSockets and 2 range requests at once.
* **Counters added for it**: hub links count written bytes (under the
  existing per-message stats lock) and received datagrams/bytes (atomics); the segment generator counts merged pieces; the queue
  totals generated segments and merged pieces as moves commit.
* **Daemon**: the in-process sink is always attached, so the
  daemon samples at 20 Hz whenever a machine is up (the cost below "With
  clients"), whether or not a page is open.
* **Determinism**: with the tap on a virtual run stays deterministic (the
  sampler is an ordinary participant) but its machine-lock takes can
  reorder events at one instant, so a tapped run is not the same
  interleaving as an untapped one (`crates/kiseki-machine/tests/integration/telemetry.rs`).
