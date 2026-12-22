# 3i. Other settings

This page describes the top-level nodes that the other pages of the
chapter do not: `gcode-offset`, `exclude-object`, `gcode-macro`,
`accelerometer` with `resonance-test`, `stepper-mirror` and `plugin`.
Every one of them is optional, and most printers start without any.

## Live G-code offset

```kdl
gcode-offset { max-change 0.5; }
```

`max-change` is the largest change, in mm, that one `SET_GCODE_OFFSET`
or `ks offset` may make to one axis. The default is 0.5 mm, which holds
without the node.

## Excluding an object

```kdl
exclude-object { retraction-correction #true; }
```

When a print skips an
[excluded object](11-supported-gcode.md#object-labels-and-excluding-an-object),
Kiseki replays the file's retractions around the skipped part, so that
the filament ends up retracted or not, as the file expects. This is the
default, with or without the node.

`retraction-correction #false` turns the replay off for the retractions
inside the skipped object. Leave it on unless the replay misbehaves with
your slicer's output. Without it, a missing unretraction under-extrudes
the start of the next object, a missing retraction oozes during the
travel, and a mismatch repeated on every layer can move the filament a
little further each time until the print fails.

## Macros

```kdl
gcode-macro "PARK" {
    description "Lift the nozzle and move it to the back left corner"
    gcode """
        G91
        G1 Z10 F600
        G90
        G1 X10 Y200 F6000
        """
}
```

A `gcode-macro` defines a G-code command of your own. Its name is in
upper case, and its body is G-code with expressions, variables and
control lines. Kiseki checks every macro when the config loads, so a
misspelt command or a wrong parameter in a body is an error of the
config. Chapter 12, [Macros](12-macros.md), explains them in full.

A long body can live in a file of its own, with
`gcode file="park.gcode"`, relative to the config file.

## Accelerometer and resonance test

An accelerometer on the toolhead lets Kiseki measure the frequencies
that input shaping needs. Three nodes declare it:

```kdl
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "toolhead" from="tool:ADXL345" bus="accel"
resonance-test {
    accel "toolhead" axes="x y"
    max-accel 6000
}
```

`accelerometer` takes a sensor that the board file describes, with
`from=`, on an [SPI bus](03e-devices-and-links.md#buses) that the config
declares. The sensor is an ADXL345 or a LIS2DW12, on a board with an
STM32G0 or STM32F103 chip, or
[on the printer's own computer](03e-devices-and-links.md#a-sensor-on-the-printers-own-computer).
A device takes one accelerometer.

`resonance-test` says which sensor measures which axis, and bounds the
test: `max-accel` is the strongest shake it may use, `frequency-range`
the band it sweeps (5 to 130 Hz by default), and `sample-rate` the
sensor's rate (1600 Hz by default).

The firmware of the sensor's board must be built with the accelerometer,
which `ks-fw` does when the config has the node.
[Measuring resonances](09-calibration.md#measuring-resonances) explains
how to run the test and read its result.

## Mirror pins for a logic analyser

```kdl
stepper-mirror {
    stepper "stepper-x" step="main:EXP1.4" dir="main:EXP1.5"
}
```

`stepper-mirror` copies the STEP and DIR signals of steppers to spare
header pins, where a logic analyser can record them. It is a tool for
examining step timing, and a printer does not need it. The pins a mirror
may use depend on the board; "Analyser mirror pins" in
[`docs/config.md`](../config.md) gives the rules.

## Plugins

```kdl
plugin "shaketune" path="~/kiseki-plugins/shaketune" {
    results-to-keep 20
}
```

A `plugin` node names a plugin's directory and sets the options that the
plugin declares. Kiseki reads the plugin's description, checks the config
and the macros against it, and starts the plugin's program. A plugin can
move the machine and runs as the same user as Kiseki, with all of Kiseki's
environment variables, so install only one that you trust. Plugins written in Python do not run yet.
Plugin programs and motion stages run on Linux only.

Some plugins also contain a motion stage, a library that corrects the
position of a motor while the printer prints. It runs inside Kiseki itself,
so a crash in it ends Kiseki and stops the print.

`ks-printer check` says for each plugin whether its program can be started
and whether the libraries of its motion stages are there.
A program that stops by itself is started again, up to five times within
10 minutes. After that, correct what the event log reports and reload the
config. [Writing a plugin](18-writing-a-plugin.md) shows how to make one,
and "Plugins" in [`docs/config.md`](../config.md#plugins) has every detail
of the files.
