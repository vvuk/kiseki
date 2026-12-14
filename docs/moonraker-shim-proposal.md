# `ks-moonraker`: a Moonraker-compatible API shim (ACCEPTED)

Status: stages 1 and 2 built (K-719, K-720), stage 3 not built (K-721).
Epic K-718, plan K-PLAN-17. The daemon is unchanged by this work: what it
does not publish is a placeholder here, listed in section 6 and in K-717.

`ks-moonraker` is a separate program (crate `crates/kiseki-moonraker`)
that connects to a running `ks-printer` as an ordinary API client and
serves a Moonraker-compatible HTTP and JSON-RPC 2.0 WebSocket API, so
that the Klipper web front ends (Fluidd, Mainsail) can drive a Kiseki
printer. It is consistent with the standing decision "clean break from
Moonraker; a compatibility shim is possible later"
(`docs/extensions-and-api.md`): the shim is outside the daemon and the
daemon knows nothing of it.

**Not run against a real front end.** Nothing in this document has been
tested with Fluidd or Mainsail, on any machine, and nothing has run on
hardware: the tests drive the shim as a front end would, from Rust,
against a simulated printer.

## 1. Clean-room: a grant for this task only

The user granted, on 2026-12-13 and **for this task only**:

* Moonraker's own documentation and code at `~/proj/moonraker` may be read
  for its external API (what it serves and what it expects of Klipper).
* Klipper's status objects may be read for object and field names, types
  and meanings: the `get_status()` return shapes under `~/proj/klipper/klippy`
  and Moonraker's `docs/printer_objects.md`. Nothing else of Klipper (no
  command implementations, no other documents).
* No code, comment or structure is copied or ported from either: every
  line of `crates/kiseki-moonraker` is written fresh in Rust against the
  API it must speak.
* Fluidd, Mainsail, Kalico, OctoPrint and the rest stay fully off-limits
  (code, documents, web pages); none was downloaded or run.

This grant is **task-scoped**: it is not one of `AGENTS.md`'s standing
clean-room exceptions and does not extend to any later work. A later
stage needs its own grant.

## 2. Shape

* `std` threads and blocking sockets, like the daemon; no async runtime
  (`AGENTS.md`: the host has none). `kiseki-httpd` serves HTTP and the
  WebSocket upgrade (`tungstenite`), one thread per connection; the
  daemon's reader and the G-code directory watcher are one thread each.
* The pure parts are separate modules with their own unit tests and no
  I/O: `routes` (the path to JSON-RPC name rule, the query string),
  `jsonrpc` (the envelope), `view` (the Klipper objects built from the
  daemon's object model), `subs` (subscriptions and their deltas),
  `script` (G-code scripts and the intercepted commands), `multipart`
  (the upload body), `db` (the key/value semantics). Only the real-time
  modules (`link`, `server`, `files`, `shim`) opt out of the
  `kiseki-time` clippy rule, each on its own `mod` with that reason, as
  `kiseki-httpd` and the daemon's `server.rs` do; the pure modules stay
  under the rule, so a real-time wait that creeps into one is caught.
* One daemon connection over the Unix socket (`--socket`, default
  `kiseki_api::default_socket()`), multiplexed by request id. A client's
  thread is never held up by the daemon: a WebSocket call that needs one
  (`gcode.run` is answered only when its motion has finished) is answered
  **late**, from the reader thread through that connection's outbox. An
  HTTP request has nowhere to put a late answer, so its own thread waits
  (at most 10 minutes).
* While there is no connection, `klippy_state` is `disconnected`, every
  `printer.*` method answers `503`, and the clients get
  `notify_klippy_disconnected`; `notify_klippy_ready` follows when the
  daemon is back. The shim tries to connect once a second, for as long as
  it runs.
* The shim keeps its own state (the key/value store, the G-code
  metadata and its thumbnails, the print history) in its own data
  directory: `--data DIR`, else
  `$XDG_DATA_HOME/kiseki-moonraker/<printer name from the daemon's
  hello>`. With the default, the directory is only known once the daemon
  has said hello.

## 3. Transport

Moonraker registers every endpoint once, with an HTTP path, and derives
the JSON-RPC name: strip the leading `/`, replace `/` with `.`
(`/server/files/list` -> `server.files.list`). An endpoint whose verbs
mean different things gets one name per verb, the verb before the last
segment (`/server/database/item` -> `server.database.get_item`,
`.post_item`, `.delete_item`). A `printer/*` endpoint that only reads
takes `GET` and `POST` under one name, as Klipper's own do; one that
changes something takes `POST` only (section 4). `HEAD` is served
wherever `GET` is, as Moonraker's Tornado does. This shim implements that
rule generically from one route table (`routes::ROUTES`), so a name and a
path can never disagree.

* HTTP success is `{"result": <answer>}`; an error is
  `{"error": {"code": N, "message": "..."}}` with the matching status.
  Parameters come from the query string and the body, and the body wins;
  the query string understands Moonraker's type hints (`count:int=20`,
  `:float`, `:bool`, `:json`) and a name without a value is `true`.
  `/printer/objects/query` has its own query syntax
  (`?toolhead=position,status&extruder`).
