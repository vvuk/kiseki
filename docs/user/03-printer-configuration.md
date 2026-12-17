# 3. Printer configuration

This chapter explains how you describe a printer to Kiseki. It begins
with the two kinds of file involved, the board file and the printer
config, and what each of them says. The pages that follow list every
node of a config, walk through one board file and one printer config
line by line, and then take each part of a printer in turn. Read
[Getting started](01-getting-started.md) first; it shows a config in use
on the simulator.

The chapter teaches the files and tells you what each setting is for.
Every node and value, with its limits, is in the reference,
[`docs/config.md`](../config.md). The format of the board files is in
[`docs/board-definition.md`](../board-definition.md).

## The pages of this chapter

| page | what it covers |
|---|---|
| [Configuration overview](03a-configuration-overview.md) | every top-level node of a printer config and of a board file, in one table each, with a link to its description |
| [An example board configuration](03b-example-board.md) | the board file of the BTT SKR Mini E3 V3.0, section by section |
| [An example printer configuration](03c-example-printer.md) | the config of a real Ender 3 with two boards, section by section |
| [Your own printer's file](03d-your-own-printers-file.md) | the configs that come with Kiseki, your own file on top of one, saved data, checking a config |
| [Devices and links](03e-devices-and-links.md) | `device`, `link`, device ids, jumpers, buses, `machine` |
| [Motion](03f-motion.md) | `kinematics`, `stepper`, `extruder`, `axis`, endstops, homing, input shaping |
| [Heaters, fans and lights](03g-heaters-fans-and-lights.md) | `heater`, `fan`, `temperature-sensor`, `led`, `neopixel` |
| [Probes and bed levelling](03h-probes-and-bed-levelling.md) | `eddy-probe`, switch probes, `probing`, `bed-mesh`, `z-tilt` |
| [Other settings](03i-other-settings.md) | the G-code offset, excluded objects, macros, the accelerometer, plugins |
| [A mainboard as the CAN adapter](03j-can-adapter.md) | `bridge`, and setting up the CAN interface on the host |

If you are adding a new printer, read this page and the two examples,
and then keep the [overview](03a-configuration-overview.md) open while
you write.

## Boards and printers

Kiseki keeps two descriptions apart: what a controller board is, and
what a printer does with it.

A *board file* describes one kind of controller board. It says which
chip the board carries, which pin of the chip leads to which connector,
and what is soldered in between: the stepper drivers, the transistors
that switch the heaters, the pull-up resistors of the thermistor inputs.
It names everything as the board's own silkscreen does. The board file
for the BTT SKR Mini E3 V3.0 says that the connector labelled `XM` is a
stepper driver called `X`, on three named pins, and that `HE0` is a
heater output. It says nothing about the printer. The same file serves
every printer that contains that board.

A *printer config* describes one printer. It says which boards the
printer has and how the host reaches each of them, and then what is
plugged into each connector: a motor that moves the X axis 40 mm for
each turn, a 100 kΩ thermistor in the hotend, a switch that closes when
the bed reaches the top. It holds the printer's dimensions, its speed
and temperature limits, and its tuning. It refers to the board's
connectors by their names. It names a pin of the chip only in the rare
case where it must, and then only a pin that the board file describes.

A *device* joins the two. A device is one controller board that runs
Kiseki firmware and talks to the host: a mainboard, a toolhead board, a
probe on its own USB cable. The printer config declares each device,
gives it a name of your choosing and names its board file:

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="my-ender"
}
```

From that line on, the config refers to anything on that board as
`<device>:<name>`, where the name is the one the board file gives:

| reference | what it names |
|---|---|
| `main:X` | the stepper driver the board file calls `X` |
| `main:HE0` | the heater output `HE0` |
| `main:X-STOP` | the input `X-STOP` |
| `main:EXP1.4` | pin 4 of the header `EXP1` |
| `main:@PC14` | the chip's pin PC14, which must still be one that the board file describes |

A printer has one device or several, and two devices may use the same
board file: two identical toolhead boards are two devices, `tool0` and
`tool1`, with one board file between them.

```mermaid
flowchart LR
    B1["board file<br>btt-skr-mini-e3-v3.0"] --> P["printer config"]
    B2["board file<br>btt-eddy-usb"] --> P
    P --> H["ks-printer<br>the daemon"]:::host
    P --> F["ks-fw<br>one firmware image<br>for each device"]:::device
