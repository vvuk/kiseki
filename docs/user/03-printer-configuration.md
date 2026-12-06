# 5. Printer configuration

A printer is one KDL file. It names the devices, says which board each one
is, and describes steppers, axes, heaters and the rest in terms of the
names printed on those boards. Full reference: [`docs/config.md`](../config.md);
board files: [`docs/board-definition.md`](../board-definition.md).

## Checking a config

```sh
kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl check
```

```text
printer configs/printers/ender3-skr-mini-test-fixture.kdl: Cartesian kinematics, max velocity 200 mm/s, max accel 2000 mm/s^2
  device main: board btt-skr-mini-e3-v3.0 (hash fbf2727d8f331277), link usb (USB device `replace-with-your-id`), host-loss timeout 5 s, image build hash 3dc94b92948939e1
    board file: configs/printers/../boards/btt-skr-mini-e3-v3.0.board.kdl
  stepper stepper-x (x): main:X (motor 0), 80.000 usteps/mm, TMC2209 0.58 A
  axis X: 0..235 mm, max 200 mm/s, 2000 mm/s^2, endstop main:X-STOP (input 0) trigger high pull none (board default), homes Min at 0 (50 mm/s then 5 mm/s, retract 5 mm)
  heater hotend: main:HE0 (heater 1), sensor main:TH0 (ADC 0) ntc-100k-3950 on 4700 Ω pull-up, 0..275 °C, bang-bang ±2 °C, 0.41 °C/code at max-temp
  ...
```

It loads the file, validates it against the board files and opens no
device. Exit 0 when it loads, 1 with errors. The Ender 3 example warns
before the summary that its sensor model is beta-only; that is expected.

A board is named by its bare id (`board="btt-skr-mini-e3-v3.0"`). It is
looked for in each `--board-dir DIR` (in order), then the config's own
directory, then `boards/` and `../boards/` beside it (so the examples in
`configs/printers/` find `configs/boards/`). A config kept elsewhere needs
`--board-dir <repo>/configs/boards`. `include "file"` is resolved beside
the including file, then in each `--include-dir DIR`.

## The examples

| file | machine |
|---|---|
| `configs/printers/ender3-skr-mini-test-fixture.kdl` | simulator test fixture and example (not a real printer): Ender 3 style, SKR Mini E3 V3.0, eddy probe on the SKR's EXP1 homes Z |
| `configs/printers/ender3-skr-mini-eddy.kdl` | the real Ender 3: SKR Mini E3 V3.0 plus a BTT Eddy USB as a second device, Z homed by it, both heaters (bang-bang, first-run limits), FAN0 bound to the hotend |
| `configs/printers/trident-manta-ebb36.kdl` | the real Voron Trident (toolhead 0 of its two): Manta M8P V2.0 (H723) on USB, three Z motors, EBB36 toolhead on CAN with the Z probe, bed on HE0 through an SSR, sensorless X/Y. Its `main` image builds and has never run |
| `configs/sim/trident-manta-extras.kdl` | the Trident config plus simulator-only fans, sensors and a case light (test fixture) |
| `configs/sim/corexy-4z-ebb36.kdl` | CoreXY, four Z motors, simulator-only mainboard, EBB36 toolhead |
| `configs/sim/sovol-zero-sim.kdl` | simulator-only fast CoreXY (1200 mm/s) for host-speed measurements |

Values to check on the real machine are marked `VERIFY` in the files.

## A worked example

`configs/printers/ender3-skr-mini-test-fixture.kdl`, shortened. Units are mm, mm/s,
mm/s² and amperes unless a name says otherwise.

### Devices and links

```kdl
format-version 1

device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="replace-with-your-id"
    jumper "X-DIAG" off
}
```

`device` names a device (`main`) and its board; everything else refers to
board resources as `main:<name>`.

| link | meaning |
|---|---|
| `link "usb" id="<device id>"` | USB, found by device id (`kiseki-device devices` lists it) |
| `link "usb" path="/dev/serial/by-id/..."` | a serial port by path |
| `link "can" interface="can0" id="<device id>"` | CAN, found by discovery; Linux only (SocketCAN, always built in) |
| `link "usb" sim=#true` | a simulated device |