* JSON-RPC 2.0 over `GET /websocket`, and `POST /server/jsonrpc` for the
  same dispatcher. `params` must be an object; a request without an `id`
  is a notification and gets no answer; batches are answered as an array.
  Error codes are JSON-RPC's where they apply (-32700, -32600, -32601,
  -32602) and the HTTP status otherwise (400, 401, 403, 404, 413, 500,
  503).
* Notifications to clients always carry a positional `params` array, as
  Moonraker's do: `notify_status_update [delta, eventtime]`,
  `notify_gcode_response ["text"]`, `notify_filelist_changed [{...}]`,
  `notify_klippy_ready`, `notify_klippy_disconnected`.
* `eventtime` is seconds since the shim started (Klipper's is its own
  monotonic clock; nothing in either is a wall clock).
* A client more than 4 MiB behind is dropped, as the daemon drops a slow
  client; at most 64 connections are served at once (one thread each, as
  the daemon bounds its own), and one more is answered `503`. A request
  body that is not an upload is at most 1 MiB, a WebSocket message at most
  1 MiB, an upload at most the daemon's own 256 MiB.
* A notification (a request without an `id`) over a WebSocket is handed to
  the daemon and answered to nobody; that client's thread does not wait
  for it either.
* **Not implemented**: `Transfer-Encoding: chunked` request bodies. A
  body is read by its `Content-Length` (an upload streams to its end
  boundary), which is what a browser sends for JSON or a `FormData`;
  chunked would need a decoder and nothing a front end does uses it.

## 4. Who may talk to it

No API keys, no users, no JWT in this stage; `access.info` answers
`login_required: false`, `trusted: true` and `access.*` has nothing else,
so a front end does not offer a login.

