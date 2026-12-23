# 4. Building firmware

This chapter explains how Kiseki makes the firmware for your boards. It
covers what an image is built from, how to build one for each device of
a printer, and the options that change it. Read
[Printer configuration](03-printer-configuration.md) first: every image
is built from a printer config.

Writing an image to a board is the subject of the next chapter,
[Flashing](05-flashing.md). Its `flash` command builds the image itself,
so you seldom need to build one alone. This chapter is for when you want
to see what will be built, keep an image, or change what goes into it.

## What an image is built from

A *firmware image* is the program that runs on one board. Kiseki builds
a separate image for every device of a printer, and each image is made
for that device alone. It is built from four things:

* The device's *board file*, which gives the chip, the pins and
  everything wired to them.
* The device's part of the *printer config*: its link and device id,
  the buses it must open, the drivers in its sockets, and the
  `firmware { }` node.
* The *build options* that the tool derives from those two. They are
  the facts the firmware needs at compile time, such as which pins carry
  the I2C bus of a probe.
* The firmware source code.

The tool that builds images is `ks-fw`. In a release package you run it
as `ks-fw`. In a checkout of the source you run it as `cargo fw` from the
repository root, with the same arguments. This guide writes `ks-fw`.

Because the tool takes every option from the config, an image always
fits the config it was built from. To check that, every image carries a
*build hash*, computed from the board file, the link and the build
options. It has two halves:

* The first half says what the image is for: the chip, its flash size,
  where the bootloader ends and the image begins, the board, and the kind
  of link. An RP2040 image records its flash setup in place of a flash
  size.
* The second half is a hash of everything else: the board file's
  contents, the link's name, the firmware options and any extra cargo
  features.

`ks-fw plan` shows the first half in words, on its `word:` line:

```text
word:     STM32G0B1 (512 KiB flash), bootloader at 8 KiB, USB, board btt-skr-mini-e3-v3.0 (config hash 0xdc60c770)
```

When the host connects to a board, it asks for the board's build hash
and compares it with the hash that its config implies. An image whose
hash differs is refused, and the message says which part differs. In
practice:

* An image built by `ks-fw` from a config always matches that config.
* Moving a board to a different config, or changing anything in the
  config that shapes the image, means building and flashing again.
* `ks-printer serve --allow-firmware-mismatch` brings the printer up
  anyway, with a warning for each device. Use it for tests only.

After the link, `ks-fw` also writes an *image id* into the image and
prints it, as `image id: 5d03b7f1`. The image id is a hash of everything
the image puts into flash. A board reports the image id of the code it
runs (`ks-device identify`, `ks status`), and a flash succeeds only when
the board comes back with the id of the image written. The same source
built the same way in the same directory gives the same image id.

## Boards with firmware

| board | chip |
|---|---|
| BTT SKR Mini E3 V3.0 | STM32G0B1RE |
| BTT EBB36 CAN V1.2 | STM32G0B1CB |
| BTT Octopus V1.1 with the H723 | STM32H723ZE |
| BTT Manta M8P V2.0 | STM32H723ZE |
| Sovol Zero main board | STM32H750VB, built for 1 MiB of flash |
| BTT Octopus V1.1 with the F407, F446 or F429 | STM32F407ZE, STM32F446ZE, STM32F429ZG; linked by USB or by the board's CAN port |
| Sovol Zero toolhead | STM32F103, built as the STM32F103CB (128 KiB of flash, 20 KiB of RAM) |
| BTT SKR Pico V1.0 | RP2040; one core, the burst step output |
| BTT Eddy USB | RP2040; the image only probes |
| Mellow Fly SHT36 V3 | RP2040; linked by USB or by the board's CAN port, on CAN without its LED chain |

The Sovol Zero toolhead has no status LED that Kiseki knows of, so its
image has none. Which of these boards have run on a printer is in
[Hardware status](14-hardware-status.md).

## Building from a printer config

```sh
ks-fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device main     # the SKR
ks-fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device eddy     # the Eddy USB
ks-fw plan --config configs/printers/trident-manta-ebb36.kdl --device tool       # show what would be built
ks-fw build --config configs/printers/trident-manta-ebb36.kdl --out images       # every device, into images/
```

`--config FILE` names the printer config, and `--device NAME` the device
to build. Without `--config`, `ks-fw` uses the printer config that
`ks-printer` would find: the file named by `$KISEKI_CONFIG`, else
`$XDG_CONFIG_HOME/kiseki/printer.kdl`, which is
`~/.config/kiseki/printer.kdl` by default. `--board-dir DIR` and
`--include-dir DIR` add directories to search for board files and
included files, as they do for `ks-printer`.

