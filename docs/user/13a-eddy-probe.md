# 13a. Eddy probe

An *eddy-current probe* measures the distance to a metal bed with a coil,
without touching it. Kiseki uses it to home Z, to level the bed with the
Z motors and to measure a bed mesh. The nozzle never touches the bed
while it probes, so a hot or dirty nozzle does not disturb a reading.

Kiseki supports the LDC1612 sensor chip. A printer has at most one eddy
probe.

## What you need

* A metal bed, or a steel sheet on it. The probe sees only metal.
* One of these:
  * a probe on a board of its own with its own USB cable, the BTT Eddy
    USB;
  * a toolhead board with the sensor on it, such as the Sovol Zero's;
  * a coil board wired to two pins of an SKR Mini E3 or an EBB36.
* A Z axis that homes toward the bed.

## Setting it up

The probe is a node of its own, `eddy-probe`, and the Z axis names it as
its endstop. How you write the node depends on where the sensor is.

### The BTT Eddy USB

The Eddy USB is a second board with Kiseki firmware of its own. Its board
file already describes the sensor, so the config takes it from there with
`from=`. This is from `configs/printers/ender3-skr-mini-eddy.kdl`:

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

i2c-bus "ldc-i2c" from="eddy:LDC-I2C-BUS"

eddy-probe "probe" from="eddy:LDC" bus="ldc-i2c" {
    fin-divider 2
    fref-divider 1
    drive-current 15
    sample-rate 250
    deglitch "10mhz"
    offset x=-40 y=-10
    home-trigger-height 2
    calibration-xy 117.5 117.5
    far-flags "amplitude-high"
    calibrate { height 5; step 0.1; speed 2; }
}
```

Copy the chip settings from this example as they are: `fin-divider`,
`fref-divider`, `drive-current`, `sample-rate`, `deglitch` and
`far-flags`. With another `fin-divider` the sensor works outside its
limits, and the config check does not warn about it.

Then build and flash the board's firmware with `--device eddy`; see
[Building firmware](04-building-firmware.md) and
[RP2040 ROM bootloader](05-flashing.md#rp2040-rom-bootloader).

The Eddy USB also has a thermistor beside its coil. It reads about 11 °C
too high for a reason not yet known, so do not rely on it.

### The Cartographer V3

The Cartographer V3 is also a board with Kiseki firmware of its own, on USB
or on CAN. The firmware reads the coil, so the probe homes Z and measures
the bed. Its [accelerometer](13e-accelerometer.md#setting-it-up) can measure
resonances. The board's thermistor and its status light are not available.

> **Warning:** Kiseki's firmware replaces the one the probe came with, and
> Kiseki cannot supply that one. Read the board's row in
> [Hardware status](14e-hardware-status.md#boards) before you flash it, and
> keep a copy of the original firmware, or a
> [backup](05a-backing-up-firmware.md) of it.

The link is part of the image. Write `link "usb"` or `link "can"` in the
config for the way your probe is connected, and build again if you change
it. On CAN the bit rate must be that of your bus.

```kdl
device "carto" board="cartographer-v3" {
    link "usb" id="carto"       // or: link "can" id="carto" interface="can0"
}

i2c-bus "ldc-i2c" from="carto:LDC-I2C-BUS"

eddy-probe "probe" from="carto:LDC" bus="ldc-i2c" {
    fin-divider 2
    fref-divider 1
    drive-current 15
    sample-rate 250
    deglitch "10mhz"
    offset x=0 y=0              // the coil's centre from the nozzle, mm
    home-trigger-height 2
    calibration-xy 117.5 117.5
    far-flags "amplitude-high"
    calibrate { height 5; step 0.1; speed 2; }
}
```

The Z axis names the probe as its endstop, as for the Eddy USB. Set
`offset` and `calibration-xy` for your printer. The board file gives the
sensor's clock, 24 MHz; a `reference-clock` with another frequency is
refused. The CAN termination resistor on the board is connected as
delivered, and a bus has two in all, one at each end.

Build the image with `--device carto`; see
[Building firmware](04-building-firmware.md). If the probe reports
"crystal re-check after init failed", its clock is wrong and it refuses to
measure. Switch it off and on. If the message stays, the board is faulty.

#### Putting the original firmware back

If the board still starts Katapult, restore your backup with
[`ks-fw restore`](05a-backing-up-firmware.md#restoring-a-backup).

If it does not, use the bootloader in the chip's ROM. Nothing you flash can
damage it. Connect the board by USB, also one that you use on CAN, and power
it up with the chip's BOOT0 pin held high. It appears as `0483:df11`, and
`dfu-util` writes the file:

```sh
dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D original.bin
```

This needs BOOT0 to be effective: the chip's option bytes can switch the pin
off (`BOOT_SEL` = 0), and the ROM then does not start this way.

The address is that of a file for the whole flash, with the bootloader in
it. A backup made by `ks-fw` holds only the firmware that lies behind
Katapult: write it to `0x08002000`, and Katapult to `0x08000000` if that is
damaged too.

### A coil wired to a board

When the sensor is on two pins of a board, the config describes both the
bus and the chip. This is from
`configs/printers/ender3-skr-mini-test-fixture.kdl`:

```kdl
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5" {
    speed-khz 400
}

