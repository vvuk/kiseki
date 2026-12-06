# 6. Running a printer from the command line

`kiseki-printer` runs one command against a printer and exits: it brings
the printer up once, acts through the same command queue, emergency-stop
latch and job runner as the daemon ([page 9](06-running-kiseki.md)), and ends
through the daemon's shutdown (every device halted, heaters off, motors
released). With `--sim` every device of the config is simulated, running
the same device logic as the firmware, in virtual time as fast as the
computer allows.

```text
kiseki-printer --config FILE [OPTIONS] check
kiseki-printer --config FILE [OPTIONS] run FILE        (print FILE is the same)
kiseki-printer --config FILE [OPTIONS] exec LINE...
kiseki-printer --config FILE [OPTIONS] exec --file FILE [--stats]
```

| command | does |
|---|---|
| `check` | load and check the config, print a summary; opens no device |
| `run FILE` | FILE as a print job with progress, pause, resume, cancel |
| `exec LINE...` | console lines in order (one argument per line; `-` reads stdin); stops at the first that fails |
| `exec --file FILE [--stats]` | the file's lines as console G-code with lookahead across them, no job; `--stats` adds motion statistics |

Console lines do not enable the motors: start with `M17`.

## Options

Options go before the command.

| option | meaning |
|---|---|
| `--sim` | simulate the config's devices |
| `--pace N`, `--realtime` | with `--sim`: hold to N times real time; or run on the real clock |
| `--seed N` | simulation seed (link jitter) |
| `--sim-start X,Y,Z` | where the simulated toolhead is before homing |
| `--sim-bed-tilt C,BX,BY`, `--sim-bed-surface BOWL,TWIST,BUMPS` | an uneven simulated bed |
| `--sim-pty`, `--sim-scale S` | with `--sim --realtime`: simulated devices on ptys |
| `--unknown POLICY` | unknown G-code: `harmless` (default), `error`, `warn`, `ignore=M201,...` ([page 7](08-supported-gcode.md#everything-else-the-unknown-command-policy)) |
| `--stop-at-corners`, `--merge-tolerance U` | lookahead off; segment merge tolerance (microsteps, 0 to 1) |
| `--allow-firmware-mismatch` | run against an image built for other options (a warning instead of a refusal; for tests) |
| `--force-can-reset` | reset CAN node ids although another host seems active |
| `--board-dir DIR`, `--include-dir DIR` | extra search directories (repeatable) |
| `--no-rt` | no real-time priority for the link threads |
| `--telemetry[=PATH\|ADDR:PORT]` | open the telemetry tap (below) |
| `--quiet` | only errors and the final line (`run`, `print`, `exec`) |
| `--socket PATH`, `--listen ADDR:PORT` | listen, so `kiseki-cli --socket PATH` can watch or cancel the run |
| `--data DIR` | data directory (default: a private temporary one, removed at exit) |

On real devices a one-shot takes the same device locks as the daemon: a
board a running daemon owns is refused before a byte is sent (use
`kiseki-cli` then). An emergency stop the daemon left latched in its
default data directory refuses the run (exit 3): start the daemon and
`kiseki-cli recover` first.

## Exit codes and signals

| code | meaning |
|---|---|
| 0 | done: job done, every line OK, config loads |
| 1 | a line failed, the job failed, the machine faulted (SIGUSR1 included), `check` found errors, the file cannot be read |
| 2 | the job was cancelled (the `c` key, another client) |
| 3 | not ready: config error, no device, bring-up failed, latched at start, board owned by another process |
| 64 | usage (an unknown option, a bad value; an unknown extra word on the command line exits 1, ksk-p1d3) |
| 70 | an internal thread failed (the machine was halted) |
| 130 | the first Ctrl-C or SIGTERM: job cancelled, or the line aborted and the queue cleared |
| 131 | a second one: emergency stop |

SIGUSR1 is an emergency stop (sent during start-up it applies as soon as
the printer is up). SIGHUP is ignored.

## A G-code file

```sh
(echo M17; cat configs/printers/square.gcode) | kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl \
    --sim --sim-start 20,20,3 --quiet exec --file - --stats
```

```text
18 lines ok; machine ready (motors enabled)
motion: 9 moves (9 queued), 1 dwells, 1 runs, 1 full stops inside runs; 689.6 mm planned over 7.975 s; junction speed mean 2.5 mm/s, max 5.0 mm/s; 0 unknown commands skipped
  device main: least queued motion 149.9 ms, 0.000 s below the 100 ms guarantee
  device main: 67 segments (4/s), 871 B (58 B/s), 176 classic CAN frames (12/s, plus one ack frame per segment back)
```

`least queued motion` should stay above the 100 ms guarantee
([`docs/motion.md`](../motion.md)). For the 23 000-line
`configs/printers/test-print.gcode` use a release build.

## A print job

```sh
kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim run configs/printers/small-print.gcode
```

```text
running  53.7% line 26/58 layer 1 Z0.20 0:03:24 left ~0:02:56 hotend 200/200 bed 60/60
done 100.0% line 58/58 layer 2 0:03:38 left ~0:00:00 hotend 199/200 bed 60/60
job done: 58 lines of 58, 0:03:38 elapsed (0:00:00 paused); machine configured
```

A heated example: `configs/printers/heat.gcode` sets targets, homes while
heating, waits, moves and cools down; `exec --file ... --stats` ends with
how well each heater held its target.

Progress counts executed lines, not read ones. On a terminal one live line
and the keys `p` pause, `r` resume, `c` cancel; otherwise a line every 10 s
of machine time. A virtual-time run is too fast for keys: add `--pace 1`.

* **Pause**: no further line is read, queued motion runs out (up to about
  3 s), heaters keep their targets. No park, retract or Z lift.
* **Cancel**: motion stops along the path, heaters and fans off, motors
  stay enabled and homed.
* **End states**: done; cancelled; failed on a G-code error or refusal
  (machine still ready) or a fault (machine faulted, heaters off).
* `M104`, `M140`, `M106`, `M107` take effect at their point in the print;
  `M109` and `M190` wait. `G28` cannot be interrupted by pause or cancel.
* **Excluding an object**: in a file whose slicer labelled its objects,
  `kiseki-cli exclude NAME` (with `objects` to list them) or
  `EXCLUDE_OBJECT NAME=<name>` (a file or macro line here; the daemon
  console during a print, [page 9](06-running-kiseki.md#the-console-during-a-print))
  skips that object for the rest of the print. The job's output names the
  excluded objects at the end. Details:
  [page 7](08-supported-gcode.md#object-labels-and-excluding-an-object).

## Homing

`G28` homes each axis against its endstop: fast approach, retract, slow
second approach, retract. Unhomed axes refuse moves. Switches, sensorless
(stall) and the eddy probe are simulated; `--sim-start` sets where the
toolhead really is.

Sensorless (stall) homing is one approach and the retract, both at the
homing `current=` when the config sets one (the axis's motors are briefly
released and re-energised before and after, to change their driver
settings); the run current is restored afterwards, also when the homing
fails or is cancelled.

Z homing by eddy probe starts from any height: Z moves down in one
continuous move until the probe reads about 4 mm, then in checked 1 mm
steps, and faults if the reading does not show the bed coming closer. A
probe that never sees the bed (no metal, unplugged coil) is not stopped by
distance before the end of Z travel: check `kiseki-cli eddy status` on a
new setup. Without `xy-position` the coil must be over the bed: right after
X/Y homing it usually is not, so `G28` refuses Z there and names a `G1`
that fixes it. The probe needs a calibration first
([page 9](06-running-kiseki.md#calibrating-the-eddy-probe)); on the simulator it
has one from its model.

## Z tilt and bed mesh

```sh
kiseki-printer --config configs/printers/trident-manta-ebb36.kdl --sim --sim-start 150,150,10 \
    --sim-bed-tilt 0.2,0.001,-0.0005 exec M17 G28 Z_TILT_ADJUST
```

```text
z-tilt: probe pass 0: X30.0 Y30.0 z=0.0475, X150.0 Y295.0 z=0.0625, X270.0 Y30.0 z=-0.1900 -> spread 0.2525 mm
z-tilt: round 1 corrections: z-front-left +0.1025 mm, z-rear +0.1025 mm, z-front-right -0.2050 mm
z-tilt: done after 1 round(s), spread 0.0000 mm; ...; Z homed again
```

`BED_MESH_CALIBRATE` (or `G29`) probes the `bed-mesh` grid and applies it
to later moves; `BED_MESH_CLEAR` drops it. A switch probe touches at each
point; an eddy probe takes static readings. Compensation fades out between
`fade-start` and `fade-end`.

To probe only where the print goes, put `BED_MESH_CALIBRATE ADAPTIVE=1`
in the slicer's start G-code after `G28`. Before the first line runs, the
job reads the whole file and takes the box around every move that
extrudes (arcs included, by their real path); the mesh then covers that
box at the spacing of the config's grid, at least 2 x 2 points one
spacing apart. Purge lines, skirts and brims extrude, so they count:
a purge line along the front edge stretches the box to it.
`ADAPTIVE_MARGIN=5` grows the box by 5 mm on every side. The command says
what it measures:

```text
bed-mesh: print area X200.0..240.0 Y140.0..195.0 (the file's extruding moves, margin 0 mm)
bed-mesh: measuring X185.0..255.0 Y117.5..217.5, 2 x 3 points (configured 5 x 5 over X10..290 Y40..240)
```

Outside the measured box, moves get the values at its edge. With no print
area to use (typed on the console, a file without extruding moves, a
macro job) it measures the whole region and says why; it never stops the
print. `BED_MESH_CALIBRATE MESH_MIN=120,80 MESH_MAX=180,120` measures a
rectangle you choose. Moves inside macros that the file calls (a purge
line in a start macro) are not part of the print area, and slicer object
labels are not read. The read-ahead follows the modes the file sets
itself (G90/G91, M82/M83, G92, G28), not those a called macro sets: put
M82/M83 and G90/G91 in the slicer's start G-code, not only in the macro.
A `G92 X`/`G92 Y` right after `G28` makes the area unknown, and the whole
region is measured (the note says so). The grid named in `measuring ...` is
the grid probed: with a switch probe that cannot reach the homing point it
is grown toward that point.

## Telemetry and the monitor

`--telemetry` opens a tap of live statistics (Unix socket in the runtime
directory, or `=PATH`, or `=ADDR:PORT`; unauthenticated, keep it on
loopback). Nothing is sampled without it. `kiseki-monitor` reads it:

```sh
kiseki-printer --config configs/printers/trident-manta-ebb36.kdl --sim --pace 1 --telemetry \
    run configs/printers/test-print.gcode
kiseki-monitor                # in a second terminal
```

| invocation | does |
|---|---|
| `kiseki-monitor` | terminal UI on the default socket |
| `kiseki-monitor --plain` | one line per second |
| `kiseki-monitor --record run.jsonl.gz` | also record |
| `kiseki-monitor --replay run.jsonl.gz --speed 4` | replay a recording |
| `kiseki-monitor --web 127.0.0.1:8765` | serve the web monitor (build `web/` first: `(cd web && npm ci && npm run build)`) |
| `kiseki-monitor PATH` or `HOST:PORT` | another socket, or TCP |

A recording to try it with:
`kiseki-monitor --replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 20 --plain`.
Reference: [`docs/monitor.md`](../monitor.md).

## Not yet

* Pause does not park, retract or lift; no resume after a fault or power loss.
* No rapid eddy scan for the mesh; no probe temperature compensation.
* No calibration tool for input shaping. Pressure advance: the
  `PA_TOWER` macro ([Macros](09-macros.md)).
* No filament change or multiple tools. Excluding an object: the web
  Objects panel, `kiseki-cli exclude`, the API and the G-code line.
* A heater other than `hotend` and `bed` has no G-code to set it yet.
