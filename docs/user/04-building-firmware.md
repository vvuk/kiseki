# 4. Building firmware

`cargo fw build` builds the firmware image for one device, or for every
device of a printer config. It takes every
option of the image from the printer config, so the image always fits the
config it was built for. Run it from the repository root (in a release
package the program is `ks-fw`, with the same arguments).

A printer's computer that cannot build Rust gets its images from another
machine. The easiest way is a remote builder: `ks-fw build
--use-remote-builder` on the printer, `ks-fw remote-builder --printer
HOST` on a desktop with Rust and the same release
([Building on another machine](05-flashing.md#building-on-another-machine)).
It is new and has not run with a real printer yet (hardware test 416).

`cargo fw` has one subcommand per job, each with its own flags:

| subcommand | what it does |
|---|---|
| `build` | build the image (`--out DIR` copies it); without `--device`, every device's |
| `plan` | show the resolved options, the build hash and the cargo command; build nothing (without `--device`: every device's) |
| `flash` | build the image and write it to the board ([Flashing](05-flashing.md)) |
| `debug-run` | build the image and run it under a debug probe with its log |
| `clippy` | run clippy on the image's code with the same options (without `--device`: every device) |
| `options-file` | write the resolved options file, for an editor's view |

`cargo fw --help` lists `build` and `flash` only: `plan`, `clippy`,
`options-file` and `debug-run` are developer commands, left out of the
list (`cargo fw help plan` shows the help of one). The former names
`print` and `run` are refused with the new name.

Firmware exists for these boards:

| board | chip |
|---|---|
| BTT SKR Mini E3 V3.0 | STM32G0B1RE |
| BTT EBB36 CAN V1.2 | STM32G0B1CB |
| BTT Octopus V1.1 with the H723 | STM32H723ZE |
| BTT Manta M8P V2.0 | STM32H723ZE |
| Sovol Zero main board | STM32H750VB (built as 1 MiB of flash; USB link only, never run) |
| BTT Eddy USB (probe only) | RP2040 |
| Sovol Zero toolhead (CAN; the extruder and its TMC2209 on its own line PA12 are built, never run; its LIS2DW12 accelerometer on SPI2 and its LDC1612 eddy probe on I2C2 (one DMA shared between them) are built, never run, and it has no known status LED, so its image has none) | STM32F103xB (128 KiB flash, 20 KiB RAM), built as the STM32F103CB |

The Octopus F407, F429 and F446 cannot be built: there is no STM32F4
support.

The full reference is [`fw/README.md`](../../fw/README.md) and
`cargo fw --help`.

## From a printer config

```sh
cargo fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device main     # the SKR
cargo fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device eddy     # the RP2040 probe
cargo fw plan --config configs/printers/trident-manta-ebb36.kdl --device tool           # show the options, build nothing
cargo fw build --config configs/printers/trident-manta-ebb36.kdl --out images            # every device, into images/
```

`--device` names the device to build for. `--board-dir` and
`--include-dir` work as they do for `ks-printer`.

Without `--device`, `build`, `plan` and `clippy` cover every device of
the config in turn, in the config's order (a config of one device too). A
device on a simulated board or with a `sim` link has no firmware and is
skipped with a line saying why; a config with no device to build is an
error. Every device's options are resolved before anything builds, so a
config error builds nothing; a device whose build fails stops the ones
after it, and the error names the devices built before it.

Without `--config`, `--board` or `--test-config`, `cargo fw` builds the
printer config the default lookup finds: `$KISEKI_CONFIG`, then
`$XDG_CONFIG_HOME/kiseki/printer.kdl` ([Running Kiseki](06-running-kiseki.md),
"Which printer config"). `--board ID` and `--test-config FILE` take no
default. There is no positional input.

`build` without `--device` needs a place for the images, which all come
out of the same cargo target file:

* `--out DIR`: each image is saved in `DIR` as
  `<board>-<device>-<build hash>.elf` (and `.uf2` for the RP2040), with a
  `.key` file beside it, the names and key a release package uses for its
  saved images ([Where the image goes](#where-the-image-goes)).
* no `--out`, in a release package: saved in the [data
  directory](01-getting-started.md#the-data-directory) under
  `firmware-builds/<YYYYMMDD>-<release id>/`, where `flash` finds them.
* no `--out`, in a checkout: refused before anything builds; give
  `--out DIR` (or `--device NAME` for one image).

`flash` without `--device` builds every device's image the same way
(same places, same `--out` rule), then checks and flashes each
([Every device in one run](05-flashing.md#every-device-in-one-run)).
`debug-run` and `options-file` take one device: they need `--device` when
the config has more than one.

The tool reads these from the device's part of the config:

* the board, the link and, for CAN, the bit rate,
* the bootloader and flash size,
* the device id (the link's `id=`). Without one, the image derives an id
  from the chip's unique ID,
* the I2C and SPI buses declared on this device (`i2c-bus`, `spi-bus`): an
  image opens a bus only when the config declares it. The eddy probe runs
  on the declared I2C bus; the SPI stepper drivers or the board's
  accelerometer on the declared SPI bus. A declared SPI bus may be any of
  the board's, and is opened even if nothing uses it. The accelerometer is
  read only when the config also has its `accelerometer` node (STM32G0
  boards only, e.g. the EBB36's on-board ADXL345 on its `SPI2`; an
  accelerometer on an H723 or RP2040 board is refused). A config that
  leaves a TMC5160 or the probe or accelerometer without its declared bus
  is refused, as `ks-printer check` refuses it. The Trident config in
  `configs/printers/` does not declare it yet: its toolhead image cannot
  serve the sensor. Before a measurement there, add
  `spi-bus "accel" from="tool:SPI2"` and
  `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` to the config, then rebuild
  and reflash the toolhead (`cargo fw flash ... --device tool`). On the EBB36 the
  accelerometer leaves about 17 KiB of flash; only an image with both an
  eddy probe and the accelerometer is tight (2 136 bytes left (114 600 of 116 736) when slice 5 landed),
* the addressable-LED driver, if a `neopixel` is on this device,
* `heat-without-watchdog`,
* the device's `firmware { }` node (below).

`cargo fw plan` lists each option with the config line it came from. Only the
firmware-relevant part of the config is read, so a config that still has
unfilled placeholders elsewhere builds.

### The build hash

Every image carries a *build hash* computed from the board, the link and
the options above. It has two halves. The first says what the image is
for: the CPU, the flash size (on an RP2040: the flash boot setup), the
bootloader offset, the board and the link kind. The second is a hash of
everything else: the board file, the link name, the firmware options and
any cargo features. `cargo fw plan` shows the first half in words on its
`word:` line, for example
`word:     STM32G0B1 (512 KiB flash), bootloader at 8 KiB, USB, board btt-skr-mini-e3-v3.0 (config hash 0x38d244a6)`.

When the host connects, it refuses an image whose hash is not the one its
config implies, and says which part differs. In practice:

* An image built with `cargo fw` from a config always matches that
  config.
* Moving a board to a different config means building and flashing again.
* `ks-printer serve --allow-firmware-mismatch` brings the printer up anyway,
  with a warning per device. Use it for tests only.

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
| `watchdog #false` | Builds without the hardware watchdog, for bench work. The build warns, and such an image refuses to heat; see [Safety and limits](02-safety-and-limits.md#the-watchdog). |
| `log #true` / `#false` | Log lines over a debug probe (defmt). On by default, except on boards with 128 KiB of flash or less for the application (the EBB36, the Sovol Zero toolhead), where it is off. |
| `status-pin "PB9"` | Moves the status LED to another pin. |
| `step-output "precise-interrupt"` | The experimental precise-interrupt step output (G0 only). |
| `step-output "precise-ring"` | The experimental precise-ring step output (STM32G0 and STM32H7; never run on hardware). On the STM32H7 its motion tick is 10 kHz, half the default, so heaters and fans are also serviced at half the rate. |
| `step-output "precise-dma"` | Precise step output by DMA playback (STM32H7 only: the Sovol Zero main board, the Octopus H723). Run on the Sovol Zero's main board only, where its config uses it; the Octopus H723 image has never run. The default stays `burst`. The image then cannot use TIM5 or TIM8 for a fan's hardware PWM. |
| `tick-in-ram`, `spare-pins`, `unused-motors`, `hardware-pwm` | See [`fw/README.md`](../../fw/README.md). |

Two things in the rest of the config also shape the image: every motor
that no stepper uses is left unused (held disabled, reported unavailable;
`ks-device` refuses to move it, so use a board-mode image to try a
motor out), and the driver modules of socketed steppers (`driver
"tmc2209"`, `driver "tmc5160"`) are built in. On a device with
`step-output "precise-ring"`, every kinematics role of two or more
steppers (a motor group) is built in too (`motor-groups` in `cargo fw
plan`; experimental, never run on hardware). Changing any of these means
a new build.

A board built without logging shows a fault only on its status LED and
over the protocol. To debug such a board with a probe, build with
`log #true` and move the status LED off the SWD pins with `status-pin`.

### Renaming a device

Change the link's `id=`, build, and flash. Then add
`previous-id="<old id>"` to the link, so that the host can say when a
board still runs the old image.

## For a board without a printer config

With `--board`, the argument is a board id or a board file instead of a
config:

```sh
cargo fw build --board btt-skr-mini-e3-v3.0
cargo fw build --board btt-ebb36-v1.2 --config-node 'link "usb"'    # the EBB36 on its USB-C port
cargo fw build --board btt-eddy-usb --config-node 'link "usb" id="eddy"'
cargo fw plan --board btt-skr-mini-e3-v3.0                         # show the config used and the options
```

This builds for a config with a single device, `main`, on the board's
first link. `--config-node 'KDL'` adds a config node to it, exactly as you
would write it in a printer config. It can be repeated, several nodes can
be separated by `;`, and `@FILE` reads the nodes from a file. Each value
is merged on the ones before it as an included file is: a second
`firmware { ... }` adds to the first, and `remove firmware` or `remove
jumper "X-DIAG"` takes one out.

| to set | `--config-node` |
|---|---|
| the link | `'link "usb"'`, `'link "can" bitrate=500000'` |
| the device id | `'link "usb" id="eddy"'` |
| the bootloader or flash size | `'bootloader "none"'`, `'bootloader "sd-card" offset=0x2000'`, `'flash-kib 128'` |
| an eddy probe bus | `'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"'` and `'eddy-probe "p" bus="b" {}'` |
| an LED chain driver | `'neopixel "n" output="main:<chain>" { count 1 }'` |
| the accelerometer driver (EBB36) | `'spi-bus "accel" from="main:SPI2"'` and `'accelerometer "a" from="main:ADXL345" bus="accel"'` |
| heating without the watchdog | `'heat-without-watchdog #true'` |
| firmware options | `'firmware { log #true; status-pin "PB9" }'` |

Pin, motor and connector names are those of the board file. A name the
board does not have is refused.

An image built this way has the build hash of the config that `plan`
shows. A printer config accepts it only if its own device implies the same
options.

## Where the image goes

| board | image |
|---|---|
| SKR Mini E3 V3.0 | `fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32` |
| EBB36 | `fw/target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32` |
| Octopus H723, Manta M8P, Sovol Zero main board | `fw/target/thumbv7em-none-eabihf/release/kiseki-fw-stm32` |
| Eddy USB | `fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp`, with `kiseki-fw-rp.uf2` beside it |
| Sovol Zero toolhead | `fw/target/thumbv7m-none-eabi/release-small/kiseki-fw-stm32` |

`--out DIR` copies the image to a directory of your choice, as
`<config>-<device>.elf` (board mode: `<board>-<link>.elf`). Without
`--device`, `--out DIR` holds every device's image under its saved name
(above). In a release package every image `ks-fw` builds is also saved
under `firmware-builds/<YYYYMMDD>-<release id>/` in the data directory
(with `--device`, or without it and without `--out`); its cargo output
goes to `fw-target/` there instead of `fw/target/` (the table's paths
then start with that directory); `ks-fw flash --help` describes the saved images.
`cargo fw flash` uses the image directly; see
[Flashing](05-flashing.md). A printer that cannot build Rust gets its
images from another machine: over the LAN with `ks-fw build
--use-remote-builder` on the printer and `ks-fw remote-builder --printer
HOST` on the machine with Rust (no daemon needed), through the printer's
daemon with `ks-fw build --printer URL`, or with `ks-fw build-request`,
`ks-fw build <request.zip>` there and `ks-fw import` (see [Building on
another machine](05-flashing.md#building-on-another-machine)). To flash by hand with Katapult, make a raw
binary first:

```sh
arm-none-eabi-objcopy -O binary fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32 kiseki.bin
```

After the link `cargo fw` writes the image's **image id** into it and
prints it (`image id: 5d03b7f1`): a hash of everything the image puts in
flash. A board running the image reports the same id (`ks-device
identify`, `ks status`), and the flash's come-back check requires it. The
same source built the same way in the same directory gives the same id;
other code gives another. An image linked by plain `cargo build` in `fw/`
has none.

 The build fails if an image is larger than 85 % of the flash available to
it (EBB36: 95 %).

For the Sovol Zero toolhead (STM32F103) the build also checks every
function's stack frame after the link (`fw/check-stack-frames.sh`): its
stack sits below the firmware's data, and a frame larger than the
reserved range below the chip's RAM could let a stack overflow go
unnoticed. A frame over the budget fails the build, and `flash` with
it. From a release package a passing check prints nothing; a failing one
prints on stderr what went wrong (for a frame over the budget, with the
largest frames). The check needs the Rust toolchain's LLVM tools; without
them the build fails and says so: `rustup component add llvm-tools`.

## Checking a board file

```sh
ks-device board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl
```

This prints the board's resources and the hash of the board file.

## Test configs and bench images

Every image the firmware checks build is a **test config**, a file in
`fw/test-configs/` (`full/` for the rarer variations): a `test-build` header
naming a board (or a printer config and device), followed by board-mode
config nodes. `cargo fw` is the only way to build an image: a plain
`cargo build` in `fw/` stops at once, and the old `KISEKI_*` option
variables are no longer read: they are ignored, and the config node replaces each. Only `KISEKI_FW_*` names are the tool's own, and `cargo fw` refuses those.

```sh
cargo fw plan --test-config fw/test-configs/ebb36-i2c-spi-adxl.kdl
cargo fw build --test-config fw/test-configs/full/skr-bench-precise-interrupt-mirror.kdl --out /tmp/img
```

`plan` shows the image's options, its build hash and a `same as:` line:
the board-mode command that gives the same image. Bench and test images
take extra options (`--set KEY=VALUE`, `--features bench-stream`,
described in [`fw/README.md`](../../fw/README.md)); `--set opt-level=s`
also sets the cargo profile's level.

`cargo fw debug-run --config <printer.kdl>` (or `--board ID`, `--test-config FILE`) builds the image and runs it under a debug
probe, streaming the firmware's log ([Flashing](05-flashing.md), "Debug
probe").

`cargo fw options-file FILE --test-config <file>` (or `--config`, `--board`) writes the resolved options
file and prints the variables and cargo flags that build with it, for an
editor's view of the firmware (`fw/rust-analyzer.toml`).
