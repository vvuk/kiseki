# 6. Running a print on the simulator

> **Hardware status:** simulator only. Every command on this page was run
> with `--sim` while writing it. **Almost none of this has run on a real
> printer:** X and Y have been homed and a 40 mm XY square run from G-code
> on the SKR in an Ender 3 (`configs/printers/ender3-hwtest.kdl`); no Z or
> probe homing, no heated print, no job. The same commands without `--sim`
> would drive real devices; do not do that on the strength of this page (see
> [Safety and limits](08-safety-and-limits.md)).

With `--config FILE --sim`, `kiseki-cli` simulates every device of a printer
config and drives the whole machine: bring-up, homing, motion, heating. The
simulated devices run the same device logic as the firmware.

## The three commands

```sh
kiseki-cli --config FILE --sim machine "COMMANDS"   # bring up, run commands separated by ;
kiseki-cli --config FILE --sim gcode FILE.gcode     # bring up, enable, run a G-code file, print statistics
kiseki-cli --config FILE --sim print FILE.gcode     # run the file as a print job with progress and control
```

Scripted simulator runs use **virtual time**: they run as fast as the
processor allows and report machine time, wall time and the speed-up. With
`--realtime`, or with the interactive `machine` prompt (no command string),
the simulation runs in real time. `--pace N` holds a virtual-time run to N
times real time.

Other simulator options: `--sim-start X,Y,Z` (where the simulated toolhead
is before homing), `--seed N` (link jitter), `--sim-bed-tilt C,BX,BY` and
`--sim-bed-surface BOWL,TWIST,BUMPS` (an uneven simulated bed), `--pty`
(devices behind ptys instead of in memory).

## A G-code file

```sh
kiseki-cli --config configs/printers/ender3-skr-mini.kdl --sim --sim-start 20,20,3 gcode configs/printers/square.gcode
```

```text
sim: virtual time
sim: device `main` in memory
machine configured (motors released)
X:170.0000 Y:160.0000 Z:8.0000 E:0.0000
15 lines; machine time 14.431 s, wall 0.517 s (27.9x); X:170.0000 Y:160.0000 Z:8.0000 E:0.0000 (ready (motors enabled)); virtual time
motion: 9 moves (9 queued), 1 dwells, 1 runs, 1 full stops inside runs; 689.6 mm planned over 7.975 s; junction speed mean 2.5 mm/s, max 5.0 mm/s; 0 unknown commands skipped
  device main: least queued motion 150.0 ms, 0.000 s below the 100 ms guarantee
  device main: 76 segments (5/s), 977 B (68 B/s), 194 classic CAN frames (13/s, plus one ack frame per segment back)
```

The statistics after the run:

| line | meaning |
|---|---|
| `moves`, `runs`, `full stops inside runs` | moves executed; a *run* is one continuous stretch of motion from rest to rest |
| `junction speed` | the speeds carried through corners by lookahead |
| `least queued motion` | the smallest amount of motion a device held in its queue; it should stay above the 100 ms guarantee |
| `segments`, `B`, `CAN frames` | what was sent to the device and at what rate |

Options for `gcode`: `--unknown harmless|error|warn|ignore=...` (what to do
with unsupported commands, see [Supported G-code](07-supported-gcode.md)),
`--stop-at-corners` (lookahead off, for comparison), `--merge-tolerance U`.

The two-device example works the same way:

```sh
kiseki-cli --config configs/sim/corexy-4z-ebb36.kdl --sim --sim-start 150,150,10 gcode configs/printers/square.gcode
```

For the large generated test print (23 000 lines) use a release build:

```sh
cargo run --release -p kiseki-cli -- --config configs/printers/ender3-skr-mini.kdl --sim gcode configs/printers/test-print.gcode
```

## Heated prints

Heaters and fans are simulated too. `configs/printers/heat.gcode` does what a slicer
start sequence does: set targets, home while heating, wait, move, cool down.

```sh
kiseki-cli --config configs/printers/ender3-skr-mini.kdl --sim gcode configs/printers/heat.gcode
```

```text
T:203.9 /205.0 B:60.7 /60.0
T:204.1 /0.0 B:60.4 /0.0
19 lines; machine time 200.014 s, wall 5.850 s (34.2x); ...
  heater hotend: held 205.0 °C within -2.7/-0.9 °C over 31 readings; now 204.1 °C, target 0.0 °C
  heater bed: held 60.0 °C within -1.0/+1.7 °C over 178 readings; now 60.4 °C, target 0.0 °C
```

