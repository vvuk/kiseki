# 9. The daemon

> **Hardware status:** **never run against a real board.** Without `--sim`
> the daemon opens the devices of the config (USB, serial, CAN) exactly as
> `kiseki-cli --config` does, but that path has been tested only against
> the simulated printer behind a pty, not on the SKR; the hardware tests
> are hwtest 196 to 201, 220, 221, 224 to 228. Everything else on
> this page was run on the simulator (`--sim`).

`kiseki-printer` is one long-running process per printer. It owns the
(simulated) machine, takes commands from several clients at once, runs one
print job at a time and publishes its state. Clients are `kiseki-cli`
(commands and an interactive `console`) and the web page `#/control`. The telemetry monitor stays a
separate tool ([page 6](06-running-a-print.md), "The monitor").

## Start it

```sh
cargo build -p kiseki-printer -p kiseki-cli
(cd web && npm ci && npm run build)        # only for the web page
target/debug/kiseki-printer --config configs/printers/ender3-skr-mini.kdl --sim
```

```text
sim: virtual time, paced at 1x real time
printer `ender3-skr-mini`; G-code files in /home/you/.local/share/kiseki/ender3-skr-mini/gcode
api: unix socket /run/user/1000/kiseki.sock (mode 0600)
api: ws://127.0.0.1:8780/api/ws; web app http://127.0.0.1:8780/#/control (files from .../web/dist)
```

