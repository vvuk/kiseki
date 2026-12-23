# 19. Sensors

This chapter has a page for each kind of sensor that Kiseki supports. A
page says what the sensor is for, how to describe it in the printer
config, how to calibrate it, which commands use it, and what to do when
it does not work. Read
[Printer configuration](03-printer-configuration.md) first, for how a
config names the parts of a board.

| page | sensor | what it does for you |
|---|---|---|
| [19a. Eddy probe](19a-eddy-probe.md) | LDC1612 coil, such as the BTT Eddy USB | Homes Z and measures the bed without touching it. |
| [19b. Load cell](19b-load-cell.md) | HX711 with a strain gauge at the nozzle | Homes Z and measures the bed with the nozzle itself. |
| [19c. Endstops and switch probes](19c-endstops-and-switch-probes.md) | any switch on a board input | Homes an axis. On Z it can also measure the bed. |
| [19d. Sensorless homing](19d-sensorless-homing.md) | the stall detection of a TMC2209 driver | Homes an axis without a switch. |
| [19e. Accelerometer](19e-accelerometer.md) | ADXL345 or LIS2DW12 | Measures how the printer rings, for input shaping. |
| [19f. Temperature sensors](19f-temperature-sensors.md) | thermistors and PT1000 sensors | Measures heaters, a chamber or an electronics bay. |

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

## Seeing what a sensor reads

These commands move nothing. Use them after wiring a sensor and before
the first homing.

| sensor | command | what you should see |
|---|---|---|
| endstop or switch probe | `ks endstops` | `open` when released, `TRIGGERED` when pressed |
| eddy probe | `ks eddy status` | a height, once the probe is calibrated and close to the bed |
| load cell | `LOAD_CELL_READ` | steady readings that change when you press the nozzle |
| accelerometer | `ks accel record NAME` | about 1 g in total at rest |
| temperature | `ks temps` | room temperature on a cold printer |

## What is not supported

There is no support for a filament runout or filament motion sensor, for
a probe that needs a command to deploy (a servo or a BLTouch), or for
thermocouples and other temperature sensors with a converter chip of
their own. A sensor needs a board that Kiseki knows how to read it on.
Each page names the boards that qualify, and
[Hardware status](14-hardware-status.md) says which sensors have been
used on a real printer.