`M104`, `M140`, `M106` and `M107` are queued with the motion and take effect
at their point in the print, not when the line is read. `M109` and `M190`
wait.

## A print job

`print` runs the file as a job, with a progress line, pause, resume and
cancel.

```sh
kiseki-cli --config configs/printers/ender3-skr-mini.kdl --sim print configs/printers/small-print.gcode
```

```text
printing   0.0% line 0/58 0:00:00 hotend 22/0 bed 22/0
printing  29.0% line 9/58 0:00:10 left ~0:00:24 hotend 42/200 bed 23/60 (heating bed)
...
printing  29.7% line 10/58 Z4.00 0:03:13 left ~0:07:37 hotend 199/200 bed 61/60
printing  53.1% line 26/58 layer 1 Z0.20 0:03:23 left ~0:02:59 hotend 199/200 bed 60/60 q 3.20s buf 248ms
printing  70.5% line 40/58 layer 2 Z0.40 0:03:33 left ~0:01:29 hotend 198/200 bed 60/60
done 100.0% line 58/58 layer 2 0:03:37 left ~0:00:00 hotend 199/0 bed 59/0
job done: 58 lines of 58, 0:03:37 elapsed (0:00:00 paused); machine configured (motors released)
```

Progress counts what has **executed**, not what has been read; the two
differ by the motion queued ahead. `q` is motion queued ahead of the
devices, `buf` what the device holds.

### Pause, resume, cancel

On a terminal the keys are:

| key | action |
|---|---|
| `p` | pause: no further line is read; motion already queued runs to its end at rest (up to about 3 s); heaters keep their targets. There is no park move, retract or Z lift |
| `r` | resume from the next line |
| `c` | cancel: motion stops along the path, heaters and fans go off, motors stay enabled and homed |
| Ctrl-C | cancel, as `c`. A second Ctrl-C halts at once through the fault path |

A virtual-time run finishes too fast to press keys; add `--pace 1` (or
`--realtime`) to watch and control it.

```text
signal: cancelling the job (again to halt at once)
cancelled  29.0% line 9/58 0:01:58 left ~0:04:51 hotend 198/0 bed 51/0
job cancelled: 9 lines of 58, 0:01:58 elapsed (0:00:00 paused); machine ready (motors enabled)
```

Exit codes: 0 done, 1 failed, 2 cancelled, 130 cancelled by Ctrl-C.

End states: **done** (motion finished, heaters and free fans off);
**cancelled** (as above); **failed** on a G-code error or refusal (motion
stopped, heaters off, machine still ready) or on a machine fault (machine
stays faulted, heaters off, devices halted).

Homing (`G28`) cannot be interrupted by pause or cancel until it returns.

## The machine prompt

`machine` takes commands separated by `;`, or reads them line by line when
none are given. The machine is enabled before the first command that needs
it.

```sh
kiseki-cli --config configs/printers/ender3-skr-mini.kdl --sim --sim-start 20,20,3 \
    machine "status; home x y; move X100 Y100 F6000; M400; position"
```

| command | does |
|---|---|
| `status` | machine state, homed axes, position, each device's clock |
| `endstops` | level and triggered state of every endstop |
| `home [x] [y] [z]` | home the named axes (all when none) |
| `move X.. Y.. Z.. [F..]` | an absolute move, F in mm/min |
| `position` | logical position and every stepper's microstep position |
| `enable`, `disable` | energise or release the motors |
| `temps` | every heater's reading, target and duty; every fan |
| `heat <heater> <°C>`, `wait <heater>`, `fan <fan> <0..1>` | set a target, wait for it, set a fan |
| `calibrate <heater> <°C> [fan]` | record a heat-up and fit the model controller's parameters |
| `eddy-probe`, `eddy-probe-calibrate start\|accept\|abort\|reset-jog`, `zjog <mm>` | eddy probe (below) |
| `z-tilt`, `probe-at <x> <y>` | Z tilt (below) |
| `mesh calibrate\|clear\|show` | bed mesh (below) |
| `recover` | after a fault: clear it and return to a usable state |
| `sleep <s>`, `shutdown`, `quit` | |
| any supported G-code line | `G1 X10 F3000`, `G28`, `M114`, ... |

```text
machine configured (motors released)
state: configured (motors released)
homed: none
device main (btt-skr-mini-e3-v3.0): clock +563.0 ppm, uncertainty 113.6 us, 24 samples
homed X: reference shift +0.0000 mm, uncertainty 0.0000 um, overshoot 0.0000 mm, stop latency 0.00 ms
homed Y: reference shift +0.0000 mm, uncertainty 0.0000 um, overshoot 0.0000 mm, stop latency 0.00 ms
X:5.0000 Y:5.0000 Z:? E:0.0000 (not homed: Z)
endstop X (main:X-STOP, MCU pull none (board default), board pull up): low -> open
```