| option | meaning | default |
|---|---|---|
| `--config FILE`, `--board-dir DIR`, `--include-dir DIR` (the last two repeatable) | the printer config, extra directories searched for its boards (before the config's own, `boards/` and `../boards/`) and for `include` files, as `kiseki-cli` | none: a config in `configs/printers/` finds its boards through `../boards` |
| `--sim` | a simulated printer instead of the config's devices | off: real devices |
| `--no-rt` | do not ask for real-time priority for the link threads (real devices) | asked, unless the config says `realtime-priority #false` |
| `--pace N` (with `--sim`) | hold the simulated printer to N times real time | 1 |
| `--realtime` | simulate on the real clock instead of paced virtual time | off |
| `--seed N` | the simulation's seed | 1 |
| `--socket PATH` | the Unix socket | `$XDG_RUNTIME_DIR/kiseki.sock`; required when `XDG_RUNTIME_DIR` is not set |
| `--listen ADDR:PORT`, `--no-listen` | the WebSocket and the web app | `127.0.0.1:8780` |
| `--allow-origin ORIGIN` | a further web origin that may connect (repeatable) | none |
| `--static DIR` | the built web app | `web/dist` near the binary or in the source tree |
| `--data DIR` | data directory; G-code files are in `DIR/gcode/` | `$XDG_DATA_HOME/kiseki/<printer>/` |
| `--telemetry[=PATH\|ADDR:PORT]` | the telemetry tap for `kiseki-monitor` | off |

A config that does not load does not stop the daemon: it stays up in the
state `config-error` with the diagnostics in its state, and takes no
commands. Ctrl-C (or SIGTERM) cancels a running job, shuts the machine
down (heaters off, every device halted, **motors released**) and removes
the socket; a second Ctrl-C exits at once (the board's host-loss timeout,
5 s by default, then releases the drivers).

## Real devices

```sh
target/release/kiseki-printer --config configs/printers/ender3-hwtest.kdl
```

* **Device not there at start** (USB unplugged, printer off, wrong id):
  the daemon stays up in `no-device`; `status` shows the reason, and the
  daemon tries again every 2 s. Plug the board in and it comes up `idle`
  with the motors released.
* **Device lost later** (cable pulled, board reset): the machine faults,
  a running print ends `failed`, `status` shows the device's link as
  lost. The board itself stops: its host-loss timeout releases the
  drivers and its thermal safety turns the heaters off. **Nothing
  reconnects by itself.** `recover` cannot reattach a lost link; once the
  board is back, `kiseki-cli reconnect`.
* **`reconnect`** ends the session (heaters off, every device halted,
  **every motor released: Z may drop**) and brings the devices up again.
  Homing, heater targets and the console's G90/G91 and feed are lost. It
  is also the way back after an emergency stop on a lost link: the new
  machine comes up halted and needs a `recover`.
* **One owner per board**: the daemon owns its devices from start to
  exit, also while it retries in `no-device`, across `reconnect` and
  `reload`, and while a board is unplugged, resets or comes back as
  another `/dev/ttyACM*`: it holds each board's USB id, and any Kiseki
  program that opens a board by any path (`/dev/ttyACM0`, a by-id name)
  checks the id of the board behind that path first (from the kernel,
  without talking to the board). Another daemon or a `kiseki-device` or `kiseki-cli` on the same board is refused
  before it sends anything; a second daemon stays in `no-device` with
  `last_error` naming the owner (`... is in use by another Kiseki process
  (pid N, kiseki-printer) ...`) and takes the board when the first exits.
  Locks live in your own `$XDG_RUNTIME_DIR/kiseki` (created `0700`); a
  program run as root uses `/run/lock/kiseki` instead. Programs of
  different users (root included) do not see each other's locks: run the
  daemon and the CLI as the same user. That includes `sudo`: a Kiseki
  program under `sudo` runs as root, uses `/run/lock/kiseki` and does
  not see your daemon's locks, so do not use `sudo` for a board your
  daemon owns (and with `sudo -E` a kept `KISEKI_LOCK_DIR` that does not
  exist yet is created owned by root, after which your own programs are
  refused there until it is removed). Without `XDG_RUNTIME_DIR` (a
  system service with a non-root `User=`, some `su` shells) every start
  is refused with the reason: set `KISEKI_LOCK_DIR` to a directory of
  yours, the same for every Kiseki program that must contend (an unusable
  `KISEKI_LOCK_DIR` is refused, never
  replaced). Another local user can block a board by holding
  its lock file (denial of service), or by creating a lock file before
  you lock it and removing it later, but cannot make Kiseki damage a file
  through the lock directory. A board in its bootloader has no Kiseki
  identity: only the lock on its port protects it there.
* **Real-time priority**: the link threads ask for it as `kiseki-cli`
  does; without the right limits you get one warning per thread and the
  daemon runs at normal priority.
* **As a service**: `docs/user/examples/kiseki-printer.service` is a
  systemd user unit to adapt (not tested). As a user unit it gets your
  `$XDG_RUNTIME_DIR`, so its device locks are the ones your own
  `kiseki-cli` sees.

**Access.** The Unix socket is readable and writable by its owner only.
The TCP port listens on loopback, and **any process of any user on the
same machine can open it and drive the printer**: on a shared machine
start the daemon with `--no-listen` and use the socket alone. `--listen`
with another address makes the API reachable from the network **without
any authentication** (the daemon prints a warning); use an ssh forward
instead.

A web page may connect only if it was opened at the address it reaches
the daemon on (`http://127.0.0.1:8780`, `http://localhost:8780`; with
`--listen 0.0.0.0:8780` also `http://<the machine's address>:8780`), or
from an origin named with `--allow-origin`. A host name
(`http://printer.local:8780`) or a forwarded port is such a case: the
page loads, then shows that it cannot connect, until the daemon is
started with `--allow-origin http://printer.local:8780`.

The daemon serves at most 64 connections at once; one more is refused
(`503` on the port; on the socket it gets the hello and may send one
short request within a quarter second: `kiseki-cli estop` still
stops the printer, anything else gets a `busy` error line). Stopping the
daemon (Ctrl-C, SIGTERM) cancels or aborts what runs; after one second it
halts the machine, so a long dwell does not hold it up; after five
seconds it stops trying and closes.

## Emergency stop by signal

`kill -USR1 <pid of kiseki-printer>` is an emergency stop that leaves the
daemon running: exactly what `kiseki-cli estop` does (queued
commands cancelled, heaters off, motion halted, the machine `faulted`
with "emergency stop (signal)"; sent during start-up it is applied as
soon as the printer is up). It needs no socket, so it works when every
connection is taken or a client hangs. Sending it again is harmless.
Afterwards everything is refused until you `recover`, as after any
emergency stop; each further stop needs its own `recover` afterwards.
Simulator only, like the rest of the daemon.

## Reloading the config

After editing the printer config, `kiseki-cli reload` (or
`kill -HUP <pid of kiseki-printer>`) loads the file again:

* **unchanged**: nothing happens;
* **does not load**: the errors are printed (exit code 1) and the running
  printer is not touched; with SIGHUP they are in the event log
  (`kiseki-cli log`);
* **changed**: the session ends exactly as for `reconnect` (heaters off,
  every device halted, **motors released, homing lost**) and the printer
  is brought up with the new config.

It is refused while a print runs or is paused and during start-up. It is
allowed after an emergency stop: the printer then comes up halted and
still needs `recover`. A daemon that started with a broken config
(`config-error`) comes up once a reload finds the file fixed. Restart the
daemon instead to change its command-line options or the real-time
priority setting. A burst of SIGHUPs counts as one reload and refused ones
are logged at most once a second. A SIGHUP in the first moments of start
(before the daemon has registered its signal handlers) ends the daemon
with the default action.

## Ending a long command

`kiseki-cli abort` asks the console or typed command that is
running now (a slow move, a homing, a probing run, a heat wait) to end.
It says what it did: abort requested, or the command cannot be aborted (a
reload, reconnect or recover), or nothing was running. It is a request,
not a guarantee; the emergency stop is the
reliable stop:

* a move, homing or probing stops, and the machine is `faulted` (every
  device halted, heaters off, homing lost) until `recover`; a heat wait
  (M109, M190) ends with every heater target set to 0 and the machine
  stays ready;
* unlike the emergency stop it latches nothing and cancels nothing that
  waits behind: those commands run next (and are refused while the
  machine is faulted). `clear-queue` drops them first if they should not
  run;
* a dwell (`G4`) with nothing moving ends at once without a fault: the
  motion queued behind it is dropped, the line is answered `cancelled`
  and the machine stays ready (a dwell between moves of a run faults as
  a move does);
* it is refused during a print (use `cancel`, or the emergency stop);
* with nothing running it does nothing.

The emergency stop remains the one command that always stops the
printer, whatever runs and whatever waits.

`kiseki-cli clear-queue` drops every command still waiting
(each is answered `cancelled`); the running one goes on.

`kiseki-cli log [--after SEQ] [--limit N]` prints the kept event
log (the last 500 events), oldest first, 100 per page by default; when
more follow it prints the `--after` value for the next page.

## Files

A print starts from a file in the daemon's G-code directory
(`<data>/gcode/`). Put files there by uploading them, from the web page's
Files panel, `kiseki-cli upload`, or any HTTP client:

```sh
kiseki-cli upload configs/printers/small-print.gcode
curl -T configs/printers/small-print.gcode http://127.0.0.1:8780/api/files/small-print.gcode
```

or by copying them in (`cp ... ~/.local/share/kiseki/ender3-skr-mini/gcode/`).

* Only plain files with the extensions `.gcode`, `.gco` and `.g` are
  listed, uploaded or deleted; names with a path, a leading dot or a
  control character, or longer than 255 bytes, are refused.
* An upload goes to the daemon's TCP port (`--listen`, default
  `127.0.0.1:8780`), with the same access rule as the web page: a
  browser page from another site is refused; there is no password yet.
  With `--listen` on an address other than loopback, anyone who can reach
  that port can upload, delete and print files.
