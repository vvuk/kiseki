# 13. Sensors

This chapter has a page for each kind of sensor that Kiseki supports. A
page says what the sensor is for, how to describe it in the printer
config, how to calibrate it, which commands use it, and what to do when
it does not work. Read
[Printer configuration](03-printer-configuration.md) first, for how a
config names the parts of a board.

| page | sensor | what it does for you |
|---|---|---|
| [13a. Eddy probe](13a-eddy-probe.md) | LDC1612 coil, such as the BTT Eddy USB | Homes Z and measures the bed without touching it. |
| [13b. Load cell](13b-load-cell.md) | HX711 with a strain gauge at the nozzle | Homes Z and measures the bed with the nozzle itself. |
| [13c. Endstops and switch probes](13c-endstops-and-switch-probes.md) | any switch on a board input | Homes an axis. On Z it can also measure the bed. |
| [13d. Sensorless homing](13d-sensorless-homing.md) | the stall detection of a TMC2209 driver | Homes an axis without a switch. |
| [13e. Accelerometer](13e-accelerometer.md) | ADXL345 or LIS2DW12 | Measures how the printer rings, for input shaping. |
| [13f. Temperature sensors](13f-temperature-sensors.md) | thermistors and PT1000 sensors | Measures heaters, a chamber or an electronics bay. |

## Choosing what Z homes on

Z has one endstop, and that endstop is also the probe. Z tilt, the bed
mesh and `probe-at` all measure with it.

| Z homes on | touches the bed | calibrate before the first homing | depends on temperature |
|---|---|---|---|
| an eddy probe | no | yes | yes: calibrate and home with the bed at printing temperature |
| a load cell | yes, with the nozzle | no; one optional measurement makes it more exact | a hot nozzle can ooze onto the bed: clean it first |
| a switch probe | yes, unless it senses the bed from a distance | no, but you set the height at which it triggers | depends on the switch |
| an endstop switch | no | no, but you set its position | no, but it cannot measure the bed |
| a stall | yes, or the end of the travel | a threshold to tune | no, but it cannot measure the bed |

## Homing

**Home all** in the web interface's Toolhead panel, `G28` and `ks home` home
each axis against its endstop: a fast approach, a retract, a slow second
approach and a retract. An axis that is not homed refuses moves. The panel's
buttons, or `ks home x y`, home single axes. With the motors released,
homing turns them on first (every motor, as `M17` does); a homing that is
then refused leaves them on.

**Sensorless homing** makes one approach and a retract, at the homing
`current=` if the config sets one. The run current is restored
afterwards, also when the homing fails or is cancelled. The motors stay
on throughout: the current, and for a SpreadCycle stepper the chopper,
change while they hold still.

**Z homing with a probe** needs the probe over the bed. Set `xy-position`
in the Z axis's `homing` node, and `G28` moves there first. What else
depends on the probe is on its page:

* An [eddy probe](13a-eddy-probe.md#homing-z) must be calibrated before the
  first homing. On a new setup, check what it reads first
  ([below](#seeing-what-a-sensor-reads)): a probe that never sees the bed
  does not stop Z.
* A [load cell](13b-load-cell.md#homing-z) and a
  [switch probe](13c-endstops-and-switch-probes.md#a-switch-probe) touch
  the bed. Clean the nozzle first when it is the probe.

## Seeing what a sensor reads

Reading a sensor moves nothing. Do it after wiring one and before the first
homing.

| sensor | in the web interface | command | what you should see |
|---|---|---|---|
| endstop or switch probe | Toolhead panel, **Advanced**, **Endstops**, **Read** | `ks endstops` | `open` when released, `TRIGGERED` when pressed |
| eddy probe | **Calibrate**, **Eddy probe** | `ks eddy status` | a height, once the probe is calibrated and close to the bed |
| load cell | **Calibrate**, **Load cell** | `LOAD_CELL_READ` | steady readings that change when you press the nozzle |
| accelerometer | none | `ks accel record NAME` | about 1 g in total at rest |
| temperature | Temperatures panel | `ks temps` | room temperature on a cold printer |

## What is not supported

There is no support for a filament runout or filament motion sensor, for
a probe that needs a command to deploy (a servo or a BLTouch), or for
thermocouples and other temperature sensors with a converter chip of
their own. A sensor needs a board that Kiseki knows how to read it on.
Each page names the boards that qualify.
