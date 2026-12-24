# 3d. Your own printer's file

This page is about the files themselves: the printer configs that come
with Kiseki, the file you keep for your own printer, how one config
builds on another, where calibration results are saved, and how to check
a config before you use it. Read
[Boards and printers](03-printer-configuration.md#boards-and-printers)
first.

## The configs that come with Kiseki

Kiseki comes with configs for these printers:

| file | machine |
|---|---|
| `configs/printers/ender3-skr-mini-eddy.kdl` | A real Ender 3: an SKR Mini E3 V3.0, and a BTT Eddy USB as a second device that homes Z. [An example printer configuration](03c-example-printer.md) goes through it. |
| `configs/printers/ender3-skr-mini-test-fixture.kdl` | An Ender 3 style printer with an SKR Mini E3 V3.0 and an eddy probe wired to the SKR. No real printer is built this way; it is the config to try things on, and many of the snippets in this chapter come from it. |
| `configs/printers/trident-manta-ebb36.kdl` | A real Voron Trident: a Manta M8P V2.0 on USB with three Z motors, an EBB36 toolhead on CAN with the Z probe, sensorless homing on X and Y. |
| `configs/printers/trident-manta-ebb36-precise-ring.kdl` | The same Trident with the `precise-ring` step output on its mainboard, which drives the three Z motors as a motor group. |
| `configs/printers/sovol-sv06-ace.kdl` | A Sovol SV06 ACE. |
| `configs/printers/sovol-zero.kdl` | A real Sovol Zero. Its main board is on USB and is also the host's CAN interface; the toolhead board is on CAN with the hotend, the X endstop, an accelerometer and the eddy probe that homes Z. |

The configs in `configs/sim/` describe machines that exist only on the
simulator. They show features the real configs do not use:

| file | machine |
|---|---|
| `configs/sim/trident-manta-extras.kdl` | The Trident with extra fans, sensors and a case light. |
| `configs/sim/trident-eddy.kdl` | The Trident with an eddy probe on the EBB36 as its Z endstop, for Z tilt with an eddy probe. |
| `configs/sim/corexy-4z-ebb36.kdl` | A CoreXY printer with four Z motors and an EBB36 toolhead. |
| `configs/sim/sovol-zero-sim.kdl` | A fast CoreXY printer (1200 mm/s). |

Values that you must check on your own machine before the first run are
marked `VERIFY` in the files.

## Your printer's file

Keep your printer's config in a file of its own that includes the
example closest to it, and write there only what differs. The directory
`configs/machines/` holds three such files: `deadender.kdl` (an Ender 3),
`bigfoot.kdl` (a Trident) and `crankyfrank.kdl` (a Sovol Zero). Each
includes a config from `configs/printers/` and gives the values that
belong to one machine, such as device ids, probe offsets and the Z homing
position:

```kdl
format-version 1
include "../printers/trident-manta-ebb36.kdl"
axis "z" {
    homing { position -0.2; }
}
```

The `axis "z"` node here merges into the included one. It changes the
homing position and leaves every other value of the axis as it was.

With a [release package](14d-installer.md#release-packages) installed, your
printer's file is `~/.config/kiseki/printer.kdl`. Every program reads that
file when you give it no `--config`, and the installer creates it empty. The
programs of a package also find the package's own configs and board files by
themselves, so your file names a shipped config by its path inside the
package's `configs/` directory:

```kdl
format-version 1
include "printers/sovol-zero.kdl"
device "main" { link "usb" id="my-board-id"; }
```

Your file lives outside the package, so an upgrade never touches it.
Until it describes a printer, `ks-printer check` says "no printer is
configured yet".
[Which printer config](06-running-kiseki.md#which-printer-config) gives
the order in which the programs look for the file.

For a printer that no shipped config comes close to, write the whole
config in your file.
[An example printer configuration](03c-example-printer.md) is the
pattern, and the [overview](03a-configuration-overview.md) lists the
nodes it needs.

## Sharing settings between configs

A config can begin with `include` lines. The nodes of the including file
then merge into the included ones, so a variant of a printer is a small
file on top of a shared one:

```kdl
format-version 1
include "../printers/trident-manta-ebb36.kdl"
device "main" { link "usb" id="trident-manta"; }
axis "z" {
    homing { position -0.25; }
}
remove bed-mesh
```

The rules, in short:

* A node merges into an included node of the same type and name: its
  properties replace the included ones key by key, and its children
  merge in the same way. A one-line child such as `link` or `endstop`
  replaces the included line whole.
* A `gcode-macro` does not merge. Written again, it replaces the earlier
  one whole, or wraps it
  ([Overriding a command or a macro](12-macros.md#overriding-a-command-or-a-macro)).
* `remove <type> [<name>]` takes a node out, at the top level or inside
  another node, as `axis "z" { remove probe-offset }`.
* A property cannot be removed on its own. To drop an included
  `eddy-probe "probe" from=...`, write `remove eddy-probe "probe"` and
  then the new node.
* The same node may be written twice in one file. The later one merges
  into the earlier in the same way.
* An included file is looked for beside the including file, then in each
  `--include-dir DIR`, then in the directory above the including file's
  if that is Kiseki's own `configs/` (it holds `boards/`, `macros/`,
  `machines/` and `printers/`), and last, for a program run from a release
  package or a `deploy.sh` tree, in that tree's `configs/`.
* Each file may be included once in a config. When two of your files
  both include `common.kdl`, the second include is an error: include it
  from one place only.
* The daemon reads at most 128 files and 8 MiB for one config, its
  includes and boards together.
* Errors name the file and line that wrote the value, also when it came
  from an included file.

The rules in full are under "Board and include search" in
[`docs/config.md`](../config.md).

To see what the files add up to, `ks-printer check --effective` prints
the merged config, each line with the file and line that wrote it:

```text
$ ks-printer check --config configs/machines/crankyfrank.kdl --effective
...
kinematics "corexy" {  // ../printers/sovol-zero.kdl:64
    max-velocity 250  // crankyfrank.kdl:56
    max-accel 15000  // crankyfrank.kdl:57
    square-corner-velocity 5  // ../printers/sovol-zero.kdl:67
...
```

The output is itself a config: saved beside the original, it loads to
the same printer. `ks-device board check --effective FILE` does the same
for a board file and the board files it is based on.

## Saved data

Calibration results are kept in a third file, the *saved data*, which
Kiseki writes beside your top file: `deadender.kdl` gets
`deadender.saved-data.kdl`. You never have to edit it.

The saved data is loaded last, after the file and all its includes, so
its values win. Each result records the settings it was measured with.
When you change one of those settings in the config, the result is set
aside with a warning, and you calibrate again.

The eddy probe's calibration, the load cell's delay, a heater's model or
PID gains and an applied input shaper are saved this way. A heater's
`control` or an axis' `input-shaper` that you later change in your own
file has no effect while the saved data holds one: delete that block from
the saved data first, then run `ks reload`. `ks-printer check` and `ks
reload` print a note for each value of your files that the saved data
overrides, with the line of both. The
reference describes the file under "Saved data" in
[`docs/config.md`](../config.md).

## Checking a config

`ks-printer check` loads a config, checks it against its board files and
prints what it understood. It opens no device, so you can run it anywhere:

```sh
ks-printer check --config configs/printers/ender3-skr-mini-test-fixture.kdl
```

```text
printer configs/printers/ender3-skr-mini-test-fixture.kdl: Cartesian kinematics, max velocity 200 mm/s, max accel 2000 mm/s^2
  machine: release drivers after 600 s Faulted, no idle release, real-time relay priority requested
  device main: board btt-skr-mini-e3-v3.0 (hash 5177c7892f5dcbef), link usb (USB device `replace-with-your-id`), host-loss timeout 5 s, image build hash 015c094417ce0e64
    board file: configs/printers/../boards/btt-skr-mini-e3-v3.0.board.kdl
  stepper stepper-x (x): main:X (motor 0), 80.000 usteps/mm, TMC2209 0.58 A
  ...
  axis X: 0..235 mm, max 200 mm/s, 2000 mm/s^2, endstop main:X-STOP (input 0) trigger high pull none (board default), homes Min at 0 (50 mm/s then 5 mm/s, retract 5 mm)
  ...
  heater hotend: main:HE0 (heater 1), sensor main:TH0 (ADC 0) ntc-100k-3950 on 4700 Ω pull-up, 0..275 °C, bang-bang ±2 °C, 0.41 °C/code at max-temp
  ...
```

Read the summary line by line against your machine. It shows the values
Kiseki will use, including the defaults you did not write: the steps per
millimetre of each stepper, the endstop's polarity, the heater's
temperature resolution.

The exit status is 0 when the config loads and 1 when it has errors. An
error gives the file, line and column, and a suggestion where it can:

```text
bad.kdl:43:5: error: unknown node `rotation-distanc` in `stepper`
  help: did you mean `rotation-distance`? `stepper` children are: rotation-distance, full-steps-per-rotation, ...
bad.kdl:88:13: error: endstop `main:HE0`: `HE0` is a heater, not an input
  help: usable inputs on board `btt-skr-mini-e3-v3.0`: X-STOP, Y-STOP, Z-STOP, ...
bad.kdl:195:1: error: heater `hotend`: max-target 290 must be strictly below max-temp 275
```

Warnings, such as the note that a beta-only thermistor model is
inexact at high temperatures, do not stop the load.

Some things can be checked only when the printer is brought up: that a
device with the configured id is present, that it runs firmware built for
this config, that every motor and input exists, and that each stepper
driver answers.

## Where board files are found

A config names a board by its id, `board="btt-skr-mini-e3-v3.0"`, and the
board file is `<id>.board.kdl`. It is looked for in this order:

1. each `--board-dir DIR`, in the order given;
2. the config's own directory;
3. `boards/` beside the config, then `../boards/`;
4. for a program run from a release package or a `deploy.sh` tree, that
   tree's `configs/boards/`.

The configs in `configs/printers/` therefore find `configs/boards/` by
themselves, and so does any config used with a release package or a
deploy. A config kept outside a checkout, used with programs built in that checkout, needs
`--board-dir <repo>/configs/boards`. `ks-printer check` prints where it
found each board file.

[An example board configuration](03b-example-board.md) explains what a
board file contains and lists the boards that come with Kiseki.