* At most 256 MiB per file. An upload is written under a temporary name
  and renamed when complete: an interrupted upload leaves nothing, and an
  existing file of that name is replaced only by a complete one. The body
  must arrive within 60 s plus 1 s per 100 kB, else the upload is refused
  and nothing is written. Unfinished uploads a crash left behind are
  removed at the next start.
* The file of the running job cannot be replaced or deleted until the job
  has ended (`state` error, HTTP 409). A print of a file cannot start in
  the moment its upload is being put in place (`state`, "being
  uploaded"); start it again once the upload has answered.
* `kiseki-cli delete NAME` (or the page's Delete button) removes
  a file.

## After a restart

The daemon keeps a journal of the current job, `job.json` in the data
directory (`job-sim.json` with `--sim`). If the daemon stops during a
print (a crash, a power cut, a `kill -9`), the next start shows that job
as the last job with state **`interrupted`**, the line, layer and Z it
had reached, and a warning in the event log. The job is **not resumed**:
the machine comes up as after every start, motors released and heaters
off. A journal that cannot be read is a warning; the daemon starts
anyway.

A clean shutdown waits at most 5 s for the journal's last record (after
the machine is already shut down). If the disk does not answer in that
time (a hung network mount, a stalled SD card), the event log says so,
the daemon exits anyway, and the next start may show a job that had
finished as `interrupted`. A job that did not finish is never shown as
`done`. The exit code is 0 even when a daemon thread had to be left
behind at shutdown (only the event log says so); 70 means a daemon
thread failed.

## One-shot commands

The same program runs one command and exits (`kiseki-printer` slice 1;
simulator only so far, hardware test 251). It brings the printer up once,
acts through the same command queue, emergency-stop latch and job runner
as the daemon, and ends through the daemon's shutdown (every device
halted, heaters off, motors released).

