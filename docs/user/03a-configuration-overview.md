# 3a. Configuration overview

This page lists every node that can stand at the top level of a printer
config, and every node at the top level of a board file. Each row says
what the node does and links to the page that describes it. Use it as
the map of the chapter: to find where a setting goes, to see what a
config you are reading contains, and to check that a new printer's
config leaves nothing out.

[Printer configuration](03-printer-configuration.md) explains the two
kinds of file and how they are written. The reference,
[`docs/config.md`](../config.md), gives every child and value of the
nodes listed here, with their limits.

## The printer config at a glance

A printer config is a list of nodes. Their order does not matter, except
that the `include` lines come before every other node. By convention
`format-version` is the first line. The configs that come with Kiseki
keep the order of the tables below, and a new config is easier to read
if it does the same.

```kdl
format-version 1

device "main" board="btt-skr-mini-e3-v3.0" { ... }   // the boards

kinematics "cartesian" { ... }                       // motion
stepper "stepper-x" motor="main:X" { ... }
toolhead "t0" { ... }
axis "x" { ... }

heater "hotend" output="main:HE0" sensor="main:TH0" { ... }   // heat
fan "part" output="main:FAN0"

eddy-probe "probe" bus="probe-i2c" { ... }           // probing
probing { ... }
bed-mesh { ... }

gcode-macro "PARK" { ... }                           // G-code
```

In the tables, a node shown with `"name"` is a *named* node: its
argument is a name you choose. A config may hold several nodes of that
type, each under its own name, and other nodes refer to them by that
name. Every other node describes one thing that a printer has once.

### What every printer needs

A config loads only when it has these nodes. Everything else is
optional.

| node | why it is needed |
|---|---|
| `format-version 1` | says which version of the format the file is written in |
| `device` | at least one board |
| `kinematics` | the machine's geometry, its speed limits, and which stepper has which role |
| `stepper` | one or more for every role the kinematics names |
| `axis "x"`, `axis "y"`, `axis "z"` | the travel limits of the three axes |

A printer that prints also needs a `toolhead` with an extruder and its
stepper, a `heater` for the hotend that the toolhead names, and an
endstop and a `homing` block in each axis.

### The file itself