The `id=` is also baked into the firmware built for this device
([page 2](04-building-firmware.md)). After renaming a board add
`previous-id="<old id>"`: the host then reports that a board answering to
the old id needs the new firmware, instead of "not found".

Identical boards can share one image with a chip-suffixed id:
`link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"`. The
image carries the prefix (`trident-ebb36`, at most 15 characters) and each
board appends `-` and the first four hex digits of its Katapult CAN UUID
(here `1c5d71fffcd7`); the config names the full id, which must end in `-`
and four lowercase hex digits. Details and how to learn a board's suffix:
[page 3](05-flashing.md#identical-boards-with-one-image-toolchangers),
`docs/config.md` "Chip-suffixed ids".

`jumper` states a jumper the board file declares (here: the endstop inputs
share pins with the drivers' stall outputs).

Other device settings: `host-loss-timeout` (seconds or `"off"`, default 5;
`"off"` holds the drivers only until the next host connects),
`heat-without-watchdog #true`, `merge-tolerance`,
`max-clock-uncertainty-us` (default 350: homing and moves are refused with
"try again" while the host's model of this board's clock is less certain),
`bootloader`, `flash-kib`, and `firmware { }` with the image's options
([page 2](04-building-firmware.md)).

### Kinematics and steppers

```kdl
kinematics "cartesian" {
    max-velocity 200
    max-accel 2000
    x "stepper-x"
    y "stepper-y"
    z "stepper-z"
    e "extruder"
}

stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    microsteps 16
    run-current 0.58
    max-current 0.8
    invert-direction #false
}
```

`kinematics` maps roles to steppers: cartesian `x`, `y`, `z`; CoreXY `a`,
`b`, `z` (`a = x + y`, `b = x - y`); `e` the extruder. A role can take
several steppers (`z "z-left" "z-right"`); every stepper is mapped exactly
once. `rotation-distance` is mm of travel per motor turn. `run-current` is
the TMC2209's RMS current, bounded by `max-current`. A socket board also
names the module: `driver "tmc2209" sense-ohm=0.11`.

### The extruder

```kdl
extruder {
    max-velocity 50
    max-accel 3000
    max-extrude-only-velocity 40
    instantaneous-velocity 1
    filament-diameter 1.75
    nozzle-diameter 0.4
    pressure-advance 0.04               // seconds; 0 or absent = off
    pressure-advance-smooth-time 0.04
    retraction {                        // firmware retraction: G10 / G11
        length 0.8                      // mm, required
        speed 35                        // mm/s, required
        // unretract-speed 35           // mm/s, default: speed
        // unretract-extra-length 0     // mm, default 0
        // z-hop 0.4                    // mm, default 0 (no hop)
    }
}
```

Extrusion is refused below the hotend's `min-extrude-temp` (170 °C by
default); `allow-cold-extrusion #true` turns that off for an unloaded
extruder. Pressure advance moves the extruder ahead by `pressure-advance`
times the filament speed (typical 0.02 to 0.08 direct drive, 0.3 to 1
bowden); while it is on, moves run a little below the extruder's limits to
leave room for it. Change it with `SET_PRESSURE_ADVANCE` or `M900`
([page 7](08-supported-gcode.md)).

`retraction` is what the slicer's firmware retraction (`G10`, `G11`) does:
pull back `length` mm at `speed`, then raise Z by `z-hop`; `G11` lowers Z
and pushes `length` plus `unretract-extra-length` back at
`unretract-speed`. Both speeds must be at most `max-extrude-only-velocity`.
`length` is up to 50 mm, `unretract-extra-length` and `z-hop` up to 10 mm.
Without the block `G10` and `G11` stop the job with an error: turn firmware
retraction off in the slicer, or add the block. `--unknown warn` and
`ignore=G10,G11` no longer skip them (they did before firmware retraction
was built). The values are fixed by the
config (no `M207`); details in [config.md](../config.md), "Firmware
retraction".

### Axes, endstops and homing

```kdl
axis "x" {
    position-min 0
    position-max 235
    endstop "main:X-STOP" trigger="high"
    homing {
        direction "min"
        speed 50
        second-speed 5
        retract 5
    }
    input-shaper "mzv" frequency=40 damping=0.1   // optional
}
```

| endstop | homes against |
|---|---|
| `endstop "main:X-STOP" trigger="high" [pull="up"]` | a switch on any free input (a board `input`, a header pin `main:EXP1.8`, a raw pin `main:@PC14`) |
| `endstop stall="stepper-x" threshold=80 [current=0.4]` | sensorless: the stepper's TMC2209 stall output; `current` (amps, optional) is the run current of every motor of the axis while homing |
| `endstop eddy-probe="eddy"` | the eddy probe |

`trigger` is the level that means triggered. **Check it before the first
homing** with `endstops` (`open` released, `TRIGGERED` pressed); a wrong
polarity drives the axis into its end. `homing` also takes
`second-approach #false` and, for Z, `xy-position`. With an eddy probe and
no `xy-position`, Z homes where the toolhead is (the coil must be over the
bed); a bed mesh needs `xy-position`.

Sensorless homing: the stall `threshold` depends on the motor current, so
tune it at the current you home with. `STALLGUARD_TUNE AXIS=X` helps: with
the carriage away from the ends, it moves the axis (`DISTANCE=` signed
mm; on a homed axis the default is half its length, away from the homing
end; an unhomed axis needs `DISTANCE`) at the homing speed
and current, reads the driver's StallGuard value during the move, and
prints the lowest, highest and mean reading with a suggested `threshold`
(a quarter of the lowest reading). Then home a few times at that value and
adjust. The axis is unhomed afterwards. On an unhomed axis Kiseki does
not know where the carriage is: only the configured `threshold` stops
the move at an end. If DIAG fires running free and you lower the
threshold to get readings, the move can run into the end and the motor
grinds there; readings taken then are not valid, and the helper cannot
tell. So on an unhomed axis the helper refuses to move without
`DISTANCE`: position the carriage by hand and pass a short signed
`DISTANCE` well inside the free travel. It works for soldered drivers
and for driver modules on socket lines (Octopus, Manta) alike; on CoreXY
`AXIS=X` and `AXIS=Y` each read their own `stall=` stepper while both
belt motors turn. It needs every motor of the axis on the same board as
the DIAG input. `current=` lowers the current of all
the axis's motors (both belt motors on CoreXY) for the homing, which also
softens the knock at the end. It must not be above the motors'
`run-current` and is not accepted on Z (the Z motors would be switched off
briefly for the change, and the bed or gantry could drop). For the same
reason sensorless homing on Z needs its stepper in
`driver-mode "stealthchop"`: a SpreadCycle stepper is switched off briefly
to switch it to StealthChop for the homing. Every exit of
the homing (done, failed, cancelled) restores `run-current`. If the restore fails the machine
faults, and after `recover` it needs a `reload` (the drivers are set up
again) before the motors can be enabled.

`input-shaper` (X and Y): `zv`, `mzv` (a good default) or `zvd`, at the
axis's resonance `frequency` in Hz; `damping` defaults to 0.1. Find the
frequency with the ringing tower (`print --run RINGING_TOWER`, then
`RINGING_RESULT`, which prints this line: [09-macros.md](09-macros.md)
"Ringing tower"; not yet printed on hardware). Homing and
probing are never shaped. Change it with `SET_INPUT_SHAPER` (a change
made inside a print job, a macro run as the job (`print --run`) included,
ends with the job).

### Probe, heaters, fans

```kdl
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {
    speed-khz 400            // default; 100 for a coil board without pull-ups
    internal-pull-ups #false // default; #true turns on the MCU's weak pull-ups
}

eddy-probe "eddy" bus="probe" {
    chip "ldc1612" address=0x2a channel=0
    reference-clock "external" hz=12_000_000
    drive-current 15
    sample-rate 250
    offset x=0 y=0
    home-trigger-height 2
    calibrate { height 5; step 0.1; speed 2; }
}

heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "ntc-100k-3950"
    max-temp 275
    max-target 260
    min-extrude-temp 170
    control "bang-bang" { hysteresis 2; }
}
fan "part" output="main:FAN0"
fan "hotend-fan" output="main:FAN1" {
    heater "hotend"
    on-above 50
}
```

* The probe's I2C pins must be the ones the firmware was built with; the
  device refuses another bus. Bus clock and pull-ups are applied by the
  device at run time and need no new firmware.
* `max-temp` is where the device shuts the heater down; `max-target`, the
  highest target accepted, must be below it.
* `sensor-type`: a built-in part name, or `"beta"`, `"steinhart-hart"` or
  `"points"` with parameters (a beta-only model warns).
* `control` is `"bang-bang"` or `"model"`; the model's parameters come from
  `kiseki-cli heater calibrate` ([page 9](06-running-kiseki.md)).
* The G-code layer's tool heater is the one named `hotend`, the bed `bed`,
  the part fan `part`.

Other outputs and sensors:

| node | what |
|---|---|
| `fan "f" output=... { heater "hotend"; on-above 50 }` | on while the heater is above 50 °C; the device enforces it on its own |
| `fan "f" output=... { with-motors { duty 1.0; idle-duty 0; off-delay 30 } }` | on while the stepper drivers hold (optional `steppers "..."`); not settable by M106 |
| `temperature-sensor "bay" sensor="main:T2" { sensor-type "..." }` | a thermistor with no heater |
| `fan "f" output=... { cool "bay" { target 45; min-temp 35; min-duty 0.3 } }` | keeps a sensor below a target (off below `min-temp`, full at `target`); never faults for not cooling unless `max-temp` is given |
| `led "case" output="main:FAN3" { default 0 }` | a single-colour LED on a PWM output; `SET_LED BRIGHTNESS=` |
| `neopixel "strip" output="main:Neopixel1" { count 10; color-order "GRB"; max-brightness 0.5; default 0 0 0.2 }` | WS2812B/SK6812 chain (`GRB`, `RGB`, `GRBW`, `RGBW`; up to 85 RGB or 64 RGBW); `SET_LED RED= GREEN= BLUE=`. SKR Mini by default, EBB36 when the config puts one on it, not on the H723 |

Fans and LEDs are roles placed on a board's PWM outputs (`pwm-output` in the
board file) and together use at most four per device. A PWM output whose
board-file entry names a timer channel runs on hardware PWM
(SKR Mini FAN0 to FAN2, Octopus H723 FAN0 to FAN3); others on 100 Hz
software PWM. Heaters are always software PWM.