```sh
kiseki-printer --config configs/printers/ender3-skr-mini.kdl check
kiseki-printer --config configs/printers/ender3-skr-mini.kdl --sim run configs/printers/small-print.gcode
kiseki-printer --config configs/printers/ender3-skr-mini.kdl --sim print configs/printers/small-print.gcode   # the same
kiseki-printer --config configs/printers/ender3-skr-mini.kdl --sim exec M17 G28 "G1 X50 Y50 F6000" M114
echo M105 | kiseki-printer --config configs/printers/ender3-skr-mini.kdl --sim exec -
```

| command | does |
|---|---|
| `check` | load and check the config, print its summary; opens no device |
| `run FILE`, `print FILE` | FILE (any path; not copied anywhere) as a print job. On a terminal one live line and the keys `p` pause, `r` resume, `c` cancel; otherwise a line every 10 s of machine time |
| `exec LINE...` | console lines in order (each argument is one line, `;` starts a comment as in G-code and never separates lines, `-` reads stdin); each line's output as it is answered; stops at the first line that fails. Moves need the motors enabled: start with `M17` |
| `exec --file FILE [--stats]` | the file's lines (`-`: stdin) as console G-code with lookahead across them, no print job (API `gcode.batch`); stops at the first line that fails (`line N`...); `--stats` adds the motion statistics (moves, runs, full stops, junction speeds, per device the least queued motion, segments, bytes, CAN frames and their rates). Replaces `kiseki-cli --config ... gcode FILE` |

Options go before the command. Unlike the daemon a one-shot listens on
nothing unless `--socket PATH` or `--listen ADDR:PORT` is given (then
`kiseki-cli --socket PATH` can watch or cancel it), keeps its data in a
private temporary directory removed at exit unless `--data DIR` is given
(then the emergency-stop latch and job journal there count, as for the
daemon; without it, on real devices, a latch the daemon left set in its
default data directory refuses the run with exit 3 before any device is
opened: start the daemon and `kiseki-cli recover` first; the latch file
is only read, never cleared; only the default data directory of the
user running the one-shot is looked at, `$XDG_DATA_HOME/kiseki/<printer>`
or `~/.local/share/kiseki/<printer>`, `<printer>` being the config file's
name without `.kdl`: the latch of a daemon run with `--data DIR`, as
another user (a system service with `User=`), under another
`XDG_DATA_HOME` or `HOME` (`sudo`) or from a config file of another name
is not seen, so pass the same `--data DIR` to the one-shot to have it
count), tries the bring-up once, and under `--sim` runs virtual time as
fast as the computer allows (`--pace N`: N times real time;
`--realtime`: the real clock). `--quiet` prints only errors and the final
line. Two `--sim` one-shots never collide. On real devices it takes the
same device locks as the daemon: a board a running daemon owns is refused
before a byte is sent, with a hint to use `kiseki-cli` (or `kiseki-device`).

| exit code | meaning |
|---|---|
| 0 | done (job `done`, every line OK, config loads) |
| 1 | a line failed, the job failed, the machine faulted or was stopped by SIGUSR1, `check` found errors, the file is not readable |
| 2 | the job was cancelled (a `c` key or another client) |
| 3 | not ready: config error, no device, bring-up failed, latched at start, board owned by another process |
| 64 | usage |
| 70 | an internal thread failed (the machine was halted) |
| 130 | the first Ctrl-C / SIGTERM: the job cancelled cleanly or the line aborted |
| 131 | a second one: emergency stop; a third exits at once |

SIGHUP is ignored. A first signal during a long `G4` ends it at once.

Options of the daemon and every command (before the command):
`--unknown POLICY` (unknown G-code: `harmless`, `error`, `warn`,
`ignore=M104,...`), `--stop-at-corners`, `--merge-tolerance U` (microsteps,
0 to 1), `--allow-firmware-mismatch`, `--force-can-reset` (real devices);
with `--sim` only: `--sim-start X,Y,Z`, `--sim-bed-tilt C,BX,BY`,
`--sim-bed-surface BOWL,TWIST,BUMPS`, and with `--sim --realtime` only
`--sim-pty` (the simulated devices on pseudo-terminals) and `--sim-scale S`.

## Calibration and readings through the API