```

Every Kiseki program that works with a printer reads the printer config
and, through it, the board files: the daemon `ks-printer`, the firmware
tool `ks-fw` and the device tool `ks-device`. The firmware for each
board is built from the same two files, so they are the single
description of the machine.

### What goes in which file

The rule is short. A fact that is true of every copy of the board
belongs to the board file. A fact that depends on what you connected, or
on how you want the printer to behave, belongs to the printer config.

| subject | the board file says | the printer config says |
|---|---|---|
| the chip | its type, its crystal, its flash size and its bootloader | nothing, unless your board's bootloader or flash differs from the usual one |
| the connection to the host | which links the board has, and on which pins | which of them this printer uses, and the device id that picks out this board |
| a stepper driver | its STEP, DIR and ENABLE pins, and the driver chip and sense resistor if the driver is soldered on | the motor on it: its rotation distance, its current, its direction, and the axis it moves |
| a driver socket | that it is a socket, and its pins | which driver module is plugged into it |
| a heater output | its pin and polarity | the heater on it: its thermistor, its temperature limits, how it is controlled |
| a thermistor input | its pin and its pull-up resistor | the type of thermistor connected |
| an endstop input | its pin and the pull resistor on the board | which axis homes against it, and the level that means "pressed" |
| a jumper | that it exists, and what it connects | whether it is fitted on your board |
| a header | its pins | what you wired to them: a probe, an LED strip, a spare output |

### Who writes which file

You write the printer config. For a printer that Kiseki already knows,
that is a file of a few lines on top of the config that comes with
Kiseki; [Your own printer's file](03d-your-own-printers-file.md) shows
how. For a new printer you write the whole config, and
[An example printer configuration](03c-example-printer.md) is the
pattern to follow.

Board files come with Kiseki, in `configs/boards/`, and you seldom write
one. You need a new one only for a board that Kiseki does not have yet,
or for a board you have modified. A modified board is described by a
small file based on the original.
[An example board configuration](03b-example-board.md) explains how to
read a board file, which is worth doing even if you never write one: it
tells you the names your config can use.

## How the files are written

Both files are written in [KDL](https://kdl.dev), a small language of
named nodes. A *node* has a type, and may have arguments, properties and
a block of child nodes:

```kdl
stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    microsteps 16
    invert-direction #false
}
```

Here `stepper` is the node's type and `"stepper-x"` its argument, which
for most nodes is the name you give the thing. `motor="main:X"` is a
property. The three lines in braces are child nodes, each with one
argument. True and false are written `#true` and `#false`. A comment
starts with `//`. Several nodes fit on one line when a `;` separates
them:

```kdl
homing { direction "min"; speed 50; retract 5; }
```

Both kinds of file begin with `format-version 1`.

The loader is strict. A node or property it does not know is an error,
not something it skips, so a misspelt name never goes unnoticed. The
error gives the file, line and column, and suggests the name you
probably meant.

Units are millimetres, mm/s, mm/s², amperes, degrees Celsius and
seconds, unless a name says otherwise (`max-clock-uncertainty-us`,
`speed-khz`).

A name you give a node is not empty and contains no `.`, `:`, `@` or
`"`. All the named nodes of a printer config share one set of names: a
stepper and an axis cannot both be called `x`. That is why the example
configs call their steppers `stepper-x` and so on, and leave the letters
to the axes.