eddy-probe "eddy" bus="probe" {
    chip "ldc1612" address=0x2a channel=0
    reference-clock "external" hz=12_000_000
    fin-divider 2
    fref-divider 1
    drive-current 15
    sample-rate 250
    deglitch "10mhz"
    offset x=0 y=0
    home-trigger-height 2
    far-flags "amplitude-high"
    calibrate { height 5; step 0.1; speed 2; }
}
```

`chip` gives the sensor's address and channel, and `reference-clock` the
frequency of the clock on the coil board. Take both from the coil
board's documentation.

The firmware opens only a bus that the config declares, so the `i2c-bus`
node is needed in both cases. To change the bus speed or its pull-up
resistors, write the change on that same node; see
[Buses](03e-devices-and-links.md#buses). Build and flash the board again
after you add the probe.

### The settings you will change

| setting | what it means |
|---|---|
| `offset x= y=` | The centre of the coil relative to the nozzle, in mm. Measure it. |
| `xy-position`, in the axis's `homing` | Where the coil goes before Z homes. Give a point over the bed. The bed mesh and Z tilt need it. |
| `home-trigger-height` | The height at which the probe stops Z while homing, 2 mm by default. |
| `calibration-xy` | Where the coil goes for the calibration. The default is `xy-position`. |
| `calibrate { height ... }` | The top of the calibrated range, 5 mm by default. The probe measures only inside this range. |
| `scan-height`, in [`probing`](03h-probes-and-bed-levelling.md#probing) | The height at which the bed mesh and Z tilt read, 3 mm by default. |

The [config reference](../config.md#eddy-current-probe) lists every
setting with its limits.

## Calibrating the eddy probe

The calibration records what the probe reads at each height above the
bed. Do it once before the first Z homing, and again when you change a
chip setting, move the coil or replace the bed sheet.

Do it again after you first level a gantry or bed that hung crooked, by hand
or with [Z tilt](11-calibration.md#z-tilt) or the
[quad gantry level](11-calibration.md#quad-gantry-level). You touch the bed
with the nozzle, but the coil reads beside it, so a tilt between the two is
stored in the calibration. Once the tilt is gone, Z = 0 is wrong by that much
and can lie inside the bed. Calibrate and home Z again before you measure a
mesh or print.

Heat the bed to the temperature you print at. The probe has no
temperature compensation, so a probe calibrated cold reads differently
over a hot bed. Home Z at printing temperature too.

You need X and Y homed and a clean nozzle: you will lower it until it
just touches the bed. You mark Z = 0 by hand, and the printer does the
rest.

In the web interface, the **Eddy probe** tool of the **Calibrate** tab goes
through it, with buttons that lower Z in small steps
([Eddy probe](07-web-interface.md#eddy-probe)). In a terminal:

```sh
ks home x y            # turns the motors on first if they are released
ks eddy start          # moves the coil to the calibration X/Y; Z is not homed
ks force-move z=-5     # move down ...
ks force-move z=-0.6   # ... until the nozzle just touches the bed
ks eddy accept         # this position is Z = 0: measure and save
ks home z
```

> **Warning:** `force-move` moves blind. Each move goes exactly as far as
> you type, and nothing stops it at the bed. Use small steps near the bed.

After `eddy accept` the printer lifts Z to the top of the calibrated
range and reads the probe at every 0.1 mm on the way down. It then lifts the
nozzle off the bed to the height where homing Z ends, saves the calibration
and prints how well it fits:

```text
this position is Z = 0; up to the top, then sampling every height on the way down, and up off the bed again
51 points 0.000..5.000 mm, 3005098..3062101 Hz, fit RMS 0.0009 mm (largest 0.0025 mm); written to /home/me/.config/kiseki/printer.saved-data.kdl
```

The fit RMS should be a few thousandths of a millimetre. The result is
in the [saved data](03d-your-own-printers-file.md#saved-data), and you
have nothing to paste.

While the calibration is open, X and Y moves, homing and prints are
refused. `ks eddy abort` ends it without saving. Releasing the motors
ends it too, and so does the config's
[`idle-timeout`](03e-devices-and-links.md#releasing-an-idle-printer).

You can also calibrate from the **Calibrate** tab of the
[web interface](07-web-interface.md#the-calibrate-tab) or on the
[touchscreen](09-touchscreen-interface.md#calibration), with buttons for
the Z moves.

## Homing Z

Before the first homing, hold the nozzle a few millimetres above the bed
and run `ks eddy status`. It must show a height. If it says `far` there,
the probe does not see the bed, for example because the coil is unplugged,
and homing would not stop before the end of the travel.

`G28` then homes Z from any height. The coil moves to `xy-position`, Z
comes down until the probe sees the bed, and the last millimetres go in
small steps that are checked one by one.

Without an `xy-position`, `G28 Z` homes where the toolhead stands, and
is refused when the coil is not over the bed. A bare `G28` then homes X
and Y, fails at Z and leaves every axis unhomed. Home in three steps
instead: `G28 X Y`, a `G1` that puts the coil over the bed, then
`G28 Z`.

## Homing Z by tap

The probe's readings change with temperature, and they do not know how long
the nozzle is. A tap finds the bed with the nozzle itself: the nozzle
presses lightly on the bed, and the probe sees that the toolhead comes no
closer. Turn it on with a `tap` block in the probe's config:

```kdl
eddy-probe "probe" {
    tap
}
```

1. Clean the nozzle. Filament on its tip makes the bed read too high, and
   the printer cannot see that.
2. Let the nozzle cool to 150 °C or less. A tap with a hotter nozzle is
   refused, because it would mark the bed. The bed may be hot.
3. Home X and Y, then send `HOME_AXIS Z METHOD=tap`.

If Z is not homed, it homes with the probe first. Then the nozzle touches
the bed three times or more until three results agree within 0.02 mm. That
height is Z 0. The probe then reads the bed from three heights above that
place, and the bed heights it measures from then on are corrected by what it
finds. This removes most of the error of a probe that has warmed up since its
calibration. `G28` never taps: it always homes with the probe above the
bed, and replaces the tapped zero and the correction.

A tap that fails lifts the nozzle and leaves the axes homed as they were
before the command, with the old Z 0, bed mesh and correction. If Z was not
homed before, it is not homed afterwards. The reason, and how far down the
nozzle went, are also in `ks log`.

Watch the first tap on a printer, and be ready to press the emergency stop.
The nozzle goes at most about 0.25 mm (`max-press`) below where the probe reads
the bed. If the probe reads the bed 0.3 mm too low and does not notice the
touch, the nozzle presses 0.55 mm. Calibrate the probe before the first tap.
Before it touches anything the printer moves Z by 0.5 mm and checks that the
probe's reading follows.

> **Warning:** After an abort, an emergency stop or a fault during a tap the
> nozzle may still press on the bed. Recover, then home all axes: `G28` lifts
> the nozzle first. Homing X or Y alone (`G28 X`) does not, and neither does
> `G28` with `hop 0` in the `homing` block of axis `z`: raise Z with
> `FORCE_MOVE Z=2` first.

`max-nozzle-temperature` can be set up to 300 °C. A value near the printing
temperature switches this protection off: a hot nozzle marks the bed.

In the start G-code, level the bed first, because levelling homes Z with the
probe again. Then tap, then measure the bed mesh. The mesh takes its zero
from the tapped point. Levelling after the tap would undo both.

`ks eddy status` shows whether a correction is in force, and its values. The
Eddy probe tool of the web page, the terminal interface and the touchscreen
shows them too, and has buttons for the commands of this section.

To spare the build plate, let each run touch another place near the homing
spot:

```kdl
axis "z" {
    homing {
        random-distance 5
    }
}
```

### Measuring the bed by tap

`PROBE`, `BED_MESH_CALIBRATE`, `Z_TILT_ADJUST` and `QUAD_GANTRY_LEVEL` touch the
bed at every point when you add `METHOD=tap`. The heights are then those of the
nozzle, whatever the probe reads. The same rules hold: a clean nozzle, at
150 °C or less for the whole run.

Each point takes about 10 seconds, so a mesh of 25 points takes about 4
minutes. After `HOME_AXIS Z METHOD=tap` a mesh with `METHOD=scan` is much faster
and corrected for drift, so use a tapped mesh to check it.

The nozzle and the probe both have to reach every point, and the probe has to
be over the bed while the nozzle taps. A mesh region that suits the probe can
be too large for this. A point that the axis limits exclude is refused before
anything moves. If the probe hangs over the edge of the bed, the run stops at
that point; give a smaller region with `MESH_MIN` and `MESH_MAX`.

While a command taps, other commands wait until it ends. That includes a new
heater target, also one of 0. The emergency stop and an abort work at any time.

Levelling homes Z with the probe above the bed at its end, also with
`METHOD=tap`. To print from a tapped zero, tap again after it.

The settings are in [the config reference](../config.md#tap).

### The tap's sensitivity

`sensitivity` says how clearly the coil's signal must change before the printer
takes it for the bed. The default fits the Sovol Zero. For another coil,
measure it, with a clean, cold nozzle and all axes homed:

```
ks eddy sensitivity
ks eddy apply-sensitivity
```

The first command lowers the nozzle in small steps until it meets the bed, then
touches it five more times, each about `max-press` deep. The search for the bed
presses up to about 0.3 mm, and up to 0.85 mm on a very soft bed when the coil
reads it 0.6 mm too low, so calibrate the probe first. The command reports
the values that work and recommends one. The second command saves that value.
If no value works, it says so and nothing changes: clean the nozzle, or set
`arm-height` when the signal is disturbed above the bed.

### Saving the Z offset

If the first layer is too high or too low after homing by tap, change the
[live offset](14b-supported-gcode.md#the-live-g-code-offset) while it prints.
When the print has ended, make it permanent:

```
ks eddy apply-offset
```

This adds the offset to `adjust` in the saved data and sets the live offset to
0. The height of the next first layer stays the same. It is refused during a
print, and when Z was last homed without `METHOD=tap`. You can also write
`adjust` in the config yourself, in mm; a positive value raises Z 0. A saved
value wins over the config's.

## Measuring the bed

With an eddy probe, [Z tilt](11-calibration.md#z-tilt),
[the bed mesh](11-calibration.md#bed-mesh) and
[`probe-at`](11-calibration.md#measuring-one-point) move the coil over
each point at `scan-height` and read there without coming down. All
three need an `xy-position` in the Z axis's `homing`.

[The quad gantry level](11-calibration.md#quad-gantry-level) does the same
once it knows how the gantry hangs. In its first pass it travels higher and
comes down at each point until the coil reads the bed.

The bed mesh can also be read while the toolhead moves, one row at a time:
[Scanning the bed](11-calibration.md#scanning-the-bed). A scan needs the
travel guard below.

## The eddy travel guard

While the toolhead travels low over the bed to probe or to home Z, the
coil watches the bed. When the bed comes closer than the *guard height*,
the move stops and the command is refused:

```text
... travel stopped by the eddy travel guard: the bed came within 1.00 mm of the nozzle's level under the coil ...
... Z lifted to 6. Level the bed by hand first. X and Y stopped abruptly at 200 mm/s (more than 50 mm/s) and are no longer homed: home X Y.
```

This is not a fault: the printer stays ready, and Z is lifted. Level the
bed by hand, then do what the message says:

* After a stop from 50 mm/s or less the axes stay homed. After a faster
  one, home the axes that stopped again with `G28 X Y`.
* A stop during Z homing leaves every axis unhomed. Home all of them with
  `G28`.
* When the message says to raise Z first, or that "Z did not move", do
  that before you home. Z was not lifted, and the nozzle may be just above
  the bed. The guard does not watch the homing of X and Y, so homing them
  now could scrape the bed. Use `FORCE_MOVE Z=<mm>`, or turn Z by hand
  with the motors released, until the probe reads well above the bed.

While Z is not homed, the guard lifts it only once. This keeps repeated
attempts from driving Z into its top.

### What the guard cannot see

The guard sees the bed under the coil, not under the nozzle, and only
metal. A plastic clip is invisible to it. On a tilted bed the nozzle can
be closer to the bed than the coil is. Two settings in the
[`probing`](03h-probes-and-bed-levelling.md#probing) node allow for
that:

* `guard-slope` is the steepest bed the guard must cover, 2.5 % by
  default.
* `guard-height` is the closest the bed may come under the coil, 1 mm by
  default, or less when `scan-height` is low.

Kiseki uses whichever of the two asks for more distance. If your
`scan-height` is too low for the slope, the config is refused and the
message says which `scan-height` would do.

Level the bed roughly by hand before the first probing.

### When it stops a safe move

A clip, a screw head or a magnet that stands higher than the bed around
it can stop a travel although every probed point would measure. Remove
it, level the bed better, or raise `scan-height`: each 0.1 mm adds
0.1 mm of margin.

If clips, screws or magnets under the sheet keep stopping moves,
`guard-height "off"` turns the guard off. The nozzle can then touch a bed
that has moved since homing.

## Commands

| command | what it does |
|---|---|
| `ks eddy status` | Shows whether the probe is calibrated, the correction of a homing by tap, and what it reads now. |
| `ks eddy start` | Opens a calibration and moves the coil to the calibration point. |
| `ks eddy accept` | Takes the present position as Z = 0, measures and saves. |
| `ks eddy abort` | Ends the calibration without saving. |
| `ks eddy sensitivity`, `ks eddy apply-sensitivity` | Measures the tap's `sensitivity`; saves it. |
| `ks eddy apply-offset` | Saves the live Z offset in the tap's `adjust`. |
| `G28 Z`, `ks home z` | Homes Z on the probe. |
| `HOME_AXIS Z METHOD=tap`, `ks home z --tap` | Homes Z by touching the bed with the nozzle. |
| `ks probe-at X Y`, `PROBE` | Measures the bed at one point; `PROBE METHOD=tap` and `ks probe-at X Y --method tap` touch it with the nozzle. |
| `Z_TILT_ADJUST` | Levels the bed with the Z motors; also with `METHOD=tap`. |
| `QUAD_GANTRY_LEVEL` | Levels a gantry on four Z motors; also with `METHOD=tap`. |
| `BED_MESH_CALIBRATE` | Measures the bed mesh; with `METHOD=scan`, while moving; with `METHOD=tap`, by touching every point. |

## When something goes wrong

| what you see | what to do |
|---|---|
| The printer does not start, and the message names the probe's bus or chip | Check the sensor's wiring and its address, and flash firmware built from this config. |
| Z homing is refused because the probe is not calibrated | Calibrate it. A changed chip setting sets the calibration aside, with a warning when the config loads. |
| `ks eddy status` says `far` close to the bed | The coil does not see metal. Check that it hangs over the bed, and check its cable. |
| Z homing faults and says that the reading does not follow the motion | Z moves the wrong way (`invert-direction`), its `rotation-distance` is wrong, or the coil is loose. |
| A point is refused with "level it by hand first" | The bed is outside the calibrated range there. Level it by hand. |
| The first layer changes with the bed temperature | Calibrate and home with the bed at printing temperature, or home Z by tap. |
| A tap fails with "no contact down to" | The nozzle stopped above the bed, because the probe reads the bed too high; about 0.14 mm is enough. Increase `max-press` to 0.5 mm, or calibrate the probe again. If the nozzle did press on the bed, lower `sensitivity`. |
| A tap fails with "does not follow Z" | The probe's reading is frozen, or far from its calibration. Check the probe and its cable, then calibrate it. |
| A tap fails with "above where the coil reads the bed" | Something disturbs the coil's signal at that height: set `arm-height` lower. If the probe has warmed up since, home by tap again or calibrate it. |
| A tap ends with "the nozzle may be on the bed" | It was cut short. Recover, then home all axes with `G28`, which lifts the nozzle first. With `hop 0` for axis `z`, or to home X or Y alone, raise Z with `FORCE_MOVE Z=2` first. |
| A tap fails with "it fired above the bed" | Something disturbs the coil's signal. Set `arm-height` below the height where it fired, or raise `sensitivity`. |
| A tap is refused because readings are lost | Set the probe's `sample-rate` to 250. |
| A tap fails with "too far from its calibration to be corrected" | Clean the nozzle and home again. If it stays so, calibrate the probe with the bed at printing temperature. |
| The taps do not agree | Clean the nozzle and the bed, and check that the bed and the Z drive are not loose. |
| The probe's readings fail during a move | The move stops and the printer faults. Fix the cable, then `ks recover`. |