A homing report gives the reference shift (how far the believed position
was from the truth), the uncertainty of the reference from clock
synchronisation, the overshoot past the trigger and the stop latency. On a
one-device printer the trigger is local and the uncertainty is zero.

## Homing

`home` (or `G28`) homes each axis against its endstop: a fast approach, a
retract, a slow second approach and a final retract. Unhomed axes refuse
moves. Three kinds of endstop are simulated: switches, sensorless (stall
detection) and the eddy probe. With `--sim-start` you choose where the
simulated toolhead really is, which homing then has to find.

Before the first homing on any real machine, `endstops` must show `open`
with each switch released and `TRIGGERED` with it pressed.

## Eddy probe calibration

The Ender 3 example homes Z with an eddy-current probe, which needs a
calibration that maps the probe's frequency to height. The procedure:

```sh
kiseki-cli --config configs/printers/ender3-skr-mini.kdl --sim --sim-start 30,30,6 machine \
  "home x y; eddy-probe-calibrate start; zjog -1; zjog -1; zjog -1; zjog -1; zjog -1; zjog -1; eddy-probe-calibrate accept; home z; probe"
```

1. `eddy-probe` shows the chip ids, the calibration state and a reading.
2. `eddy-probe-calibrate start` moves to the calibration position. Z is now
   unhomed.
3. `zjog -<mm>` (at most 5 mm per jog), then smaller steps, lowers the
   nozzle until a sheet of paper under it just drags. Each jog prints the
   reading. The total travel is bounded (`calibrate { max-descent }`).
4. `eddy-probe-calibrate accept` declares this position Z = 0, lifts, samples
   every 0.1 mm on the way down, fits the map and writes it.
5. `home z` then homes with the probe.

```text
zjog -1: 3046006.0 Hz (± 2.8 Hz, 25 samples, DATA 34069001), height 0.9993 mm
zjog -1: 3075851.7 Hz (± 3.0 Hz, 25 samples, DATA 34402819), height -0.0003 mm
eddy-probe calibration: this position is Z = 0; up to the top, then sampling every height on the way down to Z = 0
eddy-probe calibration: 51 points 0.000..5.000 mm, 3006226..3075851 Hz, fit RMS 0.0009 mm (largest 0.0026 mm); written to /tmp/kiseki-sim-ender3-skr-mini.eddy-probe.kdl
homed Z with the probe: 3028149.5 Hz (± 2.7 Hz, 25 samples, DATA 33869279), height 1.9816 mm; correction -0.0009 mm, overshoot 0.0127 mm, lifted first, stop latency 2.55 ms
```

On the simulator the probe uses a calibration from the simulator's own
model, and a calibration run writes to the temporary directory, never next
to the config. On a real machine the file is `<printer>.eddy-probe.kdl` next to
the config, and **`zjog` moves blind**: every step goes down by what you
type.

