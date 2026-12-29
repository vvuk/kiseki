# Eddy probe: tap

Status: partly built (section 8). The eddy probe as it is today is described in
[eddy-probe.md](../eddy-probe.md), the load cell, whose contact descents
this builds on, in [load-cell.md](../load-cell.md), and the triggered
moves in [triggered-stops.md](../triggered-stops.md).

An eddy probe measures the height of its coil over a metal bed. Its
readings drift with temperature, and they say nothing about where the
nozzle's tip is. A *tap* presses the nozzle lightly onto the bed and finds
the contact from the coil's signal: while the nozzle rests on the bed the
toolhead comes no closer, although the Z motors keep turning. The probe
then has two methods, and the command chooses one:

* **scan**: the height is read with the coil above the bed. This is
  everything the probe does today.
* **tap**: the nozzle touches the bed.

## 1. What is decided

* The parameter is `METHOD`, as in `BED_MESH_CALIBRATE METHOD=scan`.
* `G28` always scans. Homing with a tap is `HOME_AXIS Z METHOD=tap`.
* A homing tap happens at the Z homing spot (where the nozzle stands when Z
  homes by scan), moved by a random distance
  up to a configured limit, so that the nozzle does not press the same
  place of the build plate each time.
* `PROBE` leaves its result in the `printer` object.
* A tap is refused while the hotend is above a configurable temperature,
  150 °C by default.
* After a homing tap the sensor's readings are corrected against the
  height the tap found. A stored curve of drift against temperature is
  not wanted.

## 2. Commands

| command | effect |
|---|---|
| `HOME_AXIS X`, `Y` or `Z`, with `METHOD=scan` or `METHOD=tap` for Z | Home the one axis. `METHOD` is refused for X and Y. Without it Z homes as `G28 Z` does. |
| `PROBE`, with `X=`, `Y=`, `METHOD=` | Measure the bed at one point, by default under the nozzle, and report the height. Changes no reference. |
| `Z_TILT_ADJUST METHOD=`, `QUAD_GANTRY_LEVEL METHOD=` | Measure every point with that method. |
| `BED_MESH_CALIBRATE METHOD=scan`, `static` or `tap` | `scan` and `static` as today: each row in one move, or a stop at each point. `tap` touches down at each point. |

Everywhere the default stays what it is today. `METHOD=tap` is refused,
before anything moves, on a printer without an `eddy-probe` that has a
`tap` block.

Built: [eddy-probe.md](../eddy-probe.md) "Tap", "Probing by tap". `probe.at`
in the API has the same `method`.

### The result of a probe

Built. `probes.<name>` has `last`, for every kind of probe. It is `null` until
the first `PROBE` or `probe.at`, and again whenever Z loses its reference
or gets another one, because the height belongs to that reference.

| field | meaning |
|---|---|
| `x`, `y` | the measured point of the bed, mm |
| `z` | the height of the bed there, mm, as the command reports it |
| `spread` | the largest difference between the readings used, mm |
| `samples` | how many readings were used |
| `method` | `scan`, `tap`, or `touch` for a switch or a load cell |

A macro reads it as `printer.probes.<name>.last.z`. The statement after a
`PROBE` sees that `PROBE`'s result. A failed probe sets `last` to `null`,
so that a macro never acts on the previous height. The points of a mesh,
a Z tilt or a gantry level do not touch it.

## 3. Configuration

```kdl
axis "z" {
    homing {
        xy-position 117.5 117.5
        random-distance 5
    }
}

eddy-probe "probe" {
    tap {
        speed 3
        lift-speed 1
        start-height 3
        max-press 0.25
        sensitivity 800
        samples 3
        max-samples 5
        tolerance 0.02
        adjust 0
        max-nozzle-temperature 150
    }
}
```

Built: [config.md](../config.md) "Tap", which also has `arm-height`.

`tap` turns the method on; every setting in it has a default.

* `sensitivity`: the fall of the filtered signal that counts as the
  contact, in Hz (section 5).
* `max-press`: how far below the expected contact a tap may go.
* `tolerance`: how far apart the `samples` taps used may lie. A run takes
  up to `max-samples` taps until that many agree, and uses their mean.
* `adjust`: added to the contact height. With soft contact the fit finds
  a height slightly below the first touch, by the same amount each time.
* `max-nozzle-temperature`: compared with both the hotend's reading and
  its target.

`random-distance` is in mm, 0 by default. Each run of `HOME_AXIS Z
METHOD=tap` draws one point, evenly over the disc of that radius about the
homing spot, and does all its taps there: different points would add the
bed's slope to their spread. Scan homing touches nothing and stays at the
spot. When the config loads, the whole disc must lie where both the
nozzle and the coil can reach. The daemon seeds the generator from the
system; a test or a simulated printer gives a fixed seed.

The tapped point is Z 0, so it becomes the reference bed point: the bed
mesh reads its zero there.

