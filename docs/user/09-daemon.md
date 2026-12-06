# 9. The daemon

`kiseki-printer` without a command is the daemon: one long-running process
per printer. It owns the devices, takes commands from several clients,
runs one print job at a time and publishes its state. The clients are
`kiseki-cli` and the web pages `#/control` and `#/calibration`.

## Start it

```sh
cargo build --release -p kiseki-printer -p kiseki-cli
(cd web && npm ci && npm run build)        # only for the web pages
kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim     # simulated
kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl       # the config's devices
```

```text
sim: virtual time, paced at 1x real time
printer `ender3-skr-mini-test-fixture`; G-code files in /home/you/.local/share/kiseki/ender3-skr-mini-test-fixture/gcode
api: unix socket /run/user/1000/kiseki.sock (mode 0600)
api: ws://127.0.0.1:8780/api/ws; web app http://127.0.0.1:8780/#/control (files from .../web/dist)
```

| option | meaning | default |
|---|---|---|
| `--config FILE`, `--board-dir DIR`, `--include-dir DIR` | the printer config and extra search directories | |
| `--sim` | simulated devices | real devices |
| `--pace N`, `--realtime`, `--seed N`, `--sim-*` | simulation options ([page 6](06-running-a-print.md#options)) | `--pace 1` |
| `--socket PATH` | the Unix socket | `$XDG_RUNTIME_DIR/kiseki.sock` |
| `--listen ADDR:PORT`, `--no-listen` | the WebSocket, uploads and the web app | `127.0.0.1:8780` |
| `--allow-origin ORIGIN` | a further web origin that may connect (repeatable) | none |
| `--static DIR` | the built web app | `web/dist` |
| `--data DIR` | data directory; G-code files in `DIR/gcode/` | `$XDG_DATA_HOME/kiseki/<printer>/` |
| `--telemetry[=PATH\|ADDR:PORT]` | the telemetry tap for `kiseki-monitor` | off |
| `--no-rt` | no real-time priority for the link threads | asked for |
| `--unknown`, `--stop-at-corners`, `--merge-tolerance`, `--allow-firmware-mismatch`, `--force-can-reset` | as for the one-shot commands | |

A config that does not load leaves the daemon up in `config-error` with the
diagnostics in its state. Signals:

| signal | effect |
|---|---|
| SIGINT, SIGTERM | cancel a running job, shut down (heaters off, devices halted, **motors released**), exit; a second one exits at once |
| SIGUSR1 | emergency stop, the daemon keeps running (works when no client can connect; during start-up it applies as soon as the printer is up; each stop needs its own `recover`) |
| SIGHUP | reload the config |

Exit code 0, or 70 when a daemon thread failed (the machine was halted and
the stop stays latched). As a service: `docs/user/examples/kiseki-printer.service`,
a systemd user unit to adapt.

## Real devices

* **Not there at start** (unplugged, off, wrong id): the daemon stays in
  `no-device` and tries again every 2 s.
* **Lost later** (cable pulled, board reset): the machine faults and a
  print ends `failed`. The board stops by itself (host-loss timeout,
  thermal deadlines). **Nothing reconnects by itself**: once the board is
  back, `kiseki-cli reconnect`.
* **`reconnect`** ends the session (heaters off, devices halted, **motors
  released: Z may drop**) and brings the devices up again. Homing, heater
  targets and the console's modes are lost.
* **One owner per board.** The daemon holds each board's lock from start to
  exit, also in `no-device` and while a board resets. Another daemon,
  `kiseki-device`, a one-shot or a flash on the same board is refused
  before it sends anything, naming the owner. Run the daemon and the tools
  as the same user, without `sudo`. Without `XDG_RUNTIME_DIR` (a system
  service with `User=`) set `KISEKI_LOCK_DIR` for every Kiseki program.

## Access

The Unix socket is owner-only. The TCP port listens on loopback, where
**any local user can open it and drive the printer**: on a shared machine
use `--no-listen`. `--listen` on another address exposes the API to the
network **without authentication**; use an ssh forward instead.

A web page may connect only from the address it reaches the daemon on
(`http://127.0.0.1:8780`, `http://localhost:8780`), or from an origin named
with `--allow-origin` (needed for a host name such as
`http://printer.local:8780` or a forwarded port). At most 64 connections;
one more gets `busy`, but `kiseki-cli estop` still gets through.

## kiseki-cli

```text
kiseki-cli [--socket SOCK] COMMAND
```

`SOCK` defaults to `$XDG_RUNTIME_DIR/kiseki.sock`.

```sh
kiseki-cli status
kiseki-cli enable
kiseki-cli home x y
kiseki-cli gcode G1 X50 Y50 F6000
kiseki-cli gcode M114
```

```text
printer ender3-skr-mini-test-fixture: idle
machine configured
position X not homed Y not homed Z not homed
device main (btt-skr-mini-e3-v3.0): connected
heater hotend: 22.0 / 0 °C
...
X:50.0000 Y:50.0000 Z:? E:0.0000 (not homed: Z)
```

| command | does |
|---|---|
| `status`, `temps`, `endstops` | state, devices, heaters, sensors, fans, LEDs, job; temperatures only; every endstop read now |
| `status --verbose`, `temps --verbose` | adds the diagnostics: heater duty, control mode and °C per ADC code; with `status` also the motor-frame position, the bed mesh correction where the toolhead stands, every motor in microsteps, each device's clock (ppm, uncertainty, samples) and link counters, the background clock samples and, under `--sim`, the simulated toolhead and CAN bus. Without `--verbose`, `status` still names drivers not yet confirmed released and a fan forced on by the device |
| `gcode LINE...` | one console line; returns when its motion has ended |
| `batch FILE\|- [--stats]` | the lines as console G-code with lookahead across them, no job; stops at the first failure. At most 1 MiB (larger: `upload` and `print`, or `kiseki-printer exec --file`) |
| `home [x] [y] [z]`, `enable`, `disable`, `recover` | `G28`, `M17`, `M84`, recover from a fault or emergency stop |
| `force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]` | relative move, homed or not, no limit; moved axes become unhomed |
| `mesh [show\|calibrate\|clear]` | the bed mesh (`calibrate`: the whole region; a part of it: `gcode BED_MESH_CALIBRATE MESH_MIN=x,y MESH_MAX=x,y`; `show` gives the measured part's corners and points) |
| `probe-at X Y` | one switch-probe measurement at X Y |
| `heater calibrate HEATER TARGET [FAN]` | identify a heater's model (several minutes, progress live); prints the `control "model" { ... }` text for the config. Start cold; `abort` ends it with the heater off |
| `eddy status\|start\|accept\|abort` | eddy probe calibration (below) |
| `offset [z+MM\|z-MM ... \| z=MM ...]` | the live G-code offset (`SET_GCODE_OFFSET`): `offset z-0.02` adds, `offset z=0.1 x=0.2` sets (one form per call); answered at once, also while a print runs; no argument shows it |
| `files`, `upload LOCAL [NAME] [--http ADDR:PORT]`, `delete NAME` | the G-code directory |
| `print NAME [--no-wait]`, `print --run MACRO [KEY=VALUE]...`, `pause`, `resume`, `cancel` | a print job (a file, or one macro call: [Macros](12-macros.md)); `print` follows it (interrupting the client leaves the job running) |
| `objects`, `exclude NAME` | the running print's labelled objects (name, `[excluded]`, `[current]`, centre), and cancel one. `NAME` is picked in this order: an exact name; the one name equal to it apart from case; the one name it is a case-insensitive prefix of. An unknown or ambiguous prefix is refused, listing the objects or the matches (names that differ only by case are ambiguous unless the case matches one exactly). The rest of the line is the name, so a name with spaces needs no quotes (`exclude my part`; one pair of single quotes is accepted and stripped). Also while paused. `exclude` reads the list, then sends the name with the job identifier the list came with: if the print ends and the same file is printed again between the two, the daemon refuses it ("the job has changed") and excludes nothing. Over the API the `job` parameter of `job.exclude_object` is optional: absent or `null` means the running job; an empty string is refused as a mismatch and a non-string is a parameter error. [Page 7](07-supported-gcode.md#object-labels-and-excluding-an-object) |
| `estop` | emergency stop |
| `abort` | end the running console command (below) |
| `skip-dwell` | end the `G4` being waited out; the next line runs |
| `clear-queue` | drop every waiting command |
| `reload`, `reconnect` | reload the config; end the session and bring the devices up again |
| `log [--after SEQ] [--limit N]` | the event log (last 500 events) |
| `console` | interactive session (line editing on a terminal) |
| `tui` | full-screen session: status panel, log, input line (below) |

```sh
kiseki-cli status --verbose
```

```text
...
motor position: X60.0000 Y200.0000 Z1.2275
  bed mesh at X60.000 Y200.000: logical Z0.9998, motor Z1.2275, motor - logical +0.2277 = mesh +0.2277 x fade 1.000
  stepper belt-a: main:0 at -6400 usteps (260.0000 mm)
  ...
device main: clock +74.9 ppm, uncertainty 58.1 us, 64 samples; link sent 12866 messages (34760 B of client messages), received 4853 (61279 B)
background clock samples: 1237
```

`batch FILE --stats` (and `kiseki-printer ... exec --file FILE --stats`)
ends with each device's link counters and each heater's hold over that
run only (`  heater hotend: held 60.0 °C within -1.0/-0.5 °C over 22 readings; now 59.3 °C, target 60.0 °C`;
a target set in the run and not reached by its end:
`  heater hotend: held 60.0 °C within -1.0/-0.6 °C over 27 readings; target 80.0 °C not reached by the end; now 59.1 °C`;
a heater with no target in the run prints nothing);
`print` and `kiseki-printer run` print the hold lines after the job.

Exit codes: 0 done; 1 the daemon answered with an error (refused, a failed
line, a fault, a failed job); 2 the followed job was cancelled; 3 no daemon
on the socket, or the connection lost; 64 usage; 130 a signal (SIGTERM, SIGHUP)
ended the terminal console or the TUI (the terminal is restored and nothing is
sent to the printer; a signal during a blocking `upload` is acted on when the
upload returns; the plain console on a pipe treats SIGTERM like Ctrl-C and
aborts the running line). Errors carry a code:

```text
error: state: gcode.run: an emergency stop is latched; machine.recover first
```

## The console

```text
$ kiseki-cli console
connected to ender3-skr-mini-test-fixture (idle); `help` for commands, `quit` to leave
kiseki> enable
machine ready (motors enabled)
kiseki> G4 S600
^C
abort requested for gcode.run (it ends at its next check; estop is the reliable stop)
error: cancelled: aborted (machine.abort): dwell ended: aborted; the rest of the queue was dropped
kiseki> quit
```

* A line starting with a command word of the table above runs that
  command; `sleep S` waits; `help`; `quit` or Ctrl-D leaves. Any other line
  is G-code.
* Events (state changes, warnings, faults, progress) print as they arrive.
  Thermal warnings that are not faults (a temperature sensor failing or
  reading again, a `cool` fan at its fault duty) are `warn` events
  starting `thermal: `, once per change; `kiseki-cli log` shows them later.
* Ctrl-C while a line runs sends `abort`. While a line runs, `estop`,
  `abort`, `skip-dwell`, `clear-queue`, `pause`, `resume` and `cancel` go
  at once; other lines wait their turn.
* Leaving the console changes nothing on the printer.
* Control characters in what the daemon sends back (a G-code line or a
  job's output quoted in an event or an error) are shown escaped, as
  `\x1b` or `\x9b` (`\u{...}` above U+00FF), never written to the
  terminal as they are; this holds for the console, the TUI and the
  one-shot commands.
* From a pipe or file the console runs lines strictly in order, prints no
  prompt, and stops at the first failure (exit 1):

```sh
printf 'enable\nhome\nG1 X10 F6000\nM114\nendstops\n' | kiseki-cli console
```

### Line editing

When stdin and stdout are both terminals (and `TERM` is not `dumb`) the
console edits the line itself. Output that arrives while you type
(events, the answers of `estop` or `abort` typed during a line) is printed
above the prompt, and the prompt comes back with your partly typed line
and cursor where they were.

| key | does |
|---|---|
| Left, Right, Ctrl-B, Ctrl-F | move by character |
| Ctrl-Left, Ctrl-Right, Alt-B, Alt-F | move by word |
| Home, End, Ctrl-A, Ctrl-E | start, end of the line |
| Backspace, Delete | delete a character |
| Ctrl-K, Ctrl-U | delete to the end, to the start (Ctrl-Y puts it back) |
| Ctrl-W, Alt-D | delete the word before, after the cursor |
| Up, Down, Ctrl-P, Ctrl-N | history (the line being typed is kept) |
| Ctrl-R | search the history backwards (Ctrl-R again: older; Enter puts the match on the line and a second Enter runs it, so text typed into a search is never run as another line; a failing search keeps what you typed; Esc or Ctrl-G cancels) |
| Tab | complete the command word, or a local path after `upload` and `batch` |
| Ctrl-L | redraw |
| Ctrl-C | while a line runs: `abort`; at the prompt: clear the line (on an empty line: a hint) |
| Ctrl-D | on an empty line: leave |

The history is kept in `$XDG_STATE_HOME/kiseki/history` (else
`~/.local/state/kiseki/history`), the last 1000 lines; each line you
enter is appended at once, so two consoles add to the same file (a file of more
than 2000 lines is cut to 1000 when a console starts; a bad byte costs only
that line's text); if it cannot be read or written the console works without it. Colours (prompt, errors, event
levels) are off when `NO_COLOR` is set.

A leading `~` in a local file name (`upload ~/prints/cube.gcode`,
`batch ~/start.gcode`) is your home directory, as a shell would give it;
G-code lines and daemon file names are never changed.

After `upload` the console prints its own answer, and the daemon's
`file ... uploaded` event follows as well: the console cannot tell which
daemon `--http` names, so it never hides an event (another client's upload of
the same file must not go unseen).

## The TUI

```sh
kiseki-cli tui
```

A full-screen form of the console: the same lines, words, immediate
commands and Ctrl-C, with

* a status panel at the top, live from the daemon: the state (a red
  `HALTED` bar with the reason while an emergency stop or fault is
  latched), the machine state, position with the homed axes in green, the
  G-code offset when it is not zero, lost links, the command queue; the
  job with its file, state, a progress bar, line, layer, Z, elapsed and
  remaining time (the last job when none runs); heaters with
  temperature, target and power, temperature sensors, fans;
* a log of what you typed (echoed when it runs; a line typed while
  another runs is shown as `queued: ...` first), the answers, and the
  events coloured by level, each with the daemon's clock;
* the input line with the editor, history and completion above;
* a footer with the printer and what is running.

Extra keys: PgUp/PgDn scroll the log a page, Shift-Up/Shift-Down a line;
End follows the newest lines again (the log title shows how far back
you are). The log keeps the last 5000 entries. On a small terminal the
panel shrinks to one status line, then disappears. There is no
single-key estop: type `estop` and Enter, as in the console. Leaving
(`quit`, Ctrl-D) changes nothing on the printer. Without a terminal
`kiseki-cli tui` refuses with exit 64; use `kiseki-cli console`.

## Rules to know

* **One console.** Every client's lines go through one interpreter:
  `G90`/`G91`, feed rate and E position are shared.
* **The console does not enable the motors.** Send `enable` or `M17`
  first; a print enables them.
* **During a print** `home`, `enable`, `disable`, `recover` are refused and
  console lines are limited (below).
* **Emergency stop** never waits: every heater off, every device halted,
  the machine `faulted` with the motors still enabled (released after
  `faulted-release-timeout`). Every waiting command is cancelled. Only a
  `recover` sent **after** the stop clears it (not `M999`). The latch is
  kept in the data directory and **survives a restart**; a fault the board
  still holds at start latches too (except `HostLost`).
* **Nothing recovers by itself.** After a fault only `recover` and
  `reconnect` are taken; homing is lost.
* **The state may lag** while one operation keeps the machine busy
  (homing): otherwise `state.get` and the diagnostics in it are at most
  one period (250 ms) old, but the daemon cannot look while a command
  holds the machine, so read `machine_age_s` for the real age ("values
  N s old" on the web page).
* **A daemon bug stops the printer**: any failed thread halts the machine,
  keeps the stop latched and exits 70.

### Abort, cancel, estop

| | ends | then |
|---|---|---|
| `abort` | the running console command (move, homing, probing, heat wait, dwell); refused during a print | a move or homing faults the machine (`recover`); a heat wait ends with targets 0; an idle dwell ends without a fault. Waiting commands still run |
| `cancel` | the print job | motion stops along the path, heaters off, motors stay enabled |
| `estop` | everything, always | latched until `recover` |

## Reloading the config

`kiseki-cli reload` (or SIGHUP) reads the file again: unchanged, nothing
happens; not loading, the errors are printed and the running printer is
untouched; changed, the session ends as for `reconnect` (**motors
released**) and comes up with the new config. Refused while a print runs or
is paused; allowed after an emergency stop (the printer comes up halted).
Command-line options need a restart.

## Files and jobs

Prints start from a file in `<data>/gcode/`. Put files there with
`kiseki-cli upload`, the web page's Files panel, any HTTP client, or `cp`:

```sh
kiseki-cli upload configs/printers/small-print.gcode
curl -T configs/printers/small-print.gcode http://127.0.0.1:8780/api/files/small-print.gcode
kiseki-cli print small-print.gcode
```

* Names: plain `.gcode`, `.gco` or `.g` files, no path, no leading dot, at
  most 255 bytes. At most 256 MiB per file.
* An upload goes to the TCP port with the web page's origin rule, under a
  temporary name renamed when complete.
* The running job's file cannot be replaced or deleted (`state`, HTTP 409).
* The daemon journals the current job in `job.json` (`job-sim.json` with
  `--sim`). After a crash or power cut the next start shows that job as
  **`interrupted`** with the line it reached. It is never resumed.

## Excluding an object through the API

For a print whose file labels its objects ([page 7](07-supported-gcode.md#object-labels-and-excluding-an-object)):

| method | answer |
|---|---|
| `job.objects` | `{job, objects: [{name, center, polygon, excluded, current}], bed: {x: [min, max], y: [min, max]}}`: the objects the job has read so far, in file order (an empty list for a file without labels); `bed` is the config's X and Y limits, for drawing. Refused `state` when no job runs. `job` is the running job's identifier (the `id` of the job status) |
| `job.exclude_object {name, job?}` | `{}`. With `job` (the identifier from `job.objects` or the job status) that is not the running job's the request is refused (`state`, "the job has changed ...") and nothing is excluded; without it the running job is meant. Answered at once, also while the job is paused, with the rules of the G-code `EXCLUDE_OBJECT`: an exact name, the same name again is accepted (no change), an unknown name is refused with the known names, the last object not excluded is refused, a file without labels is refused. Refusals are `state` errors |

The state document's `job` (and `last_job.status`) carries `current_object`
(the object between its markers as the job has read them, a little ahead of
the nozzle), `excluded_objects` and `object_count` (0: no labels; fetch
`job.objects` when it changes). The outlines are not in the state document.
An exclusion is not announced when it starts to apply: while
`current_object` is in `excluded_objects`, that object is being skipped now
(the state follows the job's read position, a little ahead of the nozzle;
moves already handed to the machine still print). Object names in a file
are at most 128 bytes, so the lists stay small.
The event log gets `object excluded: NAME (by client N)` for each new
exclusion and ``exclude object `NAME` refused (by client N): why`` for each
refusal; the job's output (`last_job.output`) names the excluded objects at
the end. Exclusions are not journalled: after a daemon restart the
interrupted job is reported without them. `job.objects` is refused once the
job has ended; `last_job` keeps the names.

## The console during a print

While a print runs or is paused, `kiseki-cli gcode LINE` and the web
console take only these lines:

| line | effect |
|---|---|
| `M104 S..`, `M140 S..` | the heater target changes **at once** |
| `M106 S..`, `M107`, `SET_FAN FAN=.. SPEED=..` | the fan changes at once |
| `M105`, `M114` | temperatures, position |
| `M220 S..`, `M221 S..` | speed and flow factors, from about 2 s ahead of the nozzle |
| `SET_LED ...` | as from the file |
| `SET_GCODE_OFFSET ...`, `GET_GCODE_OFFSET` | the live offset; the next move of the job applies it (`MOVE=1` refused) |
| `SET_HEATER_TEMPERATURE HEATER=.. TARGET=..` | the heater target changes at once, with the `M104` rule below |
| `TURN_OFF_HEATERS` | every heater off at once when paused; while printing refused (the hotend at 0 °C is below `min-extrude-temp`): pause or cancel first |
| `EXCLUDE_OBJECT NAME=..`, `EXCLUDE_OBJECT` | cancel one labelled object of the print, or list the objects ([page 7](07-supported-gcode.md#object-labels-and-excluding-an-object)) |

Everything else (moves, `G28`, `G92`, modes, `M84`, `M400`, `G4`, `M109`,
`M190`, `TEMPERATURE_WAIT`, pressure advance and shaper changes) is
refused, also while paused. `machine.abort` is refused while a job runs
(`job.cancel` ends it); on an idle console it ends a running
`TEMPERATURE_WAIT`, `M109` or `M190` with every heater turned off.

* While printing, a hotend target below `min-extrude-temp` is refused.
  While paused you may cool it; heat it again before you resume, or the
  print fails at its next extruding move.
* During the file's own `M109`/`M190`, your `M104`/`M140` changes what it
  waits for. Turning a heater off during its wait fails the print.
* `M221` accepts 1 to 1000 %: check the number before sending it.
* Changes the file makes in the ~2 s already queued still happen.

## Calibrating the eddy probe

The daemon holds the calibration session, so closing the client releases
nothing:

```sh
kiseki-cli enable
kiseki-cli home x y
kiseki-cli eddy start          # to the calibration X/Y; Z is NOT homed now
kiseki-cli force-move z=-5     # down: any distance, no limit
kiseki-cli force-move z=-0.6   # ... until the nozzle just touches the bed
kiseki-cli eddy accept         # this is Z = 0: sweep, fit, write the file
kiseki-cli home z
```

```text
this position is Z = 0; up to the top, then sampling every height on the way down
51 points 0.000..5.000 mm, 3005098..3062101 Hz, fit RMS 0.0009 mm (largest 0.0025 mm); written to /tmp/kiseki-sim-ender3-skr-mini-test-fixture.eddy-probe.kdl
```

**`force-move` moves blind**: each move goes exactly as far as typed. The
calibration is written to `<printer>.eddy-probe.kdl` beside the config (on
the simulator, to the temporary directory). `eddy status` shows the chip
ids, the calibration, a reading (for a far reading, with the advice to
check a numeric height before homing Z), the device's poll timing since
the previous `eddy status` (`polls` in `eddy.status`; none on the
simulator) and the session; `eddy abort` ends it.
During a session X/Y moves, homing and prints are refused; `disable`,
`reload` and `reconnect` end it. More: `docs/eddy-probe.md` "User procedure".

**From the browser**: `http://127.0.0.1:8780/#/calibration`.

1. "Start eddy sensor calibration" (it offers "Home X Y" and "Enable
   motors" when needed).
2. Bring the nozzle to the bed with the Z buttons (±0.05 to ±25 mm; each
   click is one force-move, nothing stops at the bed), then "Confirm: the
   nozzle touches the bed", or "Abort".
3. The sweep runs with progress ("Stop" ends it); the result, with "Home Z".

The page never repeats a request by itself. The step comes from the
daemon, so a reload or a second browser shows the same step.

## The web pages

With `web/dist` built, `http://127.0.0.1:8780/#/control` shows state and
position, heaters and fans, enable, home, release, recover, reconnect,
abort, reload, the shared console, the Files panel, the job with pause,
resume and cancel, the last job, the event log and the emergency stop. It
reconnects by itself. The `Monitor` section is fed by `kiseki-monitor --web`
on its own port ([page 6](06-running-a-print.md#telemetry-and-the-monitor)),
not by the daemon.

The Job panel of `#/control` shows the live G-code offset with Z buttons
(-0.05, -0.01, +0.01, +0.05 mm) and X/Y fields with "Set XY". Each click
sends one request and is never re-sent; the value shown comes from the
daemon's state, so a click whose answer was lost shows up there or not
at all.

While a job whose file labels its objects runs (or is paused), the
Objects panel of `#/control` shows the plate (the bed from above, X to
the right, Y up; outlines, or a dot at an object's centre) and a list of
the objects. The current object is green, excluded ones hatched and grey.
Click an object on the plate or in the list (Enter or Space with the
keyboard), then press Exclude in the confirm box that names it; that sends
one `job.exclude_object` request. A refusal (the last object, the job has
changed, the job is cancelling) appears in the panel with the daemon's
message. While the current object is an excluded one the panel says it is
being skipped now. Nothing is shown without a job or without labels.
"Zoom to the objects" enlarges the view for a small object on a large bed.
Where shapes overlap the smaller one is on top and takes the click;
excluded shapes take no clicks; the list always works. An object outside
the bed limits is still drawn. Escape cancels the confirm; focus moves to
Cancel when it opens and back to where you were when it closes. Exclude
is available while the job runs, pauses or is paused; the panel says why
when it is not (disconnected, cancelling, a request in flight, last
object). If another client excludes the object you picked, the pick is
dropped with a note. When a new job starts the panel clears until its list
arrives, so a pick is never carried over to the next job.

## Scripts

The API is one JSON message per line on the socket (types in
`crates/kiseki-api`, described in `docs/daemon-proposal.md`; `"api":0`
makes no compatibility promise yet). Answers carry the request's `id`.

```sh
echo '{"id":1,"method":"state.get"}' | nc -U "$XDG_RUNTIME_DIR/kiseki.sock"
```

```text
{"type":"hello","api":0,"daemon":"0.1.0","printer":"ender3-skr-mini-test-fixture","instance":"...","methods":[...]}
> {"id":1,"method":"gcode.run","params":{"line":"M114"}}
{"id":1,"result":{"output":["X:50.0000 Y:50.0000 Z:3.9991 E:0.0000"],"machine":"ready (motors enabled)"}}
> {"id":2,"method":"subscribe","params":{"topics":["state"]}}
```
