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
range and reads the probe at every 0.1 mm on the way down. Then it saves
the calibration and prints how well it fits:

```text
this position is Z = 0; up to the top, then sampling every height on the way down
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

## Measuring the bed

With an eddy probe, [Z tilt](11-calibration.md#z-tilt),
[the bed mesh](11-calibration.md#bed-mesh) and
[`probe-at`](11-calibration.md#measuring-one-point) move the coil over
each point at `scan-height` and read there without coming down. All
three need an `xy-position` in the Z axis's `homing`.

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
| `ks eddy status` | Shows whether the probe is calibrated and what it reads now. |
| `ks eddy start` | Opens a calibration and moves the coil to the calibration point. |
| `ks eddy accept` | Takes the present position as Z = 0, measures and saves. |
| `ks eddy abort` | Ends the calibration without saving. |
| `G28 Z`, `ks home z` | Homes Z on the probe. |
| `ks probe-at X Y` | Measures the bed at one point. |
| `Z_TILT_ADJUST` | Levels the bed with the Z motors. |
| `BED_MESH_CALIBRATE` | Measures the bed mesh; with `METHOD=scan`, while moving. |

## When something goes wrong

| what you see | what to do |
|---|---|
| The printer does not start, and the message names the probe's bus or chip | Check the sensor's wiring and its address, and flash firmware built from this config. |
| Z homing is refused because the probe is not calibrated | Calibrate it. A changed chip setting sets the calibration aside, with a warning when the config loads. |
| `ks eddy status` says `far` close to the bed | The coil does not see metal. Check that it hangs over the bed, and check its cable. |
| Z homing faults and says that the reading does not follow the motion | Z moves the wrong way (`invert-direction`), its `rotation-distance` is wrong, or the coil is loose. |
| A point is refused with "level it by hand first" | The bed is outside the calibrated range there. Level it by hand. |
| The first layer changes with the bed temperature | Calibrate and home with the bed at printing temperature. |
| The probe's readings fail during a move | The move stops and the printer faults. Fix the cable, then `ks recover`. |