* `--listen` defaults to `127.0.0.1:7125` (Moonraker's port). A client on
  loopback is always served; any other address must be in a `--trusted
  CIDR` range, and a request from outside them is answered `401`.
* Binding to anything but loopback **requires** at least one `--trusted`
  range: without one the shim refuses to start, rather than answer anyone
  who can reach the port.
* A browser page's `Origin` must be **the shim's own** (below) or in the
  `--cors ORIGIN` list (`*` and `*.suffix` are allowed); a request
  without an `Origin` (a program) is served, subject to the two rules
  below. A preflight `OPTIONS` answers `204` with the usual headers. A
  `*.suffix` entry matches the origin's **host** and the dot is required,
  so `*.example.com` never allows `notexample.com`.
* **A page the shim served itself (`--static`) is allowed with no
  `--cors` at all.** A browser sends `Origin` on every request that is
  not a `GET`/`HEAD` and on every WebSocket handshake, same-origin
  included, so without this a front end served from the shim could not
  talk to it. "Its own page" is an `Origin` equal to the address and port
  **this connection arrived on** (`own_origins`, plus the loopback
  spellings `localhost`, `127.0.0.1`, `[::1]` when that address is
  loopback) — the same rule and the same reasoning as the daemon's own
  front door (`kiseki_printer::server::own_origins`). It is deliberately
  *not* "the `Origin` equals the request's `Host`": a hostile page
  reaching the shim by DNS rebinding arrives under its own host name,
  which it also puts in `Host`, so comparing those two would admit it,
  while an address literal cannot be rebound to. The cost is that
  reaching the printer by name (`http://printer.local:7125`) needs
  `--cors http://printer.local:7125`, exactly as the daemon needs
  `--allow-origin` for it.
* **An endpoint that changes something takes `POST` only** (`GET` stays
  on the reads: `printer/info`, `objects/list`, `objects/query`,
  `query_endstops/status`, `gcode/help`). Moonraker registers both verbs
  for all of them, but pairs that with an API key and `force_logins`.
  Without those, a `GET` that acts is a request any web page can make
  with one tag — `<img src="http://printer:7125/printer/gcode/script?
  script=M104 S250">` — with no interaction, no preflight and no `Origin`
  header for the CORS check to look at. No front end uses the `GET` form
  (Fluidd and Mainsail drive the printer over the WebSocket), so this
  costs nothing and makes a cross-site caller need a preflight.
* **A browser request whose `Sec-Fetch-Site` is `cross-site` is refused**
  unless its `Origin` is in the `--cors` list. This is the belt to the
  `POST`-only braces: it is the only signal that covers the requests a
  browser sends *without* an `Origin` at all (`<img>`, `<script>`,
  `<iframe>`, a top-level navigation, a `GET` form). A program sends no
  `Sec-Fetch-*` headers and is unaffected; a front end served from the
  shim itself or from an allowed origin is unaffected. This is
  deliberately stricter than Moonraker. Its limits, worth knowing:
  * A browser that sends no `Sec-Fetch-*` at all (Safari before 16.4,
    anything older than Chrome 76 or Firefox 90) is back to the older
    behaviour for requests that carry no `Origin`. The acting endpoints
    are `POST`-only, so what such a page can still reach is the **reads**
    (`/server/info`, `/server/files/list`, `/printer/objects/query`,
    `/access/info`, a file download).
  * `Sec-Fetch-Site: same-site` is trusted. If the printer is served
    from a name under a registrable domain an attacker also has a name
    under, their page is `same-site` and reaches the same reads; a
    `POST` still carries `Origin` and is refused.
  * `--cors '*'` turns the whole browser door off — the origin check and
    the `Sec-Fetch-Site` check together. Moonraker behaves the same, but
    with an API key in front of it.
* **No address may hold more than half the connections**
  (`MAX_PER_PEER`, 32 of 64), and a connection that has sent nothing at
  all is let go after 2 s rather than 10. One machine opening
  connections in a loop can then no longer shut every other client out,
  the front end's emergency stop with it. On loopback every client has
  the same address, so a hostile *local* process can still take its
  share; that is inside the threat model (such a process can talk to the
  daemon's socket directly).
* `--static DIR` serves a front-end build on the same port, so a Fluidd
  or Mainsail install needs no nginx.
* The daemon's own door is unchanged: the shim uses the Unix socket
  (which needs no token) and, for uploads, the daemon's HTTP port with an
  optional `--daemon-token-file`.
* **Do not put a reverse proxy in front of the shim.** Only `peer_addr()`
  decides who is asking (`X-Forwarded-For` is deliberately ignored: it is
  a client-supplied header), so behind nginx or Caddy every request
  arrives from `127.0.0.1` and is therefore trusted, whatever `--trusted`
  says. If a proxy is wanted, bind the shim where only the proxy can
  reach it and put the authentication in the proxy.

## 5. Printer objects

The shim subscribes to every object of the daemon (`objects.subscribe`
with `*`), keeps a `kiseki_api::objects::Mirror`, and builds the
Klipper-shaped view on each update. `printer.objects.query` and
`.subscribe` answer with a full snapshot of the fields asked for;
afterwards each client is sent the changes of its own selection as
`notify_status_update`. An object a front end asks for that this shim
does not have (`bed_mesh`, `exclude_object` before stage 3) is left out
of the answer rather than being an error.

### 5.1 Names

| Kiseki | Klipper |
|---|---|
| the toolhead's heater (`toolhead.heater`) | `extruder` |
| the heater whose config name is `bed` | `heater_bed` |
| any other heater | `heater_generic <name>` |
| `sensors.<name>` | `temperature_sensor <name>` |
| the toolhead's part fan (`toolhead.part_fan`) | `fan` |
| a fan with a heater link or the `cool` rule | `heater_fan <name>` |
| a fan with the `with-motors` rule | `controller_fan <name>` |
| any other fan | `fan_generic <name>` |

Units are the same in both: fan duty and heater duty are 0..1, as
Klipper's `speed` and `power`; positions are four-element `[X, Y, Z, E]`
arrays.

### 5.2 States

`webhooks.state` (and `server.info`'s `klippy_state`, and
`printer.info.state`) from the daemon's summary:

| `daemon.summary` | Klippy state | `state_message` |
|---|---|---|
| `config-error` | `error` | the config diagnostics |
| `no-device`, `connecting` | `startup` | the last bring-up error |
| `idle`, `printing`, `paused` | `ready` | `Printer is ready` |
| `faulted`, `shutdown` | `shutdown` | the fault reason |
| no connection | `disconnected` | - |

`print_stats.state` from the job (and, with no job, from `last_job`, so
that the last print's figures stay visible as Klipper's do):

| `job.state` | `print_stats.state` |
|---|---|
| `none`, `idle` | `standby` |
| `running`, `pausing` | `printing` |
| `paused` | `paused` |
| `cancelling` | `printing` (it is still running; `cancelled` follows) |
| `done` | `complete` |
| `cancelled` | `cancelled` |
| `failed`, `interrupted` | `error` |

`idle_timeout.state` is `Printing` while a job is on the machine and
`Ready` otherwise (Kiseki has no idle timeout of its own).

### 5.3 Objects served

`webhooks`, `print_stats`, `virtual_sdcard`, `toolhead`, `gcode_move`,
`motion_report`, `extruder`, `heater_bed`, `heater_generic <n>`,
`heaters`, `fan`, `heater_fan <n>`, `controller_fan <n>`,
`fan_generic <n>`, `temperature_sensor <n>`, `idle_timeout`,
`display_status`, `pause_resume`, `system_stats` and a minimal
`configfile` (enough sections that the objects above are consistent: the
full synthesis from the printer config is stage 3). `bed_mesh` and
`exclude_object` are stage 3.

Two mappings are worth naming: the live G-code offset (babystepping) is
Klipper's `gcode_move.homing_origin`, and `gcode_position` is the live
position with that offset removed. `temperature_sensor`'s
`measured_min_temp` and `measured_max_temp` are the extremes the shim has
seen since it started (the daemon does not keep them).

## 6. Placeholders

Every field below is plausible and constant because the daemon does not
publish it (K-717: "publish the state a Moonraker shim cannot derive").
None is critical; a front end shows a number that does not move.

| object or call | field | placeholder | why |
|---|---|---|---|
| `print_stats` | `filament_used` | `0` | the daemon does not count extruded mm |
| `display_status` | `message` | `null` | M117/M118 messages are not published |
| `gcode_move` | `speed_factor`, `extrude_factor` | `1.0` | M220/M221 are not in the object model |
| `gcode_move` | `speed` | `0` | not published |
| `gcode_move` | `absolute_coordinates`, `absolute_extrude` | `true` | the modal state is not published |
| `toolhead` | `position` | the live position | the commanded G-code position is macro-only |
| `toolhead` | `print_time`, `estimated_print_time` | the shim's uptime | the daemon has no print-time clock in the API |
| `toolhead` | `stalls`, `minimum_cruise_ratio` | `0` | no such figures |
| `motion_report` | `live_velocity`, `live_extruder_velocity` | `0` | only in the diagnostic monitor feed |
| `configfile` | `settings.printer.kinematics` | `cartesian` | the object model does not say which kinematics the config chose, so a CoreXY or delta reads `cartesian` (a front end uses it for its move panel) |
| `extruder` | `can_extrude` | `temperature >= 170 °C` | the configured `min-extrude-temp` is not published (the default is 170) |
| `extruder` | `pressure_advance`, `smooth_time` | `0`, `0.04` | the value in force is not published |
| any fan | `rpm` | `null` | no tachometer anywhere in Kiseki |
| `server.files.get_directory` | `disk_usage` | zeros | the shim does not read the file system's figures |
| `server.history.*` | `filament_used`, `user` | `0`, `null` | the daemon counts no filament; this stage has no users |
| `server.job_queue.*` | empty | - | the daemon has no job queue and the shim keeps none |
| `machine.update.status` | empty `version_info` | - | this is not Moonraker; nothing updates itself |
| `machine.system_info`, `machine.proc_stats` | mostly empty | - | the real values that are trivial (`/proc/loadavg`, `/proc/meminfo`, CPU time, uptime, client count) are filled in |
| `server.restart` | answers `"ok"` | - | restarting the shim is the host's business (systemd) |

## 7. G-code and print control

`printer.gcode.script` splits the script into lines and runs them in
order through `gcode.run`, stopping at the first error and answering
`"ok"`. The commands below are not Kiseki G-code at all but typed API
methods, and the front ends send them, so they are intercepted:

| script line | what the shim does |
|---|---|
| `PAUSE` | `job.pause` |
| `RESUME` | `job.resume` |
| `CANCEL_PRINT` | `job.cancel` |
| `M112` | `estop` |
| `RESTART` | `config.reload` |
| `FIRMWARE_RESTART` | `machine.recover`, then `session.reconnect` |
| `SDCARD_PRINT_FILE FILENAME="x"` | `job.start` (what Moonraker's own `printer.print.start` sends) |
| `SDCARD_RESET_FILE`, `CLEAR_PAUSE` | nothing: answered `ok` (no such state here) |
| `G28` | `machine.enable` **when the motors are released**, then the line itself |

The last one: Klipper's `G28` enables the steppers it homes, Kiseki's
refuses to home with the motors released, and no front end has a button
that enables them. Without it a user could not home from Fluidd after an
idle release at all.

The enable is only sent when the daemon's `machine.state` is
`configured` (the drivers are up and the motors released) — the same test
the daemon's own `job.start` makes. It is read from the last object
update, so the machine can change between the read and the call; both
ways round are harmless (an enable sent to a machine that is already
live is accepted, and a home sent to a machine whose motors were
released meanwhile fails with the daemon's own message, which a second
press fixes). A `G28` sent while the printer is
live therefore energises nothing extra, and a `G28` that is going to fail
for its own reason while the machine is live (a bad parameter, a guard's
refusal) does not energise the motors first. Two things a user notices
remain, and both are Kiseki's shape rather than the shim's:

* `machine.enable` energises **every** motor, where Klipper's `G28`
  enables only the steppers it homes: Kiseki has no per-axis enable.
* A home that fails from the released state leaves the motors
  energised. The shim does **not** send `machine.disable` afterwards:
  that drops holding current, and on a printer whose Z is belted rather
  than a leadscrew that can drop the gantry. Klipper leaves the motors on
  after a failed home too. Kiseki has no idle release of its own
  (section 5.2), so they stay energised until `M84`, a front end's
  "motors off", or the session ends.

`FIRMWARE_RESTART` is the pair `machine.recover` (which clears a fault
and the emergency-stop latch) and `session.reconnect` (which ends the
session and brings the machine up again on new links). That is as close
as Kiseki comes to Klipper's "restart the MCUs", and it is what the
button on a shutdown banner must do.

Also served: `printer.print.start/pause/resume/cancel` (the typed job
methods), `printer.emergency_stop` (`estop`), `printer.restart`
(`config.reload`), `printer.firmware_restart` (as above),
`printer.query_endstops.status` (`machine.endstops`, each axis
`TRIGGERED` or `open`), `printer.info` and `printer.gcode.help` (the
config's macros with their descriptions: Kiseki's built-in commands are
in its own guide).

`notify_gcode_response` carries the daemon's `console` topic: every
`gcode.run` line's output, from any client, and an error as `!! message`.
Daemon events are relayed too: a warning or error as `!! `, anything else
as `// `, as Klipper's own responses are. What the daemon replays to a new
subscriber (the last 200 console entries, 500 events) is dropped by
comparing against the daemon's clock at the moment the shim connected, so
a front end does not see an hour of history as news. The same lines go to
`server.gcode_store` (the last 1000, commands and responses).

## 8. Files

One root, `gcodes`, flat, because the daemon's store is flat.

* **Listing and download read the daemon's G-code directory directly**
  (its path is the `files` object's `dir`): the daemon's `files.list` has
  no modification times, which every front end shows. The shim runs on
  the daemon's host, which is what makes this sound.
* **Everything that changes something goes through the daemon**: an
  upload is spooled to the shim's data directory and handed over as one
  `PUT /api/files/NAME` on the daemon's HTTP port (`--daemon-http`,
  default `127.0.0.1:8780`, with `--daemon-token-file` if the daemon
  needs a token), a delete is `files.delete`. The shim never writes into
  the G-code directory itself.
* `POST /server/files/upload` takes the multipart body as a stream (a
  G-code file is far too big to hold in memory), honours `print=true` by
  starting the job, and answers `201` with a `Location` header. The
  stream is bounded on both sides: the first boundary must appear in the
  first 8 KiB and each part's headers within 16 KiB, and the scan carries
  a cursor, so a body that never holds the boundary costs one buffer and
  one pass rather than the whole 256 MiB and a rescan per chunk.
* The listing is read-only: only a path that announces a change itself
  (the upload) takes the directory watcher's stored listing, so a file
  that appears and is listed by a client before the next poll is still
  announced.
* Making, moving, copying or zipping a directory is refused with a clear
  message naming why.
* The directory is looked at every 2 seconds; what changed goes out as
  `notify_filelist_changed` (`create_file`, `modify_file`,
  `delete_file`). An upload through the shim announces itself at once.
* `server.files.metadata`, `.metascan` and `.thumbnails` answer what the
  slicer wrote in the file (section 8.1).

### 8.1 Metadata and thumbnails

What a front end shows about a file — its slicer, the estimate, the
filament, the layers, the preview image — is in the file's own comments,
which the shim reads itself; the daemon has nothing to do with it.

* **The field names are Moonraker's**, because that is the API a front
  end reads: `slicer`, `slicer_version`, `estimated_time`,
  `layer_height`, `first_layer_height`, `object_height`, `layer_count`,
  `filament_total` (mm), `filament_weight_total` (g), `filament_type`,
  `filament_name`, `nozzle_diameter`, `first_layer_extr_temp`,
  `first_layer_bed_temp`, `chamber_temp`, `thumbnails`, and the file's
  own `filename`, `size`, `modified`, `uuid`. A field no comment gives
  is **left out**, not invented.
* **The parser is written fresh** from the two comment shapes slicers
  write: `; key = value` (the configuration block PrusaSlicer,
  SuperSlicer, OrcaSlicer and BambuStudio append) and `;Key: value`
  (Cura's header, OrcaSlicer's header block). Keys are matched lower
  case with their spaces collapsed, so the same figure is read whichever
  of them a slicer uses, and several names map to one field
  (`first_layer_temperature` and `nozzle_temperature_initial_layer` are
  both the first layer's hotend temperature). Where a slicer says a
  figure only in its start G-code, the first `M104`/`M109` and
  `M140`/`M190` of the header stand in for it (this is how Cura's first
  layer temperatures are read).
* **Nothing is guessed from the moves.** `object_height` comes from a
  slicer that says it (`max_z_height`, Cura's `;MAXZ:`) or from the
  layer count and the layer heights; `layer_count` likewise from the
  heights when no slicer says it. Reading the last `G1 Z` of a file
  would give the "move the head up at the end" height, not the object's.
* **Bounded reads**: the first 1 MiB and the last 128 KiB of a file,
  never the whole of it, and one parse at a time across the whole
  process. A file is parsed when it is uploaded or when the directory
  watcher sees it appear or change, so a front end's request normally
  finds the answer ready; a request for a file nothing has parsed yet
  parses it then and there (tens of milliseconds, bounded by the read).
  A file larger than the head read has its last 128 KiB read (the whole
  file if it is smaller than that); for a file just over 1 MiB the two
  reads overlap, which loses no line at the seam. Only a regular file is
  read: a symlink or a FIFO in the G-code folder is refused.
* **Cached by name, size and modification time** in the shim's data
  directory (`metadata.json`), at most 128 files, the least recently
  used dropped with its images. A file parsed again drops the images of
  its earlier parse, and opening the store deletes every image no entry
  lists, so the image directory is bounded by the cache (at most 128
  files of 6 images). `server.files.metascan` parses a file
  again whatever the cache says.
* **Thumbnails** are the `; thumbnail begin <w>x<h> <size>` base64
  blocks. PNG and JPEG are written to the data directory as they are;
  **a format the shim cannot pass through (QOI) is skipped** with a note
  in `parsing_errors`, because decoding it would need an image library
  and no slicer writes only QOI. The bytes must be a PNG or JPEG and the
  one the block declares (`thumbnail_PNG`), else the image is skipped
  with a note; each note carries Moonraker's `field` and `message`. The
  image route sends `X-Content-Type-Options: nosniff`. At most 6 images a file, 512 KiB each
  and 1 MiB together. They are served at the path Moonraker's own
  metadata gives, `GET /server/files/gcodes/.thumbs/<file>`, out of the
  shim's data directory (the G-code directory is the daemon's and the
  shim never writes into it); `relative_path` and `thumbnail_path` are
  the same here, the store being flat.
* `server.files.get_directory` with `extended` carries the metadata
  **already parsed** for each file. A listing must not read every file
  of the store in a connection's thread, so a file nothing has parsed
  yet carries its name, size and date alone.
* `print_stats.info.total_layer` is the `layer_count` of the file being
  printed, from this cache (K-717's entry for it is answered); it is
  `null` when the file says nothing about its layers.
* Not implemented: `gcode_start_byte`/`gcode_end_byte` (Moonraker's own
  restart logic needs them, a front end does not), the per-tool lists
  (`filament_colors`, `filament_temps`, `referenced_tools`), UFP
  archives, and the 32x32 preview Moonraker synthesises with Pillow when
  a file has none.

## 9. Valid empty answers

A front end needs these to come up at all, so each answers in the right
shape with nothing in it: `machine.update.status`,
`server.announcements.list/feeds/update/dismiss`, `server.webcams.list`,
`server.job_queue.status`, `machine.device_power.devices`, and
`machine.system_info` / `machine.proc_stats` (with the cheap real values
filled in).

## 10. The key/value store

`server.database.*` is a generic persistent store: one JSON file in the
shim's data directory, replaced atomically (a temporary file and a
rename), namespaces at the top, dotted or array keys inside them, a
1 MiB cap per value and 8 MiB on the store as a whole (a client may
otherwise make keys until the printer's disk is full). As in Moonraker,
the `moonraker` namespace may be read but not written (the shim fills it
with what it knows about itself) and `database` is refused entirely. This
is where Fluidd and Mainsail keep their settings.

With the default data directory the directory's name comes from the
daemon's hello, so the store starts in memory and takes the directory up
when the daemon is first reached (`Db::use_dir`, from `daemon_up`): what
is already on disk is read, what a client stored meanwhile wins, and the
file is written. The file is written **while the state lock is held**, so
two posts at once cannot write their snapshots in the wrong order, and a
write that fails leaves neither the file nor memory changed. A file that
does not parse is kept as `database.json.bad` and reported, rather than
being overwritten in silence.

## 11. The history and the stores

### 11.1 The print history

The daemon keeps no history of its prints (its journal holds the current
job alone), so `server.history.*` is the shim's own record, built from
what it can see: the job the object model reports, look by look.

* A job that is `printing` or `paused` and is not the one being recorded
  **opens** an entry; the job's end state **closes** it:
  `done` -> `completed`, `cancelled` -> `cancelled`, `failed` -> `error`,
  and the daemon's `interrupted` (a job its process was stopped in) ->
  `interrupted`, which is Moonraker's word for the same thing. A job
  that starts while another is still open closes that one as
  `interrupted`. A job the daemon loses to a fault is recorded as
  `error`; Moonraker's `klippy_shutdown` and `klippy_disconnect` are not
  told apart.
* Entries are told apart by the **daemon's own job id**, which is new for
  every started job and unique across daemon restarts, so printing the
  same file twice gives two entries. The shim's `job_id` is its own
  counter in Moonraker's shape (six hex digits).
* A job the shim finds **already running** is recorded from where it is,
  with `start_time` taken from the daemon's elapsed figure. A shim
  stopped mid-print leaves one `in_progress` entry behind; the first look
  after it starts again adopts it (the same job is still running) or
  closes it as `interrupted` (also when the daemon's last job is another
  one that has already ended). A restart therefore cannot leave two
  entries for one print or lose the figures of one.
* The record is a JSON file in the data directory, replaced atomically,
  written when an entry is opened or closed — not while a print runs,
  which would write it several times a second. The list is bounded at
  1000 entries.
* `exists` is worked out when the entry is read: the file is still in the
  store with the size its metadata recorded. `metadata` is the file's
  metadata as it was when the job started (from the cache alone: this
  runs on the daemon's reader thread, which must not read a file).
* Both ends of a job go out as `notify_history_changed`
  (`[{action: "added"|"finished", job: {...}}]`).
* `server.history.list` takes `limit` (50), `start`, `since`, `before`
  and `order`; `get_job`/`delete_job` take a `uid` (`all` deletes every
  finished entry); the entry of the print that is running is not
  deleted (`delete_job` of it answers 400, `all` leaves it), because the
  next look would open it again as a second entry; `totals` and `reset_totals` keep the six figures Moonraker
  keeps (`reset_totals` answers `last_totals`). `auxiliary_data` and
  `auxiliary_totals` are always empty: they are Moonraker's sensor and
  Spoolman extensions.

### 11.2 The temperature store

`server.temperature_store` keeps the last 1200 readings of every heater
and sensor, one a second, so a front end's graph is not empty when its
page opens. The sampler is one thread; it takes the values from the
Klipper view the shim already builds, by the names
`heaters.available_sensors` lists, so the store and the live values
cannot disagree about what a sensor is called. A heater also carries
`targets` and `powers`; `speeds` belongs to Klipper's `temperature_fan`,
which Kiseki has not got, so no series carries it. A sensor with no
reading yet is left out until it has one, and one that stops reporting
keeps its last value, so the series stay the same length. Nothing is
sampled while the daemon is away (the graph keeps what it had), and a
sensor the printer no longer has after a config reload is dropped.
Nothing of this is persisted, as in Moonraker.

### 11.3 The G-code store

`server.gcode_store` is the last 1000 commands and responses with their
wall-clock times, as Moonraker's is: every `gcode.run` line the daemon
reports on its console topic, from any client, and the daemon's events
(`!! ` for a warning or error, `// ` otherwise). `count` answers fewer.

## 12. As built: stage 1 (K-719)

Built and tested on the simulator; not run against a real front end and
not on hardware.

* `crates/kiseki-moonraker`, binary `ks-moonraker`: `options` (the
  arguments, the trusted ranges), `jsonrpc`, `routes`, `view`, `subs`,
  `script`, `multipart`, `db` (pure, unit-tested), `link` (the daemon
  connection, multiplexing, reconnect), `shim` (the shared state, the
  clients, the view, the G-code store), `files`, `methods` (one `match`
  for every endpoint), `server` (the listener, HTTP, the WebSocket,
  uploads, downloads, static files).
* Dependencies: `kiseki-api`, `kiseki-httpd`, `serde`, `serde_json`. No
  new third-party crate: the WebSocket is the `tungstenite` the daemon
  already uses.
* Tests: unit tests across the pure modules and the shim's own state,
  `tests/access.rs` (the door, over real sockets and without a daemon:
  the requests a browser page can forge, the CORS rules, `HEAD`, a static
  file answered at once, a download's headers, the connection bounds) and
  four end-to-end tests
  (`crates/kiseki-moonraker/tests/front_end.rs`) that drive the shim as a
  front end does, against a daemon on the simulated Ender 3 in virtual
  time with real sockets: the startup handshake, `identify`,
  `objects.list`, a subscription and its deltas, console G-code (homing),
  `query_endstops`, an upload, the file list, metadata, a download, a
  print from `standby` through `printing` to `complete` watched through
  the subscription, the key/value store, a delete; what the shim refuses
  (an unknown method on both transports, a directory, a bad file name, a
  missing file, a socket-only method over HTTP, and the state after an
  emergency stop); a drive-by `GET` (what a web page can forge) reaching
  nothing; and the daemon going away and coming back (the `disconnected`
  state, `503` for `printer.*`, both notifications, the subscription sent
  again in full, and service again afterwards).
* The arguments are `clap` derive (`options::Cli`), as every other
  program of the workspace (K-728; they were hand-rolled while K-716 was
  moving the others). `--help` and `--version` are clap's own, so
  `--version` reads `ks-moonraker <version>`; `server.info` still
  answers `ks-moonraker-<version>` as `moonraker_version`. The refusals
  are unchanged: a non-loopback `--listen` without a `--trusted` range,
  and no Unix socket to reach the daemon on. Trying the shim with a real
  Fluidd and Mainsail is K-727.

### 12.1 Fix round (review of 2026-12-13)

The review of the first build found one blocker, three majors and eleven
minors; what changed, beyond what the sections above now say:

* **The blocker**: every acting `printer/*` endpoint answered `GET`, and
  a request without an `Origin` was always served, so one `<img>` tag on
  any page the user visited could heat the hotend, start a print or
  emergency-stop the machine. Now: acting endpoints are `POST` only and a
  browser's `cross-site` request needs an allowed origin (section 4).
* The upload parser's first-boundary search is bounded and linear
  (section 8); it was buffering up to 256 MiB and rescanning every chunk.
* A `--static` file no longer waits for the connection's read timeout:
  the request body is read only where a route needs it, so
  `kiseki_httpd::static_file` consumes the head itself (it was 5 s per
  asset, which would have made a real Fluidd unusable).
* The key/value store persists with the default data directory, as this
  document always claimed (section 10).
* `--cors '*.suffix'` matches the origin's host, with the dot required.
* No address may hold more than half the connections, and a silent
  connection is let go after 2 s (section 4).
* `server.files.list` no longer swallows the next
  `notify_filelist_changed` (section 8).
* `G28` enables the motors only when they are released (section 7).
* The store is bounded as a whole, written under its lock, and an
  unreadable file is kept aside (section 10).
* The daemon socket has a write timeout, and a failed write takes the
  connection down instead of holding the writer's mutex (and with it a
  later emergency stop).
* After a reconnect every subscriber is sent its whole selection again,
  not a delta against the values it was shown before the outage.
* Only the real-time modules opt out of the `kiseki-time` lint
  (section 2).
* A download carries the CORS headers, and a failure after the head has
  gone out closes the connection instead of writing a second response.
* `HEAD` is served wherever `GET` is (section 3); `configfile`'s
  `kinematics` is listed as the placeholder it is (section 6).
* The decision and its clean-room grant are recorded in
  `docs/decisions.md`; the reverse-proxy caveat is in section 4 and in
  the user guide.

### 12.2 Second fix round (delta review of 2026-12-14)

The delta review found the fixes sound but caught one functional hole the
new door rules sat on top of, and one older bug underneath them:

* **A front end served by `--static` could not talk to the shim at all**:
  a browser sends `Origin` on every `POST` and on every WebSocket
  handshake, same-origin included, and with no `--cors` that origin was
  in no list, so the handshake was `403` and the front end never
  connected. The shim's own page is now allowed by the address the
  connection arrived on (section 4), which is what makes the user guide's
  "served from the shim, so you need no CORS settings" true.
* **`kiseki_httpd::PeekedHead::peek` mis-read a head that arrived in
  several reads** (K-731, its own commit before this one): `MSG_PEEK`
  answers the queue from its start, and the length was taken as an
  increment, so a partial head was copied in again and again until the
  buffer was full and then called incomplete — a `400` within a few
  hundred milliseconds for any split head, with the head timeouts never
  applying. It affected the daemon's own server too.
* `routes::acts` is now a field of the route table (`r_acts`), not a
  second list beside it, and the table test asserts both directions: no
  acting route answers `GET`, and every route that answers `GET` is in a
  named read set, so a new endpoint cannot slip in on `GET` unnoticed.
* The limits of the cross-site rule are written down (section 4), and
  `docs/decisions.md` keeps only the user's decision and the dated grant;
  these door rules live here.
* `server.database.post_item` serialises the store once per write
  (measured and written from the same bytes) and keeps only the changed
  namespace aside for a rollback; a read takes the state lock alone.
* The hotend can read `null` for a few milliseconds after the daemon
  says `ready` — the first sample has not arrived yet. That is the
  honest value (not a dead sensor's zero), and it was what made the
  end-to-end test fail about once in ten runs; the test now waits for the
  reading. A front end that cannot take `null` would show an empty
  reading for that moment.

## 13. As built: stage 2 (K-720)

Built and tested on the simulator; not run against a real front end and
not on hardware.

* **G-code metadata** (section 8.1): `meta` parses a file's head and
  tail (pure, no I/O: a table of the comment keys the slicers write, the
  thumbnail blocks, base64 by hand — no new dependency), `metastore`
  keeps what it read in the data directory and writes the thumbnail
  files. `server.files.metadata`, `.metascan`, `.thumbnails` and
  `extended` in `get_directory` answer from it, and the download route
  serves `gcodes/.thumbs/<file>`. PrusaSlicer, SuperSlicer, OrcaSlicer
  (and BambuStudio, which writes the same keys) and Cura are covered by
  tests of their own; another slicer gets whatever of its comments the
  table matches.
* **The print history** (section 11.1): `history` holds the state
  machine, the file and the totals; `server.history.list`,
  `.get_job`, `.delete_job`, `.totals`, `.reset_totals` and
  `notify_history_changed` are served from it. It is driven from the
  same job snapshot `print_stats` is built from
  (`view::job_snapshot`), so the two cannot disagree.
* **The temperature store** (section 11.2): `tempstore`, one sampler
  thread at 1 Hz.
* **`print_stats.info.total_layer`** is filled from the metadata.
* The placeholder table (section 6) lost the layer count, the
  temperature store and the history; what stays of K-717 is listed
  there.
* Dependencies: `clap` (K-728) and no other new one. The thumbnails are
  passed through, not decoded, so there is no image library.
* Tests: the slicer formats (one test a slicer, fixtures written here),
  the metadata store (parsed once, parsed again when the file changes,
  the cache read after a restart, an entry dropped with its images, only
  the ends of a large file read, two names that sanitise alike), the
  history state machine (a print from start to finish, every way a job
  can end, a second print of the same file, a job already running when
  the shim starts, an entry left open by a restart, the paging and the
  totals, the bound), the temperature ring (the shape, the bound, a
  sensor without a reading, a config reload), the methods over
  `dispatch`, and the end-to-end test now uploads a sliced file with a
  thumbnail, reads its metadata, downloads the image, prints it and
  finds the history entry with its metadata, the layer count in
  `print_stats` and the temperature store filling.

## 14. Stage 3 (not built)

**Stage 3 (K-721)**: a full `configfile` synthesised from the printer
config, `bed_mesh`, `exclude_object`, macros as `gcode_macro` objects,
webcams, and the `machine.*` endpoints that mean something on a Kiseki
host.
