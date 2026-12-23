# 20. Migrating from Klipper

This chapter is for someone whose printer runs Klipper or Kalico today
and who wants to run it with Kiseki. It says how to find out whether
Kiseki can drive the printer, how to turn a `printer.cfg` into a Kiseki
config, what becomes of your macros and calibration values, how to move
the boards, and how to go back.

The two programs are separate. Kiseki does not read `printer.cfg`, and
there is no converter: you write the new config by hand with the old one
beside you. What this chapter says about Klipper is general knowledge.
Where a detail matters, check it in Klipper's own documentation.
[Compared with Klipper](15-compared-with-klipper.md) explains how the two
designs differ.

Kiseki is young, and two printers print with it so far. Read
[Safety and limits](02-safety-and-limits.md) first, and keep the backup of
your boards.

## Can Kiseki run your printer?

Go through this list before you change anything. If your printer needs
something from the right-hand column, stay with Klipper for now.

| | supported | not supported |
|---|---|---|
| computer | 64-bit Linux, such as Raspberry Pi OS 64-bit | 32-bit systems |
| boards | the boards in [Hardware status](14-hardware-status.md#boards), and boards you write a [board file](03b-example-board.md) for with the same chips | other chips |
| geometry | cartesian, CoreXY | delta, CoreXZ, polar and others |
| toolheads | one, with one extruder | tool changers, IDEX, multi-material units |
| Z motors | one or several; levelling with two or more | `[quad_gantry_level]` |
| Z probe | LDC1612 eddy probe, HX711 load cell, a switch | BLTouch and other probes that deploy, Beacon |
| stepper drivers | TMC2209 and TMC5160; any other as a plain driver, whose current you set on the module itself | settings of other TMC drivers |
| temperature sensors | thermistors and PT1000 on an analogue input | thermocouples, MAX31865 |
| filament | | runout and motion sensors, `M600` |
| heater control | on/off, PID, or a model of the heater | |

Many of the supported features have not yet run on a real printer.
[Hardware status](14-hardware-status.md#features) says which.

## The move, step by step

1. **Keep what you have.** Copy `printer.cfg`, every file it includes and
   the block that Klipper saved at its end to another computer. You will
   read values from them, and you need them to go back.

2. **Install Kiseki beside Klipper**
   ([Installing a release](01-getting-started.md#installing-a-release)).
   This changes nothing in Klipper, which can go on printing. Answer
   **no** when the installer offers the service: once you have a config, the
   service would start by itself and reach for boards that Klipper still
   uses. If it is installed already, turn it off for now:

   ```sh
   systemctl --user disable --now kiseki
   ```

3. **Write the config** in `~/.config/kiseki/printer.kdl`. If Kiseki has a
   [config for your printer](03d-your-own-printers-file.md#the-configs-that-come-with-kiseki),
   include it and change what differs. Otherwise start from the one
   closest to yours.
   [Translating printer.cfg](#translating-printercfg) below says where
   each section goes.

4. **Check it and try it on the simulator.** Neither touches the printer:

   ```sh
   ks-printer check
   ks-printer serve --sim
   ```

   Open `http://<printer-address>:8780/`, home, and print one of your own
   files. This finds unknown commands and missing macros without risk.

5. **Get the firmware images**, as in step 3 of
   [Setting up a real printer](01-getting-started.md#setting-up-a-real-printer).

6. **Stop Klipper** and keep it from starting again:

   ```sh
   sudo systemctl disable --now klipper moonraker
   ```

7. **Flash the boards.** [Moving the boards](#moving-the-boards) below
   explains the choices. `ks-fw flash` saves each board's old firmware to
   a file before it writes, when the board has Katapult.

8. **Bring the printer up one part at a time.** Start Kiseki and go through
   [The first start](#the-first-start) before you print.

9. **Calibrate** what does not carry over. See
   [Calibration values](#calibration-values).

10. **Adapt the slicer.** See [Slicer and macros](#slicer-and-macros).

## Translating printer.cfg

Three differences explain most of the work:

* **Pins come from the board file.** Klipper names chip pins such as
  `PB13` in every section. Kiseki has a file for each board, and your
  config uses the names printed on it: `main:X`, `main:HE0`,
  `main:X-STOP`. `configs/boards/` holds the files.
* **A stepper is only a motor.** The travel limits, the endstop and the
  homing are in the `axis`, and the driver's settings are in the
  `stepper`.
* **The extruder is split.** Klipper's `[extruder]` is a motor, a heater
  and a nozzle in one. Kiseki has a `stepper`, a `heater`, and a
  `toolhead` that names both.

### One axis as an example

An X axis in `printer.cfg`:

```ini
[stepper_x]
step_pin: PB13
dir_pin: !PB12
enable_pin: !PB14
microsteps: 16
rotation_distance: 40
endstop_pin: ^PC0
position_endstop: 0
position_max: 235
homing_speed: 50

[tmc2209 stepper_x]
uart_pin: PC11
tx_pin: PC10
uart_address: 0
run_current: 0.580
```

The same axis in Kiseki:

```kdl
stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    microsteps 16
    run-current 0.58
    max-current 0.8
    driver-mode "spreadcycle"
}

axis "x" {
    position-min 0
    position-max 235
    endstop "main:X-STOP" trigger="high"
    homing {
        direction "min"
        position 0
        speed 50
        retract 5
    }
}
```

The step, direction, enable and UART pins are gone, because the board
file knows them.

Four values need care:

* **Motor direction.** A `!` on `dir_pin` is `invert-direction` in Kiseki,
  but the board file may count directions differently. Test each motor
  with a short move.
* **Endstop level.** In `endstop_pin`, `^` turns on a pull-up and `!`
  inverts the input. Without `!`, write `trigger="high"`; with it,
  `trigger="low"`. Then check with `ks endstops`.
* **Driver mode.** Klipper drives a TMC2209 in SpreadCycle unless
  `stealthchop_threshold` is set. Kiseki's default is StealthChop. Write
  `driver-mode "spreadcycle"` to keep what you had.
* **Gears.** Kiseki has no `gear_ratio`. Divide the rotation distance by
  the ratio: `rotation_distance: 22.6789` with `gear_ratio: 50:10`
  becomes `rotation-distance 4.53578`.

On a CoreXY printer the two belt motors have the roles `a` and `b` in
`kinematics`. Klipper's `stepper_x` is `a` and `stepper_y` is `b`.
[The first start](#the-first-start) says what to change when X and Y come
out exchanged or mirrored.

### Where each section goes

| in `printer.cfg` | in Kiseki |
|---|---|
| `[mcu]`, `[mcu name]` | [`device`](03e-devices-and-links.md). The board is found by a device id that you choose, not by a serial path or a CAN UUID. |
| `[include ...]` | [`include`](03d-your-own-printers-file.md#sharing-settings-between-configs) |
| `[board_pins]` | the [board file](03b-example-board.md) |
| `[printer]` | [`kinematics`](03f-motion.md#kinematics): `max-velocity`, `max-accel`, `square-corner-velocity`. The Z limits go in `axis "z"`. |
| `[stepper_x]` and so on | [`stepper`](03f-motion.md#steppers) and [`axis`](03f-motion.md#axes) |
| `[stepper_z1]` | another `stepper`, named in the role `z` of `kinematics` |
| `[tmc2209 ...]`, `[tmc5160 ...]` | keys of the [`stepper`](03f-motion.md#steppers); for a driver module in a socket, its `driver` line with the sense resistor |
| `[extruder]` | a `stepper`, a [`heater`](03g-heaters-fans-and-lights.md#heaters) and the [`toolhead`](03f-motion.md#the-toolhead) |
| `[heater_bed]` | a `heater` named `bed` |
| `[verify_heater ...]` | [`runaway`](03g-heaters-fans-and-lights.md#runaway-rules) in the heater |
| `[fan]` | a [`fan`](03g-heaters-fans-and-lights.md#fans), named as the toolhead's `part-fan` |
| `[heater_fan ...]` | a `fan` with `heater` and `on-above` |
| `[controller_fan ...]` | a `fan` with `with-motors` |
| `[temperature_fan ...]` | a `fan` with `cool` |
| `[fan_generic ...]` | a `fan` without a rule |
| `[heater_generic ...]` | a [`heater`](03g-heaters-fans-and-lights.md#heaters) |
| `[extruder_stepper ...]` | a second `stepper`, named on the `stepper` line of the toolhead's [`extruder`](03f-motion.md#the-toolhead) |
| `[temperature_sensor ...]` | [`temperature-sensor`](19f-temperature-sensors.md) for a thermistor. The temperature of a board's chip or of the computer has no counterpart. |
| `[neopixel ...]`, a light on an `[output_pin]` | [`neopixel`, `led`](03g-heaters-fans-and-lights.md#lights) |
| `[safe_z_home]` | `xy-position` and `hop` in the Z axis's [`homing`](03f-motion.md#homing) |
| `[probe]` | the Z axis's endstop with a `probe-offset`. `z_offset` becomes `position` in `homing` ([A switch probe](19c-endstops-and-switch-probes.md#a-switch-probe)). |
| `[probe_eddy_current ...]` | [`eddy-probe`](19a-eddy-probe.md) |
| a `virtual_endstop` with `driver_SGTHRS` | `endstop stall=... threshold=...` ([Sensorless homing](19d-sensorless-homing.md)) |
| `[bed_mesh]` | [`bed-mesh`](03h-probes-and-bed-levelling.md#bed-mesh) for the grid, and [`probing`](03h-probes-and-bed-levelling.md#probing) for the speed, height and samples |
| `[z_tilt]` | [`z-tilt`](03h-probes-and-bed-levelling.md#z-tilt): `z_positions` are the `pivot` lines, `points` the `point` lines |
| `[input_shaper]` | `input-shaper` in [`axis "x"` and `axis "y"`](03f-motion.md#input-shaping) |
| `[adxl345]`, `[lis2dw]`, `[resonance_tester]` | [`accelerometer` and `resonance-test`](19e-accelerometer.md) |
| `[firmware_retraction]` | `retraction` in the toolhead's [`extruder`](03f-motion.md#firmware-retraction) |
| `[gcode_macro ...]` | [`gcode-macro`](12-macros.md) |
| `[idle_timeout]` | [`idle-timeout`](03e-devices-and-links.md#releasing-an-idle-printer) in `machine`. It is off unless you set it. |
| `[virtual_sdcard]`, `[pause_resume]`, `[display_status]`, `[exclude_object]`, `[gcode_arcs]`, `[force_move]`, `[respond]` | nothing to write: built in, or not needed |

These have no counterpart: `[delayed_gcode]`, `[save_variables]`,
`[homing_override]`, `[skew_correction]`, `[bed_screws]`,
`[screws_tilt_adjust]`, `[servo]`, `[filament_switch_sensor]`, and an
`[output_pin]` that is not a light or a fan.

### Heaters

A Kiseki heater needs one value that Klipper does not have. `max-temp`
is where the board shuts the heater down, as in Klipper. `max-target` is
the highest temperature you may ask for, and must be lower.

Leave the `control: pid` values behind: Kiseki's PID gains have another
scale. Start with `control "bang-bang"`. For steadier temperatures,
measure a model or PID gains later with
[`ks heater calibrate`](09-calibration.md#heaters).

The sensor names are different:

| Klipper's `sensor_type` | Kiseki's `sensor-type` |
|---|---|
| `Generic 3950` | `"ntc-100k-3950"` |
| `EPCOS 100K B57560G104F` | `"epcos-b57560g104f"` |
| `ATC Semitec 104NT-4-R025H42G` | `"semitec-104nt-4-r025h42g"` |
| `PT1000` | `"pt1000"` |
| any other thermistor | `"points"` with three values from its data sheet ([Sensor types](19f-temperature-sensors.md#sensor-types)) |

## Moving the boards

Each board needs Kiseki's firmware. How you put it there depends on
whether the board has the Katapult bootloader:

| the board | what to do |
|---|---|
| runs Klipper, has Katapult, and is not the CAN adapter | One command moves it, and saves its Klipper firmware first. Follow the section for its connection: [USB](05-flashing.md#a-usb-board-running-klipper), [CAN](05-flashing.md#a-can-board-running-klipper) or [UART](05-flashing.md#a-uart-board-running-klipper). |
| is the CAN adapter, runs Klipper and has Katapult | Put it into Katapult by hand and name its port, as in [First flash from other firmware](05-flashing.md#first-flash-from-other-firmware). The one command does not work for it. |
| is an STM32 without Katapult | [Install Katapult](05-flashing.md#installing-katapult), then flash as in [First flash from other firmware](05-flashing.md#first-flash-from-other-firmware). |
| has an RP2040 | Hold BOOT while you plug it in, then flash through the [RP2040 ROM bootloader](05-flashing.md#rp2040-rom-bootloader). There is no backup. |

If you use the first row on a board that turns out not to have Katapult,
the run fails with nothing written. Switch the board off and on, and it
runs Klipper again.

Moving a board from Klipper, its backup and its restore have not yet been
tested on a real board, so keep a Klipper image at hand.

If the mainboard is the CAN adapter, flash it first. Set up the CAN
interface again ([A mainboard as the CAN adapter](03j-can-adapter.md)),
and then flash the toolhead. Set the interface and the toolhead's
`bitrate=` to the rate that the toolhead's Katapult was built for, which
is the rate you used with Klipper. At another rate the toolhead is not
found.

A board without Katapult cannot be backed up. Its way back is a Klipper
image that you flash yourself, and the old `klipper.bin` may no longer
fit: Katapult takes the place of the old bootloader, and the firmware
after it may have to start at another address. Check that you can build
Klipper for Katapult's start address before you replace the bootloader.

## The first start

Turn the service on, and let it run when you are logged out:

```sh
systemctl --user enable --now kiseki
sudo loginctl enable-linger $USER
```

If you did not install the service in step 2, run the installer again and
answer yes. Without the second command Kiseki stops when you log out, also
during a print.

Then go through these checks in order.

1. `ks status` shows every board as connected.
2. `ks temps` shows room temperature on every sensor.
3. `ks endstops`, once for each switch while you press it, shows
   `TRIGGERED` for that switch only.
4. Each motor turns the right way. Put the toolhead in the middle of its
   travel by hand and turn the motors on with `ks enable`. Then move each
   axis a little with `ks force-move x=5`, `y=5` and `z=5`. The nozzle
   must move right, back, and away from the bed. If it does not, change
   the config as [below](#when-a-motor-turns-the-wrong-way).
5. `ks home x`, then `ks home y`. Be ready to stop with `ks estop`.
6. Heat the hotend to 100 °C and the bed to 50 °C, one after the other,
   and compare with a thermometer.
7. The probe reads what it should. Its page under
   [Sensors](19-sensors.md) says how to check it. Calibrate an eddy probe
   now, with the bed at printing temperature.
8. `ks home z`, again ready with `ks estop`.
9. Heat the hotend to printing temperature, mark the filament, extrude
   100 mm and measure, as you would after any change to an extruder.

### When a motor turns the wrong way

On a cartesian printer, add `invert-direction` to the axis's `stepper`, or
remove it if it is there. On a CoreXY printer both belt motors move
together, so look at what the toolhead does:

| `force-move x=5` moves the toolhead | `force-move y=5` moves it | change |
|---|---|---|
| left | forward | the direction of both `a` and `b` |
| back | right | the direction of `b` |
| forward | left | the direction of `a` |
| right | forward | exchange the steppers named in `a` and `b` |
| left | back | exchange them, and change the direction of both |
| back or forward | left or right, in a pair that is not above | exchange them and try again |

`ks reload` puts the change in force and releases the motors, so run
`ks enable` before you try again.

## Calibration values

| value | carries over? |
|---|---|
| rotation distances | Yes. Divide by the gear ratio where there is one. |
| motor currents | Yes. |
| pressure advance | Yes, as a starting point. Print the [tower](12-macros.md#pressure-advance-tower) to confirm it. |
| input shaper | The frequency, yes. Kiseki has `zv`, `mzv` and `zvd`; for another type, take `mzv` or `zvd` and [measure again](19e-accelerometer.md). |
| sensorless homing threshold | As a starting point, at the same speed and current. [Tune it again](19d-sensorless-homing.md#finding-the-threshold). |
| probe `z_offset` | For a switch probe, as `position`; check the first layer. For an eddy probe or a load cell it is not used. |
| eddy probe calibration | No. [Calibrate again](19a-eddy-probe.md#calibrating-the-eddy-probe). |
| PID values | No. [Measure them again](09-calibration.md#pid-instead-of-a-model). |
| bed mesh | No. Kiseki keeps no mesh: measure one at the start of each print. |

There is no `SAVE_CONFIG`. The eddy probe's calibration and the load
cell's delay are saved by themselves in a
[file beside your config](03d-your-own-printers-file.md#saved-data). Every
other result is printed as a line that you paste into the config.

## Slicer and macros

Keep the slicer on its Klipper G-code flavour. Turn off "emit machine
limits to G-code", and see [Slicer settings](11-supported-gcode.md#slicer-settings)
for the rest.

**An unknown command stops the print.** Klipper reports one and goes on.
Kiseki stops, so that nothing that matters is skipped, except for a short
list of harmless commands such as `M117` and `M73`. Try your files on the
simulator first.
[The unknown-command policy](11-supported-gcode.md#everything-else-the-unknown-command-policy)
says how to have named commands ignored.

### Rewriting a macro

Kiseki's macros do the same job in another language. A start macro in
`printer.cfg`:

```ini
[gcode_macro PRINT_START]
gcode:
  {% set BED = params.BED|default(60)|float %}
  {% set EXTRUDER = params.EXTRUDER|default(200)|float %}
  M140 S{BED}
  G28
  {% if BED > 0 %}
    M190 S{BED}
  {% endif %}
  BED_MESH_CALIBRATE ADAPTIVE=1
  M109 S{EXTRUDER}
```

The same macro in Kiseki:

```kdl
gcode-macro "PRINT_START" {
    description "Heat, home and measure the bed"
    param "BED" type="number" default=60 min=0 max=110
    param "EXTRUDER" type="number" default=200 min=0 max=260
    gcode """
        M140 S{BED}
        G28
        IF {BED > 0}
            M190 S{BED}
        END
        BED_MESH_CALIBRATE ADAPTIVE=1
        M109 S{EXTRUDER}
        """
}
```

The call in the slicer stays the same:
`PRINT_START BED=60 EXTRUDER=215`.

| Klipper | Kiseki |
|---|---|
| `params.NAME` with `default` and `float` | A declared `param` with a type, a default and limits. An unknown parameter is refused. |
| `{% set x = ... %}` | `LET x={...}` |
| `{% if %}`, `{% elif %}`, `{% else %}`, `{% endif %}` | `IF {...}`, `ELSEIF {...}`, `ELSE`, `END` |
| `{% for %}` | `WHILE {...}` with a counter |
| `printer.toolhead.position.z`, `printer.heater_bed.temperature` | The same idea with other names: `printer.toolhead.position.z`, `printer.heaters.bed.temp`. `ks model list` shows them all. |
| `action_respond_info(...)` | `ECHO text` |
| `action_raise_error(...)` | `ABORT text` |
| `SAVE_GCODE_STATE`, `RESTORE_GCODE_STATE` | Not needed for `G90`/`G91` and `M82`/`M83`: a macro restores them when it ends. |
| `rename_existing` | Not available. A macro cannot take the name of a built-in command. |
| `SET_GCODE_VARIABLE`, `[save_variables]`, `[delayed_gcode]` | Not available. |

One difference in behaviour matters. Klipper works out a whole macro
before its first line runs. Kiseki works out each line when it gets
there, so a test after `G28` sees the result of the homing.

Every macro is checked when the config loads. A misspelt command in a
macro is reported by `ks-printer check`, not in the middle of a print.
[Macros](12-macros.md) describes the whole language.

## Commands

Most G-code is the same. These commands are different:

| Klipper | Kiseki |
|---|---|
| `M112` | `ks estop`, or the stop button of a front end. Typed on Kiseki's own console, `M112` is refused and **stops nothing**. |
| `FIRMWARE_RESTART` | `ks recover` after a fault or an emergency stop |
| `RESTART` | `ks reload` |
| `STATUS` | `ks status` |
| `QUERY_ENDSTOPS` | `ks endstops` |
| `SAVE_CONFIG` | none; see [Calibration values](#calibration-values) |
| `PAUSE`, `RESUME`, `CANCEL_PRINT` | `ks pause`, `ks resume`, `ks cancel`. A print file cannot pause itself. |
| `SDCARD_PRINT_FILE` | `ks print NAME` |
| `SET_FAN_SPEED FAN= SPEED=` | `SET_FAN FAN= SPEED=` |
| `TEMPERATURE_WAIT SENSOR=heater_bed` | `TEMPERATURE_WAIT HEATER=bed` |
| `PID_CALIBRATE` | `ks heater calibrate NAME TARGET --pid` |
| `PROBE` | `ks probe-at X Y` |
| `PROBE_CALIBRATE`, `Z_OFFSET_APPLY_PROBE` | [Setting the trigger height](19c-endstops-and-switch-probes.md#setting-the-trigger-height) |
| `PROBE_EDDY_CURRENT_CALIBRATE` | `ks eddy start`, then `ks eddy accept` |
| `BED_MESH_PROFILE`, `BED_MESH_CALIBRATE PROFILE=` | none: Kiseki keeps one mesh, until Z homes again |
| `TEST_RESONANCES`, `SHAPER_CALIBRATE` | `ks resonance measure x`, then `y` |
| `ACCELEROMETER_QUERY` | `ks accel record NAME` |
| `SET_INPUT_SHAPER SHAPER_FREQ_X=` | `SET_INPUT_SHAPER AXIS=X FREQUENCY=` |
| `SET_PRESSURE_ADVANCE EXTRUDER= ADVANCE=` | the same without `EXTRUDER=` |
| `SET_RETRACTION` | none; change the config |
| `SET_TMC_CURRENT` | none; change `run-current` in the config |
| `FORCE_MOVE STEPPER= DISTANCE= VELOCITY=` | `FORCE_MOVE X= SPEED=`, for an axis and not for one motor |
| `SET_KINEMATIC_POSITION` | none; use `FORCE_MOVE` to move an axis that is not homed |
| `TUNING_TOWER` | the tower macros in [Macros](12-macros.md#pressure-advance-tower) |

`G28`, `Z_TILT_ADJUST`, `BED_MESH_CALIBRATE`, `BED_MESH_CLEAR`,
`SET_GCODE_OFFSET`, `SET_VELOCITY_LIMIT`, `SET_HEATER_TEMPERATURE`,
`TURN_OFF_HEATERS`, `SET_LED` and `EXCLUDE_OBJECT` keep their names.
[Supported G-code](11-supported-gcode.md) lists every command and its
parameters.

## Things that behave differently

* **Motors stay on.** Kiseki has no idle timeout unless you set
  [`idle-timeout`](03e-devices-and-links.md#releasing-an-idle-printer).
* **`G28` turns the motors on** if they are released.
* **A failed homing unhomes every axis**, not only the one that failed.
* **An emergency stop outlasts a restart.** Only `ks recover` clears it.
* **`SET_VELOCITY_LIMIT` cannot go above the config.** Put the highest
  speed and acceleration you want to use in the config.
* **A change of a board's options needs a new firmware image.** That is
  so when you add a sensor, a bus or a driver module. Kiseki refuses to
  start with an image that does not fit the config, and says which board
  to flash.

## Fluidd and Mainsail

You can keep using them. `ks-moonraker` takes the place of Moonraker on
the same port, 7125, so stop Moonraker first. It also translates
`PAUSE`, `RESUME`, `CANCEL_PRINT`, `M112`, `RESTART` and
`FIRMWARE_RESTART` from the front end's buttons.
[Fluidd and Mainsail](16-moonraker-shim.md) says how to run it and what
does not work. It has not yet been tried with a real front end.

Kiseki also has a [web interface](07-web-interface.md) and a
[touchscreen interface](17-touchscreen-interface.md) of its own.

## Going back to Klipper

1. Stop Kiseki and keep it from starting again:

   ```sh
   systemctl --user disable --now kiseki
   ```

2. Write the old firmware back. This restores the newest backup that
   `ks-fw flash` made of each board, in the right order:

   ```sh
   ks-fw restore --dry-run     # shows the plan and touches nothing
   ks-fw restore
   ```

   The run leaves out a backup of a board that you had put into Katapult
   by hand, such as a CAN adapter, and says so. Restore that one last, by
   its file, from the directory `printer/backups/` beside your config:

   ```sh
   ks-fw restore <file>.backup.kdl --device main
   ```

   [Restoring a backup](05-flashing.md#restoring-a-backup) has the
   details. A board without a backup is skipped: flash it with your own
   Klipper image.

3. Start Klipper again:

   ```sh
   sudo systemctl enable --now klipper moonraker
   ```

   If you changed the CAN interface's setup for Kiseki, put back the one
   you used with Klipper first.

Kiseki never touched your `printer.cfg`.