On a real printer `home z` works from any height (and, with no
`xy-position`, where the toolhead is, without moving X or Y): Z moves down in one
continuous move until the probe reads about 4 mm above the bed, then in
short checked steps, and faults if the reading does not show the bed
coming closer. A probe that never sees the bed (no metal under the coil,
an unplugged coil) is not stopped by distance before the end of the Z
travel: check `eddy-probe` on a new setup and watch the first homings. Without
`xy-position` the coil must be over the bed where the head is: right after
X/Y homing the head is at the home corner, where the coil is usually
outside the limits, so `home z` and a plain `home` (G28) are refused there
(nothing moves; the message names a `G1` move that fixes it). Move first,
then `home z`, or set `xy-position`. An unhomed Z is brought
to the bed by guarded `zjog` steps of a distance you type, inside
`eddy-probe-calibrate`. On a printer whose Z drops when the motors are
released (a belted Z), do every Z step in **one interactive session**
(`kiseki-cli --config FILE machine` with no commands: one command per
line), because the motors are released at the end of every `machine`
run, on `disable`, on end of input (Ctrl-D, an ended pipe, a closed
terminal, a dropped SSH session: no confirmation) and 5 s after the
program dies: support the carriage before you `quit`, and run the session
locally or inside `tmux`/`screen` (see `docs/eddy-probe.md`, "User
procedure"). The
first-run config for the Ender 3 is `configs/printers/ender3-eddy-hwtest.kdl`;
it does not load until its PLACEHOLDER values are measured and filled
in. None of
the probe path has run on hardware yet.

## Z tilt

For a bed on three or more Z motors (`z-tilt` in the config). The Trident
example, with a deliberately tilted simulated bed:

```sh
kiseki-cli --config configs/printers/trident-octopus-ebb36.kdl --sim --sim-start 150,150,10 \
    --sim-bed-tilt 0.2,0.001,-0.0005 machine "home; z-tilt"
```

```text
z-tilt: probe pass 0: X30.0 Y30.0 z=0.0475, X150.0 Y295.0 z=0.0625, X270.0 Y30.0 z=-0.1900 -> spread 0.2525 mm
z-tilt: round 1 corrections: z-front-left +0.1025 mm, z-rear +0.1025 mm, z-front-right -0.2050 mm
z-tilt: probe pass 1: X30.0 Y30.0 z=-0.0225, X150.0 Y295.0 z=-0.0225, X270.0 Y30.0 z=-0.0225 -> spread 0.0000 mm
z-tilt: done after 1 round(s), spread 0.0000 mm; total z-front-left +0.1025 mm, z-rear +0.1025 mm, z-front-right -0.2050 mm; Z homed again
```

The G-code form is `Z_TILT_ADJUST`. `probe-at <x> <y>` takes one probe
measurement at a point.

## Bed mesh

With `bed-mesh` in the config, `mesh calibrate` (G-code `BED_MESH_CALIBRATE`
or `G29`) probes the grid and applies the result to later moves; `mesh show`
prints it; `mesh clear` (`BED_MESH_CLEAR`) drops it.

```sh
kiseki-cli --config configs/printers/trident-octopus-ebb36.kdl --sim --sim-start 150,150,10 \
    machine "home; mesh calibrate"
```

```text
bed-mesh: point 1/25 X30.0 Y30.0: z=+0.0000 (samples spread 0.0000)
...
bed mesh 5 x 5 over X30..270 Y30..270: min -0.0025 max +0.0000 range 0.0025 mm, RMS from plane 0.0007 mm; zero at nozzle X150 Y150 (measured +0.0000 there); fade 1..10 mm
bed-mesh: applied
```

A switch probe measures by touching at each point; the eddy probe measures
by static readings without descending. Compensation fades out between
`fade-start` and `fade-end` above the bed.

## Telemetry and the monitor

`print` can open a telemetry tap, a stream of live statistics that the
separate `kiseki-monitor` tool reads.

```sh
# terminal 1: a simulated print held to real time, with the tap
kiseki-cli --config configs/printers/trident-octopus-ebb36.kdl --sim \
    print configs/printers/test-print.gcode --telemetry --pace 1
# terminal 2: the terminal UI
kiseki-monitor
```

| monitor invocation | does |
|---|---|
| `kiseki-monitor` | terminal UI on the default socket |
| `kiseki-monitor --plain` | one summary line per second, no UI |
| `kiseki-monitor --record run.jsonl.gz` | also record the stream |
| `kiseki-monitor --replay run.jsonl.gz --speed 4` | replay a recording |
| `kiseki-monitor --web 127.0.0.1:8765` | serve the web UI and a WebSocket feed |
| `kiseki-monitor PATH` or `HOST:PORT` | another socket, or TCP |

```text
t 210.0s ready (motors enabled) job printing 70.5% speed 120 mm/s seg 0/s queued [151ms 388ms] web clients 0
```

Bare `--telemetry` listens on a Unix socket in the runtime directory;
`--telemetry=PATH` and `--telemetry=ADDR:PORT` choose another. The stream is
unauthenticated: keep it on the loopback address. Without `--telemetry`
nothing is sampled.

A recorded stream ships with the repository for trying the monitor without a
print:

```sh
kiseki-monitor --replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 20 --plain
```

**Web UI.** Build it once, then let the monitor serve it:

```sh
(cd web && npm ci && npm run build)       # needs Node 22; not run while writing this
kiseki-monitor --web 127.0.0.1:8765       # open http://127.0.0.1:8765/
```

It shows the same data as charts with zoom into history. Reference:
[`docs/monitor.md`](../monitor.md).

## Not yet

* Pause does not park, retract or lift.
* No resume after a power loss or a fault; a faulted job is over.
* No rapid eddy scan for the mesh. No temperature compensation of the probe
  (by decision, not planned).
* Pressure advance and input shaping exist but have run on the simulator
  only, and there is no calibration tool for either yet (chapter 5).
* No object cancel, no filament change, no multiple tools.
