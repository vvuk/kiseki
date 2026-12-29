# 13b. Load cell

A *load cell* measures force. Mounted so that it feels the nozzle, it
turns the nozzle itself into the Z probe: Z comes down until the nozzle
presses lightly on the bed, and Kiseki works out from the force where
the two first touched. There is no offset between probe and nozzle, and
it works on any bed material.

Kiseki reads load cells through the HX711 chip. A board has at most one.

## What you need

* A load cell with an HX711, on a board with an STM32 chip whose board
  file describes it. Of the boards that come with Kiseki, that is the
  Sovol SV06 ACE's toolhead. For another board, add a `load-cell` node to
  a board file of your own; see
  [Load cell](../board-definition.md#load-cell) in the board file
  reference.
* A clean nozzle, for every homing and probing. A drop of cold filament
  under the nozzle is measured as if it were the bed.

## Setting it up

Two things go into the config: the `load-cell` node, and the Z axis's
endstop. The example uses the Sovol SV06 ACE's toolhead:

```kdl
load-cell "nozzle" from="toolhead:HX711" {
    direction "either"
    threshold 34000
    limit 150000
    count 2
    tare-samples 8
    tare-spread 2000
    probe-speed 2
    probe-accel 50
    max-overtravel 0.3
}

axis "z" {
    endstop load-cell="nozzle"
    homing {
        direction "min"
        position 0
        speed 5
        retract 2
        xy-position 110 110
    }
}

probing {
    lift 5
    samples 2
}
```

The config that comes with Kiseki for the SV06 ACE already has the
`load-cell` node, but homes Z on the toolhead's trigger line instead. To
switch it over, include it in your own config and add:

```kdl
axis "z" {
    endstop load-cell="nozzle"
    remove probe-offset
    homing { remove second-speed; }
}
```

Forces are in *counts*, the raw numbers of the chip. There is no
calibration to grams, and none is needed.

| setting | what it means |
|---|---|
| `threshold` | How far the reading must move from its value at rest to count as a touch. |
| `limit` | The most force allowed. Beyond it the printer stops with a fault. It must be above `threshold`. |
| `direction` | Which way a press moves the reading: `"positive"`, `"negative"`, or `"either"` when you do not know yet. |
| `tare-spread` | How much the readings at rest may differ before the measurement is refused. It must be below `threshold`. |
| `probe-speed` | How fast the nozzle comes down on the bed, in mm/s, for homing and for probing. |
| `max-overtravel` | How far the nozzle may press past the touch, 0.3 mm by default. A `probe-speed` that could go further is refused. |

In the axis's `homing`, `speed` is only for the moves away from the bed.
`second-speed` is refused, since both approaches run at `probe-speed`.
`probe-offset` is refused as well, because the nozzle is the probe.

After you add the node, build and flash the board's firmware again. The
[config reference](../config.md#load-cell) lists every setting with its
limits.

## Checking it and choosing the threshold

Read the load cell before you home with it. Nothing moves. In the web
interface, the **Load cell** tool of the **Calibrate** tab does it with a
button ([Load cell](07-web-interface.md#load-cell)). On a console:

```text
LOAD_CELL_READ SECONDS=10
```

```text
load cell `nozzle`: 800 readings in 10.0 s, 80 SPS configured, 0 failed, 0 dropped
interval of good readings: mean 12.501 ms, 80.0 readings/s, min 12.002 ms, max 13.001 ms
raw: mean -200025.3, std dev 177.9, min -200300, max -199706, spread 594 counts
drift: +12.4 counts/min
failed: no-data-ready 0, dout-stuck-low 0, saturated-high 0, saturated-low 0, stuck 0
```

1. **Look at the first line.** No reading should have failed. The table
   [below](#when-something-goes-wrong) says what each kind of failure
   means. `dropped` counts readings that got lost on the way because the
   board or the computer was busy; a few do no harm here.
2. **Look at `spread`.** This is the noise at rest. Set `tare-spread`
   above it with room to spare.
3. **Press.** Run the command again while you push the nozzle up gently
   with a finger, and compare the two values of `mean`. If the pressed
   one is higher, `direction` is `"positive"`; if it is lower,
   `"negative"`.
4. **Set `threshold`** well above the noise and above `tare-spread`, but
   no more than a light press gives. A higher threshold presses harder on
   the bed. A lower one can trigger on vibration or on a dragging cable.
5. **Set `limit`** to a force the bed and the toolhead can stand.

`drift` over a short read is mostly noise. Read for 30 s or more to
judge it.

## Homing Z

`G28` moves the toolhead to `xy-position` and brings the nozzle down
twice. The first touch finds the bed. The second, from `retract` above
it, sets Z. Before each one the toolhead stands still for a moment while
Kiseki reads the force at rest.

The first approach runs at `probe-speed` over the whole distance to the
bed. From the top of a tall printer that can take two minutes. Each
approach prints a line that says how far the nozzle pressed.

To spare the build plate, let each homing touch another place near
`xy-position`:

```kdl
axis "z" {
    homing {
        random-distance 5
    }
}
```

The nozzle then touches the bed up to 5 mm from `xy-position`, both times at
the same place, and the homing report says where. A bed mesh is zero at that
place.

The force at rest is taken as it is, whatever it was the last time: a hot
nozzle shifts it. `G28` raises Z by 5 mm first, so a nozzle that rests on
the bed comes off it. With `hop 0` in the Z axis's `homing` it does not: the
nozzle presses a little harder, homing fails, and Z moves back up. Then raise
Z yourself (`FORCE_MOVE Z=2` if it is not homed) and home again.

## Measuring the bed

With a load cell as the Z endstop,
[Z tilt](11-calibration.md#z-tilt),
[the bed mesh](11-calibration.md#bed-mesh) and
[`probe-at`](11-calibration.md#measuring-one-point) touch the bed with
the nozzle at each point. They start each descent from the `probing`
node's `lift` and come down at the load cell's `probe-speed`.

Heat the nozzle only as far as it does not ooze, and wipe it before a
print. The start macro of the Sovol SV06 ACE's config holds the hotend
at 150 °C until Z is homed.

## Calibrating the delay

A reading arrives a few milliseconds after the force it measures. Kiseki
assumes a typical delay. Measuring yours makes every height more exact, and
you do it once. The **Load cell** tool of the **Calibrate** tab goes through
it. On a console:

```text
G28
LOAD_CELL_CALIBRATE_DELAY
G28 Z
```

The nozzle touches the bed several times at two speeds, and the
difference gives the delay:

```text
load cell `nozzle` sample delay:
at 1 mm/s: 5 touches, mean contact Z 0.0200, spread 0.0006 mm
at 2 mm/s: 5 touches, mean contact Z 0.0011, spread 0.0013 mm
delay error +18.90 +- 0.29 ms (+1.51 conversion periods): sample-delay 6.25 ms -> 25.15 ms, saved to printer.saved-data.kdl and in force
Z is no longer homed: its reference was set with the old delay; home Z again
```

Do it with a cold, clean nozzle and a clean bed. The result is in the
[saved data](03d-your-own-printers-file.md#saved-data), and you have
nothing to paste. When the touches differ too much, nothing is saved. Try
again with more of them, `SAMPLES=10` for example.

## Watching it

The **Load cell** panel on the web interface's
[Monitor tab](07-web-interface.md#the-monitor-tab) charts the force while
the load cell is being read: during `LOAD_CELL_READ`, homing and probing.
It shows the threshold beside it. The Heaters panel of `ks-tui`'s Monitor
tab shows the newest reading.

## Commands

| command | what it does |
|---|---|
| `LOAD_CELL_READ` | Records the readings and prints a summary. Nothing moves. |
| `LOAD_CELL_CALIBRATE_DELAY` | Measures the sensor's delay and saves it. |
| `G28 Z` | Homes Z on the load cell. |
| `ks probe-at X Y`, `PROBE` | Measures the bed at one point. |
| `Z_TILT_ADJUST` | Levels the bed with the Z motors. |
| `QUAD_GANTRY_LEVEL` | Levels a gantry that hangs from four Z motors. |
| `BED_MESH_CALIBRATE` | Measures the bed mesh. |

[Supported G-code](14b-supported-gcode.md#load-cells) lists the parameters
of the two `LOAD_CELL` commands.

## When something goes wrong

A failed measurement gives no height and is never used. When the nozzle
pressed on the bed, Z moves back up by itself, and the message says how
far.

| what you see | what to do |
|---|---|
| `no-data-ready` failures | The chip is missing, has no power or is slower than the board file says. If the interval is about 100 ms instead of 12.5 ms, the chip runs at 10 readings per second: correct `rate-sps` in the board file. |
| `dout-stuck-low` failures | Nothing drives the data line. Check the wiring. |
| `saturated-high` or `saturated-low` failures | The force is beyond what the chip can read, or the load cell's wires are swapped or broken. |
| `stuck` failures | The reading does not change at all. Check the load cell's wires. |
| "the readings at rest spread by ... counts, more than tare-spread" | Something moves or touches the toolhead: a cable, a fan, the bed. If the noise is normal for your printer, raise `tare-spread`. |
| "the load cell did not trigger within ..." | There is no bed under the nozzle, `direction` is wrong, or `threshold` is too high. |
| "Z moved back up ... to where it started" or "the force rose from the start" | The nozzle was probably on the bed already, whatever else the message says. Raise Z, with `FORCE_MOVE Z=2` if it is not homed, and home again. |
| "the force in free air changed by ..." | A cable drags on the toolhead, or the load cell drifts. |
| "a soft or moving contact" | The bed or its sheet gives way, or something soft lies between nozzle and bed. Clean the nozzle. |
| The start of an approach is too close to the bed | Raise `retract` in the axis's `homing`, or `lift` or `sample-retract` in `probing`, as the message says. |
| The config is refused because of `probe-speed` | The nozzle could press further than `max-overtravel`. Lower `probe-speed`. |
| The printer faults with a force-limit error | The nozzle pressed with `limit` or more, and stays there. Find out what it hit, and check `direction`. Then home all axes, which lifts the nozzle first. With `hop 0` for axis `z` raise Z yourself before you home again, or it presses deeper each time. |
| The start-up warns that the firmware has no load-cell reader | Build and flash the board's firmware from this config. |
| `M999` answers that the load cell could not be set up again | The printer runs without it, and Z cannot home. Check the wiring, then `ks reload`. |
