# 13d. Sensorless homing

*Sensorless homing* finds the end of an axis without a switch. The axis
moves until the carriage meets the end of its travel, and the stepper
driver reports that the motor has stalled. Kiseki takes that report as
the endstop.

It works on X, Y and Z, but it cannot measure the bed.

## What you need

* A TMC2209 driver on a motor of the axis. A TMC5160 cannot do it.
* A board that connects the driver's stall output, usually labelled
  DIAG, to the chip. Often this is a jumper that you fit.
* An axis whose end can take a light knock.

## Setting it up

```kdl
device "main" board="btt-octopus-v1.1-h723" { link "usb" id="..."; jumper "MOTOR0-DIAG" on; }
axis "x" {
    position-min 0
    position-max 300
    endstop stall="belt-a" threshold=80 current=0.4
    homing { direction "max"; speed 50; retract 5; }
}
```

| part | meaning |
|---|---|
| `jumper "..." on` | States that the DIAG jumper is fitted. The board file lists the names ([Jumpers](03e-devices-and-links.md#jumpers)). |
| `stall=` | The stepper whose driver reports the stall. |
| `threshold=` | The sensitivity, 1 to 255. Higher is more sensitive: it stops earlier and more easily by mistake. |
| `current=` | Optional: the motor current while homing, in amperes. A lower current softens the knock. It applies to every motor of the axis, both belt motors on a CoreXY printer, and may not exceed `run-current`. |

Leave `second-speed` out: sensorless homing makes one approach only. The
motor must turn at least once a second at the homing `speed`, which is
40 mm/s with a rotation distance of 40.

On a CoreXY printer X and Y each name one of the two belt motors, and not
the same one.

## Finding the threshold

The right threshold depends on the motor, the speed and the current, so
set `speed` and `current` first and tune afterwards.

1. Put a value such as 80 in the config and start the printer.
2. Move the carriage by hand to the middle of the axis, then turn the motors
   on with `M17`.
3. In the web interface's Console panel, or in `ks console`, run the tuning
   command with a distance that stays well inside the free travel. A
   negative distance moves the other way:

   ```text
   STALLGUARD_TUNE AXIS=X DISTANCE=80
   ```

   It moves the axis at the homing speed and current, prints the lowest,
   highest and mean stall readings, and suggests a `threshold`: a quarter
   of the lowest reading.
4. Put the suggested value in the config, reload it (**Reload config** in
   the Machine panel, or `ks reload`), and home a few times.
5. If the axis stops before the end, lower the threshold. If it pushes
   against the end, raise it.

Every motor of the axis must be on the same board as the driver's stall
input, or the tuning is refused.

`DISTANCE=` is required while the axis is not homed, because Kiseki does
not know where the carriage is. On a homed axis you may leave it out, and
the move is half the length of the axis. The axis is unhomed afterwards.

> **Warning:** Do not choose a distance that reaches the end of the axis.
> With a low threshold the carriage can grind there, and the readings
> mean nothing.

## Commands

| command | what it does |
|---|---|
| `STALLGUARD_TUNE AXIS=X DISTANCE=<mm>` | Moves one axis, records its stall readings and suggests a threshold. |
| `G28`, `ks home` | Homes the axes. |

## When something goes wrong

| what you see | what to do |
|---|---|
| The axis stops at once or half way | The threshold is too high, or the axis is hard to move. Check the belt and the rails, then lower the threshold. |
| The tuning gives no suggestion because the stall "fired" | The carriage reached an end, or the present threshold stops it in free travel. Move it away from the ends by hand, lower the threshold and run again over a short distance. |
| The tuning says "too few or too low readings" | Use a longer `DISTANCE` or a higher homing `speed`, and check that `stall=` names the right motor. |
| The motor grinds at the end of the axis | The threshold is too low, or the DIAG jumper is missing. |
| Homing works cold and fails later | Tune again with the motors warm. |
| The position after homing varies | Home at a constant `speed` and `current`, and make sure the end is hard, not a cable or a soft bumper. |
| The config is refused because of the homing speed | The motor would turn too slowly to report a stall. Raise `speed`. |
| The printer faults and asks for a `reload` after homing | A driver could not be set back to its normal current. Check the driver's supply, then `ks recover` and `ks reload`. |