### Z tilt, probing and bed mesh

```kdl
probing { speed 100; lift 2.5; samples 2; sample-tolerance 0.01; }
bed-mesh { min 20 20; max 215 215; count 5 5; max-range 1; fade-start 1; fade-end 10; }
```

`probing` holds what every probing procedure shares; `bed-mesh` the grid
and fade. `z-tilt` (see `trident-manta-ebb36.kdl`) lists each Z motor's
pivot and the probe points.

### Live G-code offset

```kdl
gcode-offset { max-change 0.5; }
```

The largest change one `SET_GCODE_OFFSET` (or `kiseki-cli offset`) may
make to one axis, mm. Without the node: 0.5 mm.

### Exclude object

```kdl
exclude-object { retraction-correction #true; }
```

Without the node, or with `#true`, a print that skips an object
(`EXCLUDE_OBJECT`) replays the file's retraction around the skipped part,
so the filament ends retracted or not as the file expects. `#false` turns
that replay off: whatever the file's retraction moves *inside the skipped
object's markers* pulled back or pushed forward is not done. A retraction
or deretraction after the object's end marker (before the next line that
moves X or Y) is not part of the object and still runs. The positions, the file's own E counting and
the firmware retraction (`G10`/`G11`) state are still followed. Turning it
off is a risk, not a tuning: a missing deretraction under-extrudes the
start of the next object, a missing retraction oozes on the travel, and a
mismatch repeated every layer can creep the filament back (or push it
forward) until the print fails. With OrcaSlicer output, skipping a whole
object changes nothing either way (its retraction pairs are balanced); the
setting matters mostly when an object is skipped part way through, after
its deretraction, so that the retraction it would have ended with is
dropped. Leave it on unless the replay itself
misbehaves with your slicer's output. Details:
[page 7](08-supported-gcode.md#object-labels-and-excluding-an-object).

## A second device: the BTT Eddy USB

The Eddy USB is an RP2040 board with an LDC1612 and a coil thermistor, on
its own USB cable. It runs Kiseki as a probe-only device (no motors), and
Z homes through it with the host relaying the stop to the mainboard. From
`configs/printers/ender3-skr-mini-eddy.kdl`:

```kdl
device "eddy" board="btt-eddy-usb" {
    link "usb" id="eddy"
    max-clock-uncertainty-us 350
}

axis "z" {
    endstop eddy-probe="probe"
    homing { direction "min"; speed 5; retract 2; xy-position 117.5 117.5; }
    ...
}

eddy-probe "probe" from="eddy:LDC" {
    fin-divider 2           // coil near 3.1 MHz, above f_REF / 4 at divider 1
    fref-divider 1          // f_REF 12 MHz
    drive-current 15
    offset x=-40 y=-10
    home-trigger-height 2
    calibration-xy 117.5 117.5
    calibrate { height 5; step 0.1; speed 2; }
}

temperature-sensor "coil" sensor="eddy:TH0" { sensor-type "ntc-100k-3950"; }
```

The two dividers matter: with the board's 12 MHz clock and a coil near
3.1 MHz, `fin-divider 1` is outside the chip's limit and the loader does
not warn ([`docs/eddy-probe.md`](../eddy-probe.md), "Dividers with a 12 MHz
CLKIN"). The example file also sets `sample-rate`, `deglitch "10mhz"` and
`far-flags "amplitude-high"`: copy those from it.

The board file declares the probe (`eddy-probe "LDC"`, chip, 12 MHz
reference clock) and its bus (`LDC-I2C`, 400 kHz, external pull-ups).
`from="eddy:LDC"` takes them; any child you write replaces the board's.
To change the bus clock or pull-ups, override the bus:
`i2c-bus "ldc" from="eddy:LDC-I2C" { speed-khz 100; internal-pull-ups #true; }`.
`from=` cannot be combined with `bus=`.

Build and flash its firmware with `--device eddy`
([page 2](04-building-firmware.md), [page 3](05-flashing.md#rp2040-rom-bootloader-btt-eddy-usb)).
Calibrate it as any eddy probe ([page 9](06-running-kiseki.md#calibrating-the-eddy-probe)).

## Layering

A config may start with `include "common.kdl"` lines and then `remove` or
replace nodes, so a variant is a small file over a shared one
(for example a `common.kdl` shared by two printers). Details: `docs/config.md`.

## Validation errors

Unknown nodes and properties are errors. Every message has file, line and
column and, where it can, a suggestion:

```text
bad.kdl:43:5: error: unknown node `rotation-distanc` in `stepper`
  help: did you mean `rotation-distance`? `stepper` children are: rotation-distance, full-steps-per-rotation, ...
bad.kdl:88:13: error: endstop `main:HE0`: `HE0` is a heater, not an input
  help: usable inputs on board `btt-skr-mini-e3-v3.0`: X-STOP, Y-STOP, Z-STOP, ...
bad.kdl:195:1: error: heater `hotend`: max-target 290 must be strictly below max-temp 275
```

Warnings do not stop the load. Some checks happen only at bring-up: the
device id, the build hash, that every motor and input exists, that each
driver answers.

## Board files

`configs/boards/<id>.board.kdl` describes one board: MCU, flash, bootloader,
links, each stepper's pins and driver, heaters, fans, thermistors with
pull-ups, inputs, headers, jumpers, I2C buses, and board-level probes. The
id is the file name. `based-on` derives a variant. The same file serves the
firmware build and the host.

Boards: `btt-skr-mini-e3-v3.0`, `btt-ebb36-v1.2`, `btt-eddy-usb`,
`btt-octopus-v1.1` with `-h723`, `-f407`, `-f429`, `-f446` (the F4 variants
have no firmware). Simulator-only boards are in `configs/sim/`.