These requests reach what the standalone `kiseki-cli --config ... machine`
prompt does (binaries slice 3; simulator only so far, hardware test 252).
`kiseki-cli` has a command for each (`skip-dwell`, `endstops`,
`heater calibrate`, `probe-at`, `mesh`; table above); as JSON lines on the
socket:

| request | does | standalone |
|---|---|---|
| `machine.skip_dwell` | ends the `G4` being waited out (console, a batch or a print, also while printing) and goes on with the next line; nothing else is dropped. A heat wait is not ended. Answers `{"skipped":true}`, or `false` when no dwell was running (nothing is remembered for a later one) | none |
| `machine.endstops` | every endstop's level and whether it counts as triggered, read now (no motion) | `endstops` |
| `heater.calibrate {"heater":"hotend","target":200,"fan":"part"}` | identifies the heater's model: several minutes with the heater on; answers with the `control "model" { ... }` text to put in the config. Each phase is an `event` with `"progress":"heater-calibrate"`. Start from a cold, steady heater. The fan is back at its previous duty afterwards; a fan set by a rule or linked to a heater is refused. `machine.abort` ends it with the heater off (the machine stays as it was); `estop` halts everything | `calibrate H T [fan]` |
| `probe.at {"x":150,"y":150}` | one switch-probe measurement with the nozzle at X/Y (X, Y, Z homed) | `probe-at X Y` |
| `mesh.get` | the bed mesh held: grid, values (one row per Y), statistics, whether it is in force; `null` without one | `mesh show` |
| G-code `SET_FAN FAN=name SPEED=0.5` | a fan by name | `fan F D` |

The state document also lists `sensors` (temperature sensors without a
heater: name, temperature, or the sensor fault) and `leds` (each `led` with
its brightness, each `neopixel` with the colour of every LED). `Z_TILT_ADJUST`
and `BED_MESH_CALIBRATE` send each probing pass or point as an `event` with
`"progress":"z-tilt"` or `"bed-mesh"` while they run (the same lines are in
the answer). A heater that is neither the extruder nor the bed still has no
G-code to heat it (`heat H T` of the standalone prompt): open.

## The command-line client

`kiseki-cli [--socket SOCK] COMMAND`; `SOCK` defaults to the daemon's
default socket (`$XDG_RUNTIME_DIR/kiseki.sock`; without
`XDG_RUNTIME_DIR` it must be given).

```sh
kiseki-cli status
kiseki-cli enable
kiseki-cli home            # or: home x y
kiseki-cli gcode G1 X50 Y50 F6000
kiseki-cli gcode M114
kiseki-cli files
kiseki-cli print small-print.gcode
```

```text
printer ender3-skr-mini: idle
machine configured
position X not homed Y not homed Z not homed
heater hotend: 22.0 / 0 °C
heater bed: 22.0 / 0 °C
...
X:50.0000 Y:50.0000 Z:3.9991 E:0.0000
machine ready (motors enabled)
...
small-print.gcode running: 53.1 %, line 26 of 58, layer 1, 177 s elapsed, about 156 s left
small-print.gcode done: 100.0 %, line 58 of 58, layer 2, 191 s elapsed, about 0 s left
```