## 4. The tap

Built: [eddy-probe.md](../eddy-probe.md) "Tap".

1. **Checks.** X and Y homed, the probe calibrated, the hotend cool
   enough. A Z that is not homed is homed by scan first.
2. **Approach.** The coil reads the bed at the point, and the start height
   counts from there. The start then follows the bed that is there, also
   with a tilted bed or a drifted sensor.
3. **Descent.** One triggered move at `speed` toward `max-press` below
   the expected contact, with the contact trigger armed.
4. **Lift.** The first millimetre at `lift-speed`, with every reading
   streamed, then at the retract speed back to the start height.
5. **Fit.** Each reading of the lift is placed at the Z position of its
   tick, as the load cell and the bed scan do. The contact is where the
   signal leaves its nearly flat part and begins to follow the free-air
   curve.
6. **Cross-check.** The descent's own readings must show a change of slope
   too, at a height that agrees with the contact the lift gave. Otherwise
   the tap is refused.

The lift gives the height because it runs at a constant, chosen speed
through the contact, whatever the trigger's delay was. The fit needs no
calibration. It is refused when the lift is too short, when too few
readings or too little travel lie in contact, when the two slopes are too
alike, when a reading lies far off the fit, or when the contact lies at
the edge of the searched range.

The cross-check is needed because the lift alone cannot prove a contact.
With 0.05 mm or more of lash in the Z drive, a lift in free air begins
with a flat signal and looks exactly like one that leaves the bed.
Repeated taps can then agree on the same wrong height.

The fit is `a + b (z - c)` below the contact `c` and `a + d (z - c) + e
(z - c)^2` above it. It lives beside the load cell's contact fit in
`kiseki-host`, so that the load cell can use a lift as well.

A tap that fails lifts back to the start height before it reports. Only a
machine fault leaves Z where it stopped.

## 5. The contact trigger

Built: [eddy-probe.md](../eddy-probe.md) "Contact trigger". The tap does two
things with it:

* choose the reading it looks from, `from`: at a height the descent reaches
  at least 0.3 s after its start, and on the Sovol Zero below the height of
  its 6 MHz reading (`arm-height`);
* take a trigger that comes while the descent slows down as no contact.

## 6. The correction after a homing tap

Built: [eddy-probe.md](../eddy-probe.md) "Correction".

A bed mesh already ignores a constant error of the sensor, since it
subtracts a reading at the reference point. Drift also changes how much
the frequency moves per millimetre, and that error stays.

After a homing tap the coil therefore goes over the tapped point and reads
at three known heights around `scan-height`. An offset and a scale
that map the readings to those heights become the *correction*. It
applies to measured heights: `PROBE`, mesh, Z tilt, gantry level and the
probe's status. It does not apply to the homing trigger or the travel
guard, whose safety rests on the plain calibration.

A correction outside a plausible range is refused, and the homing fails.
It is dropped by a scan homing, a new calibration, the loss of Z's
reference and a restart. Levelling the bed homes Z by scan, so a print
starts in this order: level, tap, mesh.

## 7. Safety

| hazard | bound |
|---|---|
| the trigger does not fire | the move ends `max-press` below the expected contact |
| the expected contact is wrong because the sensor drifted | the approach uses the same drifted readings, so the first tap may press deeper by the drift; later taps expect the contact the first one found |
| the sensor fails or falls silent | the device stops the motors and faults |
| the host stalls | the move is of fixed length, and a relayed stop has its keepalive |
| the trigger fires early | the descent's readings show no change of slope at the height the lift gave, and the tap is refused (section 4). The lift fit does not catch this by itself: with Z lash, a lift in free air looks like a contact |
| a hot nozzle marks the build plate | refused above `max-nozzle-temperature` |
| filament on the nozzle | not detected; the height comes out too high. The guide says to clean the nozzle |

## 8. Stages

1. **Simulator and fit.** The simulated toolhead stops at the bed and
   flexes, seen by the eddy probe. The lift fit, tested on readings from
   that model. Built: `docs/eddy-probe.md`, "Lift-off fit" and
   "Simulator".
2. **Recordings.** Bounded touches on the Sovol Zero, with descent and lift
   recorded. They chose the trigger and the defaults in section 3. No other
   printer was recorded, so the 800 Hz are known to fit one coil only.
3. **Trigger.** Built.
4. **Homing.** The tap, `HOME_AXIS`, the `tap` block, `random-distance`
   and the reference point that follows the last homing. Built.
5. **Probing.** `PROBE` with `last`, and `METHOD` on the procedures. Built.
6. **Correction.** Built.
7. **Convenience.** Measuring the trigger's sensitivity and saving a live Z
   offset into `adjust`: built, in the daemon and `ks`. Not built: in the
   terminal UI, the touch screen and the web page, homing Z by tap, the tap's
   result, the correction, and these two actions.

`PROBE` and `last` for the present probes need none of the other stages.