Without `--device`, `build` covers every device of the config in turn,
in the config's order. A device on a simulated board or a `sim` link has
no firmware and is skipped, with a line that says so. A config with no
device to build is an error. The options of every device are worked out
before anything is built, so an error in the config builds nothing. When
a device's build fails, the devices after it are not built, and the error
names the ones built before it.

Every image of a run without `--device` comes out of the same cargo
build directory, so `build` needs a place to keep them:

* With `--out DIR`, each image is saved in `DIR` as
  `<board>-<device>-<build hash>.elf`, with a `.uf2` file beside it for
  an RP2040 and a `.key` file that records what went into the build.
* In a release package without `--out`, the images are saved in the
  [data directory](01-getting-started.md#the-data-directory), under
  `firmware-builds/<YYYYMMDD>-<release id>/`. `ks-fw flash` finds them
  there; see [Saved images in a release package](05-flashing.md#saved-images-in-a-release-package).
* In a checkout without `--out`, the run is refused before anything is
  built. Give `--out DIR`, or `--device NAME` for one image.

`ks-fw plan` builds nothing. It prints the resolved options, each with
the config line it came from, the build hash and the cargo command that
would build the image. Only the part of the config that concerns the
firmware is read, so a config that still has unfilled placeholders
elsewhere builds.

### What the tool reads from the config

From the device's part of the config, `ks-fw` takes:

* the board, the link and, for CAN, the bit rate;
* the bootloader and the flash size, when the device overrides the board
  file's;
* the device id, the link's `id=`. Without one, the image makes up an id
  from the chip's unique ID;
* the I2C and SPI buses declared on this device, with `i2c-bus` and
  `spi-bus`. An image opens a bus only when the config declares it. An
  eddy probe runs on the declared I2C bus, and SPI stepper drivers or the
  board's accelerometer on the declared SPI bus. A config that leaves a
  TMC5160, a probe or an accelerometer without its declared bus is
  refused, as `ks-printer check` refuses it;
* the accelerometer, when the config has an `accelerometer` node for
  this device. Kiseki reads accelerometers on STM32G0 and STM32F103
  boards, such as the EBB36's ADXL345 on its `SPI2-BUS`; on an STM32H7 or
  RP2040 board one is refused;
* the driver for addressable LEDs, when a `neopixel` is on this device;
* the driver modules in the board's sockets (`driver "tmc2209"`,
  `driver "tmc5160"`);
* the motors that no stepper uses. The image holds them disabled and
  reports them unavailable, and `ks-device` refuses to move them; to try
  a motor out, build in board mode, below;
* the motor groups, on a device with `step-output "precise-ring"`
  (`motor-groups` in `ks-fw plan`);
* `heat-without-watchdog`;
* the device's `firmware { }` node, below.

A change to any of these means a new image. A change elsewhere in the
config, such as a speed, a current or a heater's limits, does not.

The Trident config in `configs/printers/` declares no accelerometer, so
its toolhead image cannot read one. Before
[measuring resonances](19e-accelerometer.md#measuring-resonances) on it,
add these two lines to the config, then build and flash the toolhead
again (`ks-fw flash ... --device tool`):

```kdl
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "toolhead" from="tool:ADXL345" bus="accel"
```

On the EBB36 the accelerometer leaves about 17 KiB of flash free. An
image with both an eddy probe and the accelerometer is tight: about
2 KiB remain.

### Firmware options

The `firmware { }` node inside a `device` sets options of the image:

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="ender3"
    firmware { log #true; status-pin "PB9"; }
}
```

| option | meaning |
|---|---|
| `log #true` or `#false` | Log lines over a debug probe. On by default, except on boards with 128 KiB of flash or less for the image, such as the EBB36 and the Sovol Zero toolhead, where it is off. |
| `status-pin "PB9"` | Moves the status LED to another pin. |
| `watchdog #false` | Builds without the hardware watchdog, for bench work. The build warns, and such an image refuses to heat unless the device has `heat-without-watchdog #true`; see [Safety and limits](02-safety-and-limits.md). |
| `step-output "burst"` | The default way of producing steps. |
| `step-output "precise-dma"` | Precise step timing by DMA, on STM32H7 boards: the Sovol Zero main board and the Octopus H723. The Sovol Zero's config uses it. The image can then not use TIM5 or TIM8 for a fan's hardware PWM. |
| `step-output "precise-pio"` | Precise step timing from the RP2040's PIO, on the SKR Pico (a board of at most four steppers). Each step at its own time instead of in groups at each motion tick; the tick then costs about the same at any speed. Tested on the bare board, not yet with motors: `burst` stays the default and is the further-tested choice. |
| `step-output "precise-ring"` | Precise step timing from a ring of step events, on every STM32 board and the GD32F425 (the Sovol SV06 ACE main board). Experimental. On the STM32H7 and the STM32F103 its motion tick is half the usual (10 kHz and 5 kHz), so heaters and fans are also serviced at half the rate; on the STM32F4 and GD32F425 it is 10 kHz, as with `burst`. On an STM32F103 with 20 KiB of RAM it may not fit: `cargo fw plan` says so, and only the build's link can tell (the Sovol Zero toolhead does not fit, the SV08 toolhead does). |
| `tick-in-ram`, `spare-pins`, `unused-motors`, `hardware-pwm`, `comm-pin-idle` | Rarely needed; see [`fw/README.md`](../../fw/README.md). |

[Hardware status](14-hardware-status.md) says which step outputs have run
with motors.

An image built without logging shows a fault only on its status LED and
over the link. To debug such a board with a probe, build it with
`log #true`. On the EBB36 and the Octopus the status LED shares a pin
with the debug port, so also move the LED to a free pin with
`status-pin`.

### Renaming a device

Change the link's `id=`, then build and flash. Add
`previous-id="<old id>"` to the link as well, so that the host can tell
you when a board still runs the old image.

## Building for a board without a printer config

`--board` builds for a board alone, without a printer config. It takes a
board id or the path of a board file:

```sh
ks-fw build --board btt-skr-mini-e3-v3.0
ks-fw build --board btt-ebb36-v1.2 --config-node 'link "usb"'     # the EBB36 on its USB-C port
ks-fw build --board btt-eddy-usb --config-node 'link "usb" id="eddy"'
ks-fw plan --board btt-skr-mini-e3-v3.0                           # show the config used and the options
```

This is *board mode*. The tool builds for a config of one device, `main`,
on the board's first link. `--config-node 'KDL'` adds a node to that
config, written exactly as in a printer config. You can give it several
times, separate several nodes with `;`, or read them from a file with
`--config-node @FILE`. Each node merges into the config so far, as an
included file does: a second `firmware { ... }` adds to the first, and
`remove firmware` or `remove jumper "X-DIAG"` takes one out.

| to set | `--config-node` |
|---|---|
| the link | `'link "usb"'`, `'link "can" bitrate=500000'` |
| the device id | `'link "usb" id="eddy"'` |
| the bootloader or flash size | `'bootloader "none"'`, `'bootloader "sd-card" offset=0x2000'`, `'flash-kib 128'` |
| an eddy probe's bus | `'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"'` and `'eddy-probe "p" bus="b" {}'` |
| the LED chain driver | `'neopixel "n" output="main:<chain>" { count 1 }'` |
| the accelerometer driver (EBB36) | `'spi-bus "accel" from="main:SPI2-BUS"'` and `'accelerometer "a" from="main:ADXL345" bus="accel"'` |
| heating without the watchdog | `'heat-without-watchdog #true'` |
| firmware options | `'firmware { log #true; status-pin "PB9" }'` |

Pin, motor and connector names are those of the board file; a name the
board does not have is refused. `--device`, `--board-dir` and
`--include-dir` belong to printer configs and are refused in board mode,
as `--config-node` is with `--config`.

An image built this way has the build hash of the config that `plan`
shows. A printer config accepts it only if its own device implies the
same options. Board mode keeps every motor in use, so it is the way to
try out a motor that the printer config leaves unused.

## Where the image goes

Cargo leaves each image in its build directory:

| board | image |
|---|---|
| SKR Mini E3 V3.0 | `fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32` |
| EBB36 | `fw/target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32` |
| Octopus H723, Manta M8P, Sovol Zero main board | `fw/target/thumbv7em-none-eabihf/release/kiseki-fw-stm32` |
| Sovol Zero toolhead | `fw/target/thumbv7m-none-eabi/release-small/kiseki-fw-stm32` |
| Eddy USB | `fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp`, with `kiseki-fw-rp.uf2` beside it |

In a release package the build directory is `fw-target/` in the data
directory, not `fw/target/`, and the paths in the table start there.

`--out DIR` with `--device` copies the image to a directory of your
choice, as `<config>-<device>.elf`; in board mode the name is
`<board>-<link>.elf`. Without `--device`, `--out DIR` holds every
device's image under the names given above.

In a release package, `ks-fw` also saves every image it builds under
`firmware-builds/<YYYYMMDD>-<release id>/` in the data directory. The
one exception is a run without `--device` that is given `--out DIR`: it
saves the images in `DIR` instead. `ks-fw flash` uses a saved image when
it matches the config exactly; see
[Saved images in a release package](05-flashing.md#saved-images-in-a-release-package).

To flash an image by hand with Katapult's own tool, make a raw binary of
it first:

```sh
arm-none-eabi-objcopy -O binary fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32 kiseki.bin
```

## Checks during the build

The build fails when an image takes more than 85 % of the flash
available to it. The limit is 96 % on the EBB36, 92 % on the Sovol Zero
toolhead and 90 % on the Sovol SV06 ACE toolhead. An image with logging
turned on for a board that logs only when asked is a debug image, and is
held only to the size of the flash.

For the Sovol Zero toolhead, the build also checks the stack frame of
every function after the link. On that chip the stack sits below the
firmware's data, and a frame larger than the space reserved below it
could let a stack overflow go unnoticed. A frame over the limit fails
the build, and so the flash. From a release package a passing check
prints nothing; a failing one says what went wrong and lists the largest
frames. The check needs the Rust toolchain's LLVM tools. Without them
the build fails and tells you to run `rustup component add llvm-tools`.

## A printer that cannot build

Building needs Rust and its compilers for the boards' chips. A printer's
computer that cannot build, such as the Sovol Zero's, gets its images
from another machine. The easiest way is a remote builder: run
`ks-fw build --use-remote-builder` on the printer and
`ks-fw remote-builder --printer HOST` on a desktop with Rust and the same
release. [Building on another machine](05-flashing.md#building-on-another-machine)
describes it and the other ways.

## The commands

| command | what it does |
|---|---|
| `build` | Builds the image; without `--device`, every device's. |
| `flash` | Builds the image and writes it to the board; see [Flashing](05-flashing.md). |
| `build-request`, `import`, `remote-builder` | Build on another machine; see [Building on another machine](05-flashing.md#building-on-another-machine). |
| `source-id` | Prints the firmware source id, the hash of the source that saved images are keyed on. `--files` lists every file's hash. |
| `plan` | Shows the resolved options, the build hash and the cargo command, and builds nothing. Without `--device`, for every device. |
| `clippy` | Runs the Rust linter on the image's code with the same options. Without `--device`, for every device. |
| `debug-run` | Builds the image and runs it under a debug probe, printing its log; see [Flashing](05-flashing.md#debug-probe). |
| `options-file PATH` | Writes the resolved options file, for an editor's view of the firmware code. |

`ks-fw --help` lists the first four rows. The last four are developer
commands; `ks-fw help plan` shows the help of one. `debug-run` and
`options-file` build one image, so they need `--device` when the config
has more than one device.

The exit status is 0 when the command succeeded and 1 for a build error.
The statuses of `flash` are in [Flashing](05-flashing.md#exit-status).

## Test configs and bench images

The images that the firmware checks build are described by *test
configs*, files in `fw/test-configs/`, with rarer variations in
`fw/test-configs/full/`. A test config begins with a `test-build` node
that names a board, or a printer config and a device, and goes on with
board-mode config nodes:

```sh
ks-fw plan --test-config fw/test-configs/ebb36-i2c-spi-adxl.kdl
ks-fw build --test-config fw/test-configs/full/skr-bench-precise-ring-mirror.kdl --out /tmp/img
```

`plan` shows the image's options, its build hash and a `same as:` line,
the board-mode command that gives the same image. Bench and test images
take extra options: `--set KEY=VALUE` and `--features bench-stream`,
described in [`fw/README.md`](../../fw/README.md). `--set opt-level=s`
also sets the cargo profile's optimisation level.

`ks-fw` is the only way to build an image: a plain `cargo build` in
`fw/` stops at once. Environment variables named `KISEKI_FW_*` belong to
the tool, and it refuses to run when one is set.

`ks-fw options-file FILE` with `--test-config`, `--config` or `--board`
writes the resolved options file and prints the variables and cargo flags
that build with it. It serves an editor's view of the firmware
(`fw/rust-analyzer.toml`).