| command | does |
|---|---|
| `status` | summary, machine state, position, each device (connected or link lost), heaters, temperature sensors, fans, LEDs, job, last job |
| `temps` | heaters and temperature sensors only |
| `endstops` | every endstop's level and whether it counts as triggered, read now |
| `mesh [show]` | the bed mesh held (`mesh calibrate`, `mesh clear`: `BED_MESH_CALIBRATE`, `BED_MESH_CLEAR`) |
| `gcode LINE` | one console line; returns when its motion has ended (during a print: see "The console during a print"); progress lines of `Z_TILT_ADJUST` and `BED_MESH_CALIBRATE` are printed as they come |
| `batch FILE [--stats]` | the file's lines (`-`: stdin) as console G-code with lookahead across them, no print job; stops at the first line that fails (exit 1); `--stats` adds the motion statistics, as `kiseki-printer exec --file`. The whole file goes as one request of at most 1 MiB; a larger file is refused before it is sent (exit 1): upload it and `print` it, or use `kiseki-printer exec --file` |
| `home [x] [y] [z]`, `enable`, `disable`, `recover` | the same as G28, M17, M84, M999 |
| `force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]` | relative move, homed or not, no limit check; every moved axis becomes unhomed |
| `reconnect` | end the session (motors released, heaters off) and bring the devices up again |
| `files` | the G-code directory |
| `upload LOCAL [NAME] [--http ADDR:PORT]` | put a file there (over the TCP port, default `127.0.0.1:8780`) |
| `delete NAME` | remove a file (not the running job's) |
| `print FILE [--no-wait]` | start a job and follow it; exit code 0 done, 1 failed, 2 cancelled. Interrupting the client leaves the job running |
| `pause`, `resume`, `cancel` | job control (from another terminal) |
| `estop` | emergency stop |
| `reload` | load the config file again (above); exit code 1 when it does not load |
| `abort` | ask the running console or typed command to end (above; `estop` is the reliable stop) |
| `skip-dwell` | end the dwell (`G4`) being waited out now; the next line runs (also during a print) |
| `clear-queue` | drop every waiting command |
| `log [--after SEQ] [--limit N]` | the event log |
| `heater calibrate HEATER TARGET [FAN]` | identify the heater's model (several minutes, progress printed live); ends with the `control "model"` text for the config; `abort` ends it with the heater off |
| `probe-at X Y` | one switch-probe measurement with the nozzle at X Y (X, Y, Z homed) |
| `eddy status\|start\|accept\|abort` | eddy probe calibration (below) |
| `console` | the interactive session (below) |

Exit codes: 0 done; 1 the daemon answered with an error (refused, a
failed line, a fault, a job that failed); 2 the followed job was
cancelled; 3 no daemon (nothing listens on the socket, or the connection
was lost); 64 usage. A refused command prints the error code and the
reason:

```text
error: state: gcode.run: not while faulted
```

`--daemon` (the spelling before) is refused: drop it, and write the
socket as `--socket SOCK`.

## The console

`kiseki-cli console` is an interactive session with the daemon, in place
of the standalone `kiseki-cli --config ... machine` prompt:

```text
$ kiseki-cli console
connected to ender3-skr-mini (idle); `help` for commands, `quit` to leave
kiseki> enable
machine ready (motors enabled)
kiseki> home
machine ready (motors enabled)
kiseki> G1 X50 Y50 F6000
machine ready (motors enabled)
kiseki> G4 S600
^C
abort requested for gcode.run (it ends at its next check; estop is the reliable stop)
[warn] machine.abort by client 2: gcode.run told to end
error: cancelled: aborted (machine.abort): dwell ended: aborted; the rest of the queue was dropped
kiseki> quit
```

* A line that starts with a command word of the table above (`status`,
  `temps`, `endstops`, `home`, `mesh`, `probe-at`, `heater calibrate`,
  `eddy ...`, `print`, ...) runs that command; `sleep S` waits S seconds
  in the client, `help` lists the words, `quit` (or Ctrl-D) leaves. Any
  other line is console G-code. Words of the old prompt that are G-code
  now (`position`, `move`, `heat`, `wait`, `fan`, `led`, `z-tilt`,
  `shutdown`) answer with the G-code to use.
* Events (state changes, warnings, faults, progress of `Z_TILT_ADJUST`,
  `BED_MESH_CALIBRATE` and `heater calibrate`) are printed as they
  arrive, as `[warn] ...` or `[bed-mesh] ...`.
* Ctrl-C while a line runs sends `abort` for it; at the prompt it does
  nothing to the printer. During `sleep` it ends the sleep.
* While a line runs you can still type: `estop`, `abort`, `skip-dwell`,
  `clear-queue`, `pause`, `resume` and `cancel` are sent at once; any
  other line waits and runs after the current one.
* `print NAME` in the console starts the job and returns (job progress
  is in `status` and the events).
* Leaving the console changes nothing on the printer: motors stay as
  they are (the old prompt released them).
* Scripts: when its input is not a terminal (a pipe or a file), the
  console runs the lines strictly in order (the immediate words too),
  prints no prompt, and stops at the first line that fails, with exit
  code 1; at the end of the input it exits 0.

```sh
printf 'enable\nhome\nG1 X10 F6000\nM114\nendstops\n' | kiseki-cli console
```

## The console during a print

While a print runs or is paused, `kiseki-cli gcode LINE` (and
the web page's console) still works, for a short list of lines:

| line | what happens |
|---|---|
| `M104 S..`, `M140 S..` | the heater target changes **at once**, not after the motion already queued |
| `M106 S..`, `M107` | the fan changes at once |
| `SET_FAN FAN=.. SPEED=..` | that fan changes at once (a fan run by the motors or by a temperature is refused) |
| `M105`, `M114` | temperatures, position |
| `M220 S..`, `M221 S..` | the print's speed and flow factors, from where the print has been read to (about 2 s ahead of the nozzle) for the rest of the job |
| `SET_LED ...` | as from the file |

Everything else is refused with a reason, nothing done: moves, `G28`,
`G92`, `G90`/`G91`, `M82`/`M83`, `M84`, `M400`, `G4`, `M999`, `M109`
and `M190` (they would wait; use `M104`/`M140` and watch the
temperature), pressure advance and input shaper changes. No move is
allowed while paused either: the print resumes exactly where it stopped.

Things to know:

* While the print is running, a hotend target below the extruder's
  minimum (`min-extrude-temp`) is refused: the next extruding move would
  stop the printer with a fault. While paused you may cool it; heat it
  again (`M104 S..`, then wait until it is there) before you resume, or
  the print stops `failed` at its next extruding move.
* While the print waits for a heater (the file's `M109`/`M190`), an
  `M104`/`M140` from the console changes what it waits for: the wait
  ends at your target, and the print goes on at your temperature until
  the file sets one again. The rule above still applies there: a hotend
  target below the minimum (`M104 S0` too) is refused while the print is
  not paused. Turning the bed off (`M140 S0`) during its wait, or the
  hotend while paused in its wait, ends the print `failed` ("turned off
  while waiting"); a hotend set below the minimum while paused there ends
  it `failed` at the first extruding move after resume, nothing extruded.
* `M221` takes 1 to 1000 % during a print as from a file: a wrong value
  (`M221 S1000` extrudes ten times the filament) ruins the print without
  a warning. Check the number before you send it.
* A temperature or fan change the file asked for in the ~2 s of motion
  already queued still happens when the nozzle gets there; so does any
  later one in the file.
* At most 16 lines wait for the job; `cancel`, the emergency stop and
  `queue-clear` answer the waiting ones `cancelled`.

## Calibrating the eddy probe

Simulator only so far (hardware tests 239 to 242). The daemon holds the
calibration session, so closing the client releases nothing:

```sh
kiseki-cli enable
kiseki-cli home x y
kiseki-cli eddy start          # to the calibration X/Y; Z is NOT homed now
kiseki-cli force-move z=-10    # down: any distance, no limit
kiseki-cli force-move z=-0.1   # ... until the nozzle just touches the bed
kiseki-cli eddy accept         # this is Z = 0: sweep, fit, write the file
kiseki-cli home z              # works at once with the new calibration
```

`force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]` (API `machine.force_move`, G-code
`FORCE_MOVE X= Y= Z= SPEED=`) moves the named axes by that much, homed or not,
with no limit check, no budget and no direction check (user decision
2026-12-02): it goes exactly as far as you type. Every axis it moves
becomes unhomed. It is a normal queued command: refused during a print,
while faulted or with an emergency stop latched.

`eddy status` shows the chip, the calibration, a reading and the
session; `eddy abort` ends a session. A print (`job.start`) is refused
while a session is open. `eddy accept` names the open session: one from
an old view (the session ended or another was started) is refused
`state` and nothing moves. During a session X/Y moves (also X/Y
force-moves) and homing are refused; `disable`/M84, `reload` and
`reconnect` run and end the session (`eddy status` says why). Details:
`docs/eddy-probe.md` "User procedure".

**From the browser** (simulator only, hardware tests 243 and 244): open
`http://127.0.0.1:8780/#/calibration` (the "Calibration" section; the eddy
probe is its first procedure). Three steps:

1. "Move the sensor over the bed, then start" and the button "Start eddy
   sensor calibration" (with X and Y not homed it offers "Home X Y", and
   "Enable motors" when they are off).
2. Move the nozzle just down to the bed: two rows of Z buttons, +0.05,
   +0.1, +0.25, +0.5, +1, +5, +10, +25 mm and the same down. Each click is
   one force-move, queued in the order clicked; nothing stops a move at
   the bed. Then "Confirm: the nozzle touches the bed" (it waits until
   every move sent has finished), or "Abort".
3. The calibration moves run with their progress ("Stop" ends them), then
   the result (points, range, RMS, largest residual, warnings, the file)
   with "Home Z".

The page never repeats a request by itself, also not after the
connection comes back. The step comes from the daemon, so a reloaded page
or a second browser shows the same step and may continue; when the
session ends any other way (disable, reload, reconnect, a fault, an
emergency stop, Abort on another page) the page goes back to the first
step and says why.

## Rules to know

* **One console.** Every client's lines go through one interpreter in one
  order: G90/G91, the feed rate and the E position are shared.
* **The console does not enable the motors.** Send `M17` (or `enable`)
  first. Starting a print enables them.
* **While a job runs or is paused, `home`, `enable`, `disable`, `recover`
  are refused; console lines go to the job.** Pause, resume, cancel and
  the emergency stop work. See "The console during a print".
* **Emergency stop** never waits for other commands. It turns every heater
  off, halts every device and leaves the machine `faulted` with the motors
  still enabled (they are released after the config's
  `faulted-release-timeout`). A running job ends `failed`. It acts every
  time it is sent, also on a machine that is already faulted.
* **An emergency stop cancels what was sent before it.** Every command
  still waiting is answered `cancelled` and does not run. From then on
  the daemon refuses everything except `recover`, and only a `recover`
  sent **after** the stop clears it: one that was already waiting or
  running when the stop arrived does not, nor does `M999` on the console
  or in a G-code file.
* **Nothing recovers by itself.** After a fault (an emergency stop, a
  device fault, a lost link) the daemon stays `faulted` and refuses
  everything except `recover` and `reconnect`. Homing is lost.
* **The state is always current, the machine values may lag.** While one
  operation keeps the machine busy (homing, above all) the position and
  temperatures shown are from before it; the state says how old they are
  (`machine_age_s`, "values N s old" on the web page) and which command
  runs.
* **A stop survives a restart.** The latch is kept in `estop-latched` in
  the data directory: a daemon restarted after an emergency stop (by hand
  or by systemd) comes up `faulted`, the machine halted, until you send
  `recover`. The same holds when the board still holds a fault from
  before (a heater or sensor fault, a halt): it is shown in the state and
  the event log and needs `recover`. Only `HostLost` (what the board
  reports after any previous daemon went away) is a warning, and the
  daemon comes up `idle`. If the latch file cannot be read the daemon
  comes up latched; if it cannot be written or removed (a read-only data
  directory) the state's error line says so, and a recover then clears
  the stop only until the next start. The simulator (`--sim`) keeps its
  own latch file, `estop-latched-sim`.
* **A daemon bug stops the printer.** If any thread of the daemon fails,
  it halts the machine (heaters off), keeps the stop latched and exits
  with code 70; systemd restarts it, latched.
* A long console command is ended by `abort` (not a dwell) or the
  emergency stop.

## The web page

With `web/dist` built, open `http://127.0.0.1:8780/#/control`: state and
position, heaters and fans, enable / home / release / recover /
reconnect, abort (of the running command) and reload config, the shared
console, a Files panel (list, upload, print, delete), the job with pause,
resume and cancel and the last job (also an `interrupted` one), the event log,
and the emergency stop button. The page reconnects by itself when the
daemon restarts. `#/calibration` is the eddy-probe calibration (above).

The `Monitor` section of the same app is fed by `kiseki-monitor --web`,
not by the daemon: opened from the daemon's port it shows "monitor away".
Start the daemon with `--telemetry` and run `kiseki-monitor --web` as on
[page 6](06-running-a-print.md), then open the monitor on its own port
(8765).

## Scripts

The API is one JSON message per line on the Unix socket (types in
`crates/kiseki-api`, described in `docs/daemon-proposal.md`, sections 4
and 12). The version (`"api":0` in the first line the daemon sends) makes
no compatibility promise yet.

One-shot use works with a client that closes its sending side: the
daemon answers every request it got, then closes.

```sh
echo '{"id":1,"method":"state.get"}' | nc -U "$XDG_RUNTIME_DIR/kiseki.sock"
```

A request line longer than 1 MiB ends the connection.

Answers carry the request's `id`; match them by it. Most come in the
order of the requests, but `files.list` and `files.delete` are answered
by another thread and can overtake or follow other answers on the same
connection.

```text
{"type":"hello","api":0,"daemon":"0.1.0","printer":"ender3-skr-mini","instance":"...","methods":[...]}
> {"id":1,"method":"gcode.run","params":{"line":"M114"}}
{"id":1,"result":{"output":["X:50.0000 Y:50.0000 Z:3.9991 E:0.0000"],"machine":"ready (motors enabled)"}}
> {"id":2,"method":"subscribe","params":{"topics":["state"]}}
{"id":2,"result":{"topics":["state"]}}
{"topic":"state","data":{"summary":"idle",...}}
```
