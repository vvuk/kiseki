# 3g. Heaters, fans and lights

This page describes the nodes for everything a board switches or
measures that is not a motor: `heater`, `fan`, `temperature-sensor`,
`led` and `neopixel`. Read
[Boards and printers](03-printer-configuration.md#boards-and-printers)
first, and [Safety and limits](02-safety-and-limits.md) before you
connect a heater. The snippets come from
`configs/printers/ender3-skr-mini-test-fixture.kdl` unless the text says
otherwise.

## Heaters

```kdl
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "ntc-100k-3950"
    max-temp 275
    max-target 260
    min-temp 0
    control "bang-bang" { hysteresis 2; }
}
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "ntc-100k-3950"
    max-temp 120
    max-target 110
    control "bang-bang" { hysteresis 1; }
}
```

A heater joins a heater output and a thermistor input of one board.

### Temperature limits

`max-temp` is the temperature at which the device shuts the heater
down. `max-target` is the highest target Kiseki accepts, and must be
below `max-temp`. A reading below `min-temp` counts as a broken sensor.

The temperature below which Kiseki refuses to extrude is the
extruder's `min-extrude-temp`, in the toolhead; see
[Cold extrusion](03f-motion.md#cold-extrusion).

`max-power` caps the heater's duty, from 0 to 1. `pwm-period-ms` is the
period over which the heater is switched, 100 ms by default; a bed on a
mains relay wants 1000.

### Sensor types

`sensor-type` names the thermistor. It is a part name that Kiseki
knows, such as `ntc-100k-3950` or `epcos-b57560g104f`, or a model with
parameters: `"beta"`, `"steinhart-hart"` or `"points"`. A beta model is
exact only near its reference temperatures, and the check warns about
it. `"points"` takes three measured pairs of temperature and
resistance. The resistance may fall with temperature, as in a
thermistor, or rise with it, as in the RTD-like sensor of the Sovol
Zero's hotend. Above the highest point the readings are extrapolated,
and a `max-temp` above it gives a warning; check the readings up there
against a reference thermometer.

### Control

`control` is `"bang-bang"`, which switches the heater fully on and off
around the target, or `"model"`, which regulates from a model of the
heater. `ks heater calibrate` measures the model's parameters; see
[Heaters](09-calibration.md#heaters) in the calibration chapter.

### Which heater G-code sets

G-code addresses heaters by their role. `M104` and `M109` set the heater
the toolhead names ([The toolhead](03f-motion.md#the-toolhead)), whatever
its name. `M140` and `M190` set the bed: the heater named `bed`, or the
one marked `kind "bed"`. The `kind` node, `"hotend"`, `"bed"`,
`"chamber"` or `"other"`, also picks the safety limits a heater gets. The
toolhead's heater is a hotend without it, and a heater named `bed` or
`chamber` needs none. A hotend that no toolhead names loads with a
warning: only its name reaches it, not `M104`.

### Runaway rules

Both the host and the device watch every heater. One of their rules is
that a heater at full power must warm up: the host wants a bed to rise
at least `heating-rise` within `heating-window` (2 °C in 60 s by
default), and the device at least `device-rise` within `device-window`
(2 °C in 90 s). Close to the most it can reach at full power, a healthy
bed rises more slowly than that. An Ender-like bed held at 100 to
110 °C can therefore fault with "not heating", or the device's
`HeatingStalled`, although nothing is wrong, more so with the part fan
on. If that happens, keep `max-target` well below what the bed reaches at
full power, or ask for less rise per window:

```kdl
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "ntc-100k-3950"
    max-temp 120
    max-target 110
    control "bang-bang" { hysteresis 1; }
    runaway {
        heating-rise 1        // °C ...
        heating-window 60     // ... in 60 s: 1 °C/min instead of 2
        device-rise 1.5       // °C ...
        device-window 120     // ... in 120 s, the device's longest window
    }
}
```

The check refuses values too lenient to catch a fault. For a bed, the
shortest window it accepts for a rise is the longer of two times: 30 s
for each °C of the rise, or 30 s plus 15 s for each °C. A rise of 1 °C
therefore needs a window of at least 45 s, and a rise of 2 °C at least
60 s. A rise is at least 0.5 °C, and `device-window` is at most 120 s.
The error gives values that load. A slower rule costs time when something
is really wrong: a heater at full power whose reading does not follow,
because its thermistor came loose, is caught later. Keep the device's
rule the more lenient of the two, since it is the backstop, and relax
only the heater that needs it. Every `runaway` key and its bounds are
listed under "Heaters and fans" in [`docs/config.md`](../config.md).

## Fans

```kdl
fan "part" output="main:FAN0"
fan "hotend-fan" output="main:FAN1" {
    heater "hotend"
    on-above 50
}
```

A fan without a block is set by G-code, `M106` and `M107`. `M106`
without `P` sets the toolhead's `part-fan`; without one, `M106` needs
`P`. The second fan here follows the hotend: it runs whenever
the hotend is above 50 °C, and the device enforces that by itself.

A fan is one of four kinds, by what its block holds:

| node | what it is |
|---|---|
| `fan "f" output=...` | A fan set by `M106`. |
| `fan "f" output=... { heater "hotend"; on-above 50 }` | On while the heater is above 50 °C. `on-duty 0.6` holds it at 60 % instead of full speed; a higher `M106` still wins. |
| `fan "f" output=... { with-motors { duty 1.0; idle-duty 0; off-delay 30 } }` | On while the stepper drivers are enabled, and for `off-delay` seconds after. `steppers "..."` limits it to some steppers. |
| `fan "f" output=... { cool "bay" { target 45; min-temp 35; min-duty 0.3 } }` | Keeps a sensor below a target: off below `min-temp`, full speed at `target`. |

Any of them may have `max-power 0.8`, the most the fan is ever driven
at, on every path. Every duty you set or see is a fraction of it: 100 %
is `max-power`.

## Temperature sensors

```kdl
temperature-sensor "bay" sensor="main:T2" { sensor-type "ntc-100k-3950"; }
```

A `temperature-sensor` is a thermistor without a heater. It is shown
with the heaters' temperatures, a fan's `cool` can follow it, and a
macro can read it. `sensor-type` is written as for a heater.

## Lights

A single-colour light on a PWM output is an `led`:

```kdl
led "case" output="main:FAN3" { default 0; }
```

`SET_LED BRIGHTNESS=` sets it, and `default` is the brightness set when
the host connects. The board's own status LED is not a light of this
kind, and a config cannot use it.

A chain of WS2812B or SK6812 LEDs is a `neopixel`:

```kdl
neopixel "strip" output="main:Neopixel1" {
    count 10
    color-order "GRB"
    max-brightness 0.5
    default 0 0 0.2
}
```

`SET_LED RED= GREEN= BLUE=` sets it. `color-order` is `GRB`, `RGB`,
`GRBW` or `RGBW`. `max-brightness` caps every channel, and so the
current the chain draws. `default` is the colour set when the host
connects. A device holds up to 85 RGB or 64 RGBW LEDs. Addressable LEDs
work only on STM32G0 boards, such as the SKR Mini E3. The EBB36 is an
STM32G0 too, but its image has no room for the LED code within the
firmware's size budget.

## Limits of a device

A device has 4 PWM outputs, which its fans and single-colour LEDs share:
the first four `pwm-output` entries of its board file. A fan or LED on a
later output is refused when the config loads. A device also takes at
most 4 heaters and 4 thermistors.

A PWM output runs on hardware PWM when the board file gives it a timer
channel, as FAN0 to FAN2 of the SKR Mini E3 and FAN0 to FAN3 of the
Octopus H723 have; otherwise it runs on 100 Hz software PWM. Heaters
always use software PWM.