| node | what it does | described in |
|---|---|---|
| `format-version 1` | The version of the format. By convention the first line of every file. | [How the files are written](03-printer-configuration.md#how-the-files-are-written) |
| `include "file.kdl"` | Reads another config first. The nodes of this file then merge into the included ones, so this file writes only what differs. | [Sharing settings between configs](03d-your-own-printers-file.md#sharing-settings-between-configs) |
| `remove <type> "name"` | Takes out a node that an included file defines. | [Sharing settings between configs](03d-your-own-printers-file.md#sharing-settings-between-configs) |

### The machine and its boards

| node | what it does | described in |
|---|---|---|
| `machine` | Settings of the machine as a whole: how long a faulted machine keeps its motors on, and the password of the daemon's network port. | [Machine settings](03e-devices-and-links.md#machine-settings) |
| `device "name" board="..."` | One controller board. Names its board file, says how the host reaches it with `link`, states its jumpers, and holds the options of its firmware. | [Devices and links](03e-devices-and-links.md) |
| `i2c-bus "name"` | An I2C bus on a device, by two pins or by a bus the board file declares. The device's firmware opens only the buses that the config declares. An eddy probe needs one. | [Buses](03e-devices-and-links.md#buses) |
| `spi-bus "name"` | An SPI bus on a device, for TMC5160 drivers or an accelerometer. | [Buses](03e-devices-and-links.md#buses) |

### Motion

| node | what it does | described in |
|---|---|---|
| `kinematics "cartesian"` or `"corexy"` | The machine's geometry. Sets the toolhead's speed and acceleration limits, and gives each stepper its role. | [Kinematics](03f-motion.md#kinematics) |
| `stepper "name" motor="..."` | One motor on one driver of a board: its rotation distance, microsteps, current and direction. | [Steppers](03f-motion.md#steppers) |
| `toolhead "t0"` | The toolhead: the hotend heater and the part fan it uses, and its extruder, with the extruder's stepper, limits, pressure advance, firmware retraction and the cold-extrusion check. | [The toolhead](03f-motion.md#the-toolhead) |
| `axis "x"`, `"y"` or `"z"` | One axis of the toolhead: its travel limits, its endstop, how it homes, and on X and Y the input shaper. | [Axes](03f-motion.md#axes) |

### Heat, air and light

| node | what it does | described in |
|---|---|---|
| `heater "name" output="..." sensor="..."` | A heater output joined to a thermistor: the sensor's type, the temperature limits, the control method and the runaway rules. | [Heaters](03g-heaters-fans-and-lights.md#heaters) |
| `fan "name" output="..."` | A fan on a PWM output. Set by G-code, or bound to a heater, to the motors or to a temperature. | [Fans](03g-heaters-fans-and-lights.md#fans) |
| `temperature-sensor "name" sensor="..."` | A thermistor without a heater, for a chamber or an electronics bay. | [Temperature sensors](19f-temperature-sensors.md) |
| `led "name" output="..."` | A single-colour light on a PWM output. | [Lights](03g-heaters-fans-and-lights.md#lights) |
| `neopixel "name" output="..."` | A chain of addressable LEDs. | [Lights](03g-heaters-fans-and-lights.md#lights) |

### Probing and bed levelling

| node | what it does | described in |
|---|---|---|
| `eddy-probe "name" bus="..."` | An eddy-current probe, which measures the distance to the bed with a coil. The Z axis names it as its endstop. A printer has at most one. | [Eddy probe](19a-eddy-probe.md) |
| `load-cell "name" from="..."` | A load cell that feels the nozzle touch the bed. The Z axis names it as its endstop. A device has at most one. | [Load cell](19b-load-cell.md) |
| `probing` | How the bed is measured at one point: travel speed and height, the number of readings, the travel guard. Shared by the bed mesh, Z tilt and `probe-at`. | [Probing](03h-probes-and-bed-levelling.md#probing) |
| `bed-mesh` | The grid of points measured on the bed, and how the compensation fades with height. | [Bed mesh](03h-probes-and-bed-levelling.md#bed-mesh) |
| `z-tilt` | Levelling a bed that rides on several Z motors, or a gantry lifted by two: the position of each screw, the points to probe, the limits of a correction. | [Z tilt](03h-probes-and-bed-levelling.md#z-tilt) |

A switch probe has no node of its own. It is the `endstop` of the Z
axis, with a `probe-offset` beside it; see
[A switch probe](19c-endstops-and-switch-probes.md#a-switch-probe).

### G-code, measurement and extensions

| node | what it does | described in |
|---|---|---|
| `gcode-offset` | The largest change one `SET_GCODE_OFFSET` may make. | [Live G-code offset](03i-other-settings.md#live-g-code-offset) |
| `exclude-object` | How a print treats the filament around an object it skips. | [Excluding an object](03i-other-settings.md#excluding-an-object) |
| `gcode-macro "NAME"` | A G-code command of your own. | [Macros](03i-other-settings.md#macros), and chapter 12, [Macros](12-macros.md) |
| `accelerometer "name" bus="..."` | An accelerometer on a board, for measuring resonances. A device has at most one. | [Accelerometer](19e-accelerometer.md) |
| `resonance-test` | Which accelerometer measures which axis, and the limits of the test's sweep. | [Accelerometer](19e-accelerometer.md) |
| `stepper-mirror` | Copies the STEP and DIR signals of steppers to spare pins, for a logic analyser. | [Mirror pins for a logic analyser](03i-other-settings.md#mirror-pins-for-a-logic-analyser) |
| `plugin "name" path="..."` | Declares a plugin and sets its options. | [Plugins](03i-other-settings.md#plugins) |

## Where a setting lives

Some settings are not top-level nodes, and are easy to look for in the
wrong place.

| you want to set | it is in |
|---|---|
| an endstop, or how an axis homes | `endstop` and `homing` inside the [`axis`](03f-motion.md#axes), not in the stepper |
| sensorless homing | `endstop stall="..."` inside the [`axis`](19d-sensorless-homing.md) |
| input shaping | `input-shaper` inside [`axis "x"` and `axis "y"`](03f-motion.md#input-shaping) |
| pressure advance, firmware retraction | inside the toolhead's [`extruder`](03f-motion.md#the-extruder) |
| the driver module in a socket | `driver` inside the [`stepper`](03f-motion.md#driver-modules-in-sockets) |
| the position of a switch probe | `probe-offset` inside [`axis "z"`](19c-endstops-and-switch-probes.md#a-switch-probe) |
| a mainboard that carries the CAN bus | `bridge` inside the [`device`](03j-can-adapter.md) |
| the step output, logging, the status LED pin | `firmware { }` inside the `device`; see [Firmware options](04-building-firmware.md#firmware-options) |
| the time a board waits for the host before it stops | `host-loss-timeout` inside the [`device`](03e-devices-and-links.md#other-device-settings) |
| a calibration result | Kiseki writes it to the [saved data](03d-your-own-printers-file.md#saved-data); you do not write it |

## The board file at a glance

A board file is also a list of nodes. Each names one thing on the board
by the label printed beside it. The printer config refers to a named
node as `<device>:<name>`.
[An example board configuration](03b-example-board.md) goes through a
whole file, and the format is described in full in
[`docs/board-definition.md`](../board-definition.md).

### The board and its chip

| node | what it describes |
|---|---|
| `format-version 1` | The version of the format. By convention the first line of every file. |
| `based-on "board-id"` | Starts from another board file. This file then writes only what differs. |
| `board` | The board's name, vendor and revision. |
| `mcu "chip"` | The chip, its crystal, its flash size, its bootloader and its debug pins. |
| `link "name"` | One way the board can talk to the host: USB, CAN or a serial port, with its pins. A device's `link` in the printer config chooses one. |
| `remove <type> "name"` | Takes out a node of the board this file is based on. |

### Buses on the board

| node | what it describes |
|---|---|
| `uart-bus "name"` | A serial line the board dedicates to something, such as the line its stepper drivers share. |
| `spi-bus "name"` | An SPI bus the board wires to a device or a header. A printer config's `spi-bus` can take it with `from=`. |
| `i2c-bus "name"` | An I2C bus the board wires to a device. A printer config's `i2c-bus` can take it with `from=`. |

### Things a printer config can use

| node | what it describes | used in the printer config by |
|---|---|---|
| `stepper "name"` | A stepper driver or driver socket: its STEP, DIR and ENABLE pins and its driver chip. | `stepper ... motor="main:X"` |
| `heater "name"` | A power output meant for a heater. | `heater ... output="main:HE0"` |
| `pwm-output "name"` | A switched output for a fan or a light. | `fan`, `led` with `output="main:FAN0"` |
| `thermistor "name"` | An analogue input with its pull-up resistor. | `heater`, `temperature-sensor` with `sensor="main:TH0"` |
| `input "name"` | A digital input, with the pull resistor fitted on the board. | `endstop "main:X-STOP"` |
| `header "name"` | A connector of plain pins, numbered. | any pin reference, as `main:EXP1.4` |
| `neopixel "name"` | The data output for addressable LEDs. | `neopixel ... output="main:Neopixel1"` |
| `eddy-probe "name"` | An eddy-current sensor soldered to the board. | `eddy-probe ... from="eddy:LDC"` |
| `accelerometer "name"` | An accelerometer soldered to the board. | `accelerometer ... from="tool:ADXL345"` |
| `jumper "name"` | A jumper, and the two things it connects. | `jumper "X-DIAG" off` inside the `device` |

### Things recorded for completeness

These nodes describe parts of the board that the firmware must know
about, or that explain why a pin is taken. A printer config does not
refer to them.

| node | what it describes |
|---|---|
| `output "name"` | A plain digital output, such as a power-supply control pin. |
| `led "name"` | The board's status LED. |
| `eeprom "name"`, `sd-card "name"`, `rtd "name"` | Other devices soldered to the board. |
| `shared "name"` | Two things that share one pin without a jumper between them. |
