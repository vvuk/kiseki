# 2. Building firmware

> The build tool `cargo build-fw` (below) is the way to build firmware: one device of a printer config or, with `--board`, a board with no config (`docs/firmware-build-proposal.md`; images measured byte-identical to the `KISEKI_*` commands, not run on hardware). Building by hand in `fw/` with the `KISEKI_*` variables remains the development path, described once in "One command per board (development path)" below.

> **Hardware status:** every build command on this page was run while writing
> it and produces an image. Of those images only the SKR Mini E3 V3.0 ones
> (default and bench) have ever run on a board. The EBB36 and Octopus H723
> images have never run.

The firmware is one crate, `fw/kiseki-fw-stm32`, built for one board at a
time. The board comes from a board file in `configs/boards/`. Build it with
the tool from the repository root (next section); the commands from `fw/`
with `KISEKI_*` environment variables, which the rest of this page lists, are
the development path and build the same images.

Full reference: [`fw/README.md`](../../fw/README.md).

## The build tool

### From a printer config (the usual way)

```sh
cargo build-fw configs/printers/ender3-skr-mini.kdl --device main
cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --print   # show, build nothing
```

The tool reads the config's device and derives every option of the image from
it: the board (`board=`), the link, `bootloader`, `flash-kib`, the device id (the
`id=` of the `link`, baked into the image; no `id=`: the image derives its own from the
chip's unique ID; not for a `sim=#true` link), the CAN `bitrate=`, the eddy probe bus
(the pins of its `i2c-bus`; the bus's `speed-khz` and `internal-pull-ups` are not
in the image: the device sets them at run time, so changing them needs no new
firmware) **only when the
`eddy-probe` is on this device**, the addressable-LED driver **only when a
`neopixel` is on it** (the same in board mode below; only a direct build in `fw/`
keeps the build script's defaults: the probe bus on the board's first `i2c-bus`, the
LED driver above 128 KiB of flash),
`heat-without-watchdog`, and the device's `firmware { }` node (`watchdog`,
`tick-in-ram`, `step-output`, `status-pin`, `spare-pins`, `unused-motors`,
`fan-pwm`). `--print` lists each option with the config node and line it came from.
`--device` may be left out when the config has exactly one device. `--config-node`
is refused here (edit the config or an include layer); `--set`, `--features`, `--out`, `--clippy`
and `--print` work. A device on a simulator-only board, a `sim=#true` link, an
unknown device name (with a suggestion) and a config that does not load are errors
naming the file and line.

`--board-dir DIR` and `--include-dir DIR` (repeatable) work as for `kiseki-cli`: the
tool uses exactly the host's search (`--board-dir` directories, the config's own
directory, `boards/` beside it, `../boards/`), so the board (and its base hash) is
the one `kiseki-cli` and the daemon load. Simulator-only boards are refused for a
build. In board mode (`cargo build-fw <id> --board`) a bare board id is the file
`configs/boards/<id>.board.kdl` of this repository, a convenience of the tool (user
decision 2026-12-01); a path names any board file.

The image reports a build hash over the board, the link, these options and the
cargo features other than the chip's (`--features watchdog-test` gives an image no
config accepts, on purpose). The hashed text is canonical: spacing in pin lists,
a bootloader offset as `0x2000` or `8192`, and a value stated at its default
(`eddy-probe-khz 400`, `step-output burst`, `fan-pwm board`, a 1 Mbit/s CAN
rate) give the same hash as leaving it out. A config that you run with
`kiseki-cli` against an image from another build can be forced with
`--allow-firmware-mismatch` (`04-talking-to-a-device.md`).

Only the parts of the config a firmware build needs are read, so a config that still
has PLACEHOLDERs (as `ender3-eddy-hwtest.kdl` had before its blanks were filled; their measured values need this very
firmware) builds; the daemon and `kiseki-cli` still load the whole config.

An image whose id you changed is a renamed board: put the old id in `previous-id=` of
the link so the host can tell you to flash it ([printer configuration](05-printer-configuration.md)).

The EBB36 has a flash budget of 90 % (the other boards 85 %), so the Trident's
tool image with its config id baked builds without options. A misspelt node name
(`eddy-prob`, `neopixle`, `i2c-khtz`) is an error even where the tool does not read
the node's values; `unused-motors` is not checked against the config's steppers (the
host refuses a stepper on an unused motor when it connects).

To build and then flash the device in one step (a debug probe; simulator-tested
only): add `--flash --flash-method probe-rs` ([flashing](03-flashing.md), "With the
build tool"). `--print` with `--flash` shows the flash plan too and touches nothing.

### A board with no printer config

From the repository root:

```sh
cargo build-fw btt-skr-mini-e3-v3.0 --board                  # the board's id, or its file
cargo build-fw btt-ebb36-v1.2 --board --config-node 'link "usb"'   # the EBB36 on its USB-C port
cargo build-fw btt-octopus-v1.1-h723 --board
cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"'   # also writes the UF2
cargo build-fw btt-skr-mini-e3-v3.0 --board \
    --config-node 'i2c-bus "b" scl="main:EXP1.8" sda="main:EXP1.6"' --config-node 'eddy-probe "p" bus="b" {}'
cargo build-fw btt-skr-mini-e3-v3.0 --board --print          # show the config, the options and the cargo command, build nothing
```

Board mode builds a printer config made in memory: one device `main` on the board,
with the board's first link and nothing else:

```kdl
format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb"
}
```

Its options come from that config exactly as in printer-config mode, so a plain
board image has no eddy probe bus and no LED chain driver (user decision
2026-12-02), and its build hash is the one a printer config with the same device
expects. Without `id=` the image derives its device id from the chip's unique ID;
the link needs no `path=`, `interface=` or `id=` here (none reaches the image).
Each `--config-node` adds KDL nodes to that config (repeatable, applied in order;
several nodes in one value are separated by `;`; `@FILE` reads them from a file
relative to the current directory):

* a device child (`link`, `jumper`, `bootloader`, `flash-kib`,
  `heat-without-watchdog`, `firmware`, ...) goes into `device "main"` and replaces
  the one of the same name (a `jumper` the one of the same jumper);
* any other node is top level: the same type and name replaces it whole,
  `remove "<type>" "<name>"` takes one out;
* `device`, `format-version` and `include` are refused: for more, write a printer
  config.

Errors name the value (`--config-node #2:1:5`) or the file and line; an error in a
device child names its line in the config made, which the error prints.
`--print` shows the config made, each line with where it came from.

| option | `--config-node` |
|---|---|
| link | `'link "usb"'`, `'link "can" bitrate=500000'` |
| device id | `'link "usb" id="eddy"'` (the link restated) |
| bootloader, flash size | `'bootloader "none"'`, `'bootloader "sd-card" offset=0x2000'`, `'flash-kib 128'` |
| eddy probe bus | `'i2c-bus "b" from="main:I2C1"'` or `'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"'`, and `'eddy-probe "p" bus="b" {}'` |
| probe bus clock, pull-ups | not firmware options: the device sets them at run time from the printer config's `i2c-bus { speed-khz 100; internal-pull-ups #true }` |
| heating without watchdog | `'heat-without-watchdog #true'` |
| watchdog, tick in RAM, step output, status pin, spare pins, unused motors, fan PWM | `'firmware { watchdog #true; tick-in-ram #true; step-output "timed"; status-pin "PB9"; spare-pins "IO.1"; unused-motors "MOTOR7"; fan-pwm "software" }'` |
| LED chain driver | `'neopixel "n" output="main:<chain>" { count 1 }'` |

The old flags (`--link`, `--device-id`, `--eddy-probe`, `--watchdog`, ...) are
refused, each naming the node above. Bench options are `--set KEY=VALUE`, cargo
features `--features bench-stream`; `cargo build-fw --help` lists them. A
`KISEKI_*` variable in the environment is refused (the config is the source of the
options).
It refuses a simulator-only board. Run it from the top directory or any
directory below it; from inside `fw/` cargo cannot find the tool (go up one directory). The caller's `RUSTFLAGS`, `RUSTC_WRAPPER`, `CARGO_BUILD_*` and the like are removed from the build (the tool says so), so the images do not depend on them. Do not run two `cargo build-fw` of the same board family at the same time. The images are byte-identical to those of
the commands below (measured at one checkout path: `fw/README.md`, "The build
tool").

## One command per board (development path)

| board | chip | command | image |
|---|---|---|---|
| BTT SKR Mini E3 V3.0 (USB) | STM32G0B1RE | `cargo build --release` | `target/thumbv6m-none-eabi/release/kiseki-fw-stm32` |
| BTT EBB36 CAN V1.2 (CAN) | STM32G0B1CB | `KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small` | `target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32` |
| BTT EBB36 CAN V1.2 (USB-C, for bench bring-up) | STM32G0B1CB | `KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_LINK=usb cargo build-small` | same path as above |
| BTT Octopus V1.1 with the H723 | STM32H723ZE | `KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7` | `target/thumbv7em-none-eabihf/release/kiseki-fw-stm32` |

```sh
cd fw
cargo build --release
```

The result is an ELF file. A debug probe flashes the ELF directly; Katapult
needs a raw binary:

```sh
arm-none-eabi-objcopy -O binary target/thumbv6m-none-eabi/release/kiseki-fw-stm32 kiseki.bin
```

`fw/*.bin` and `fw/target-*/` are ignored by version control. Two variants of
one board overwrite each other in `target/`; give one of them its own
directory with `CARGO_TARGET_DIR=target-<name>`.

**Wrong command for a board.** The build checks the target, the chip feature
and the optimisation profile against the board file and stops with the
command to use:

```text
error: board btt-ebb36-v1.2: optimisation level 2 built, s expected (128 KiB flash).
Build it from fw/ with: KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small (H723: cargo build-h7)
```

The Octopus V1.1 board files for F407, F429 and F446 chips cannot be built:
the firmware has no STM32F4 support yet.

## Sizes

Built from `main` while writing this page (flash used = text + data from
`arm-none-eabi-size`):

| image | flash used | application region |
|---|---|---|
| SKR Mini E3 V3.0 | 147 096 B | 504 KiB |
| EBB36, CAN | 102 988 B | 120 KiB |
| EBB36, USB | 101 232 B | 120 KiB |
| EBB36, CAN, with the eddy probe | 115 360 B | 120 KiB |
| Octopus V1.1 H723 | 136 572 B | 384 KiB |

The link fails when an image exceeds 85 % of its application region, so that
growth is noticed. The EBB36 image with the probe is the one listed
exception.

## Build options

Environment variables read by the build script (with `cargo build-fw` each comes from the config: the table in "A board with no printer config"; bench options from `--set`). Unset means the default.

### Board and device instance

| variable | values | default | meaning |
|---|---|---|---|
| `KISEKI_BOARD` | a board id (`btt-ebb36-v1.2`) or a path to a board file, relative to the repository root | `configs/boards/btt-skr-mini-e3-v3.0.board.kdl` | which board to build for |
| `KISEKI_LINK` | `usb`, `can` | the board file's first `link` | the one link compiled into the image |
| `KISEKI_BOOTLOADER` | `none`, or `<kind>@<offset>`: `katapult@0x2000`, `sd-card@0x2000` | the board file's (Katapult on every board) | where the application starts, and whether the image can reboot into the bootloader on request (only `katapult` can) |
| `KISEKI_FLASH_KIB` | a number | the board file's | total flash, for a part with a different size |
| `KISEKI_DEVICE_ID` | 1 to 20 characters of `a-z 0-9 -` | derived from the chip's unique id (12 characters) | the device id: the USB serial number and what a printer config names |
| `KISEKI_CAN_BITRATE` | 10000 to 1000000 | `1000000` | CAN bit rate. Must be exactly reachable from the board's crystal, and must match the host interface and the printer config |

### Pins

| variable | values | default | meaning |
|---|---|---|---|
| `KISEKI_STATUS_PIN` | a free pin, for example `PB9` | the board's first `led` | status LED pin. Useful where the board's LED shares a debug pin (EBB36, Octopus: PA13 is SWDIO) |
| `KISEKI_SPARE_PINS` | comma-separated header pins, `IO.1,EXP1.3` | none | header pins exposed to the host as toggle pins 0, 1, ... A default image exposes none |
| `KISEKI_UNUSED_MOTORS` | comma-separated stepper names, `MOTOR7` | none | steppers kept as inert slots: indices unchanged, driver held disabled, requests refused. On the Octopus, `MOTOR7` uses a debug pin for DIR |
| `KISEKI_FAN_PWM` | `board`, `software` | `board` | `board`: a fan whose board-file entry names a timer channel (`pwm="TIM15_CH2"`) runs on that timer's hardware PWM (fine duty steps, frequency `pwm-hz`, default 100 Hz); every other fan on the device's software PWM (100 Hz, 50 duty steps; 12.5 in a timed-step image). `software`: every fan on software PWM. Heaters are always software. Which fans have a timer: [Printer configuration](05-printer-configuration.md) "Probe, heaters, fans" |
| `KISEKI_TEST_FANS` | `<pin>[:TIMx_CHy[:hz]],...`, e.g. `PB9:TIM17_CH1,PB8` | none | bench measurement only: the listed free pins become the image's fans 0, 1, ...; the board's real fan outputs stay off. Set a duty with `kiseki-cli --serial DEV fan <index> <duty>` |
| `KISEKI_NEOPIXEL` | `board`, `off` | `board`, but `off` on 128 KiB boards (EBB36) | `board`: the board file's `neopixel` pin with a `timer=` drives an addressable LED strip (STM32G0 only). `off`: no LED code. On the EBB36 `board` makes the image too big for the default size budget |
| `KISEKI_TEST_NEOPIXEL` | `<pin>:TIMx_CHy`, e.g. `PB9:TIM17_CH1` | none | bench measurement only: the LED data line moves to the named free pin. Send frames with `kiseki-cli --serial DEV led <hex bytes>` |
| `KISEKI_EDDY_PROBE` | unset; `off`; a board `i2c-bus` name; or `<scl>,<sda>` as header pins (`EXP1.4,EXP1.5`) or MCU pins (`@PB8,@PB9`) | the board's first `i2c-bus`, or no probe if it has none | the I2C bus for the eddy probe. The printer config must name the same bus |

### Safety and timing

| variable | values | default | meaning |
|---|---|---|---|
| `KISEKI_WATCHDOG` | `on`, `off` | `on`, but `off` when the bootloader is `katapult` | the independent hardware watchdog. Off with Katapult until it is verified that resetting into Katapult stops it |
| `KISEKI_HEAT_WITHOUT_WATCHDOG` | `1`, `0` | `0` | let an image without a watchdog heat. The printer config must also say `heat-without-watchdog #true`. The build prints a warning. See [Safety and limits](08-safety-and-limits.md) |
| `KISEKI_TICK_IN_RAM` | `on`, `off` | the board file's `tick-in-ram`, else on for STM32G0 and off for the H723 | run the motion tick's code from RAM. `on` for the H723 fails the build |

### Experiments

| variable | values | meaning |
|---|---|---|
| `KISEKI_OPT_LEVEL` | `2`, `s`, `z` | the optimisation level the build should expect, for an experiment; set the Cargo profile's level to match |
| `KISEKI_SIZE_BUDGET_PCT` | 1 to 100 | override the 85 % size budget |

Because every default image is a Katapult build without a watchdog, the
build prints this warning each time; it is expected:

```text
warning: katapult build without the IWDG (default until hardware test #45 passes): hangs are not reset. KISEKI_WATCHDOG=on opts in.
```

## Size profile

Boards with 128 KiB of flash or less (the EBB36) must be built with
`cargo build-small`, which optimises for size. Larger boards use
`cargo build --release`, which optimises for speed. The motion evaluator is
compiled for speed in both.

## Cargo features

Exactly one chip feature is active. The build commands above select it; the
others exist for exact-part builds.

| feature | for |
|---|---|
| `stm32g0b1re` (default) | every STM32G0B1 package (they are one die) |
| `stm32g0b1rc`, `stm32g0b1cb` | exact-part builds of the 256 KiB and 128 KiB packages, with `--no-default-features` |
| `stm32h723ze` | selected by `cargo build-h7` |

Measurement images:

| feature | what it builds |
|---|---|
| `bench-stream` | the **bench image**: driver enables are never driven active, there is no driver bus traffic, heater and fan pins are never written. Streams run with real STEP and DIR writes so the motion tick can be measured with nothing able to move. Reports firmware version `0.1.0-bench` |
| `bench-lean` | the bench image with per-tick statistics compiled out except the whole-tick cost |
| `tick-profile` | logs the cost of each phase of the motion tick every 10 s |

```sh
CARGO_TARGET_DIR=target-bench cargo build --release --features bench-stream
```

Hardware-test images that inject one failure each, for checking a safety
path on a real board: `panic-test`, `watchdog-test`, `slow-tick-test`,
`refused-tick-test`, `boot-crystal-test`, `boot-tick-clock-test`,
`boot-after-test`, `boot-usb-supply-test`, `boot-ramtext-test`,
`log-flood-test`. Do not use them for anything else.

## Examples

```sh
# from the top directory
cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"' --config-node 'eddy-probe "p" bus="b" {}'   # SKR with the eddy probe on EXP1
cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'i2c-bus "b" scl="main:EXP1.8" sda="main:EXP1.6"' --config-node 'eddy-probe "p" bus="b" {}'  # coil board without pull-ups: the same image at any bus mode (the printer config sets 100 kHz and the internal pull-ups)
cargo build-fw btt-ebb36-v1.2 --board --config-node 'i2c-bus "b" scl="main:I2C.3" sda="main:I2C.4"' --config-node 'eddy-probe "p" bus="b" {}'   # EBB36 with the probe on its I2C header (does not fit the Katapult region at the moment, ksk-k1u0)
cargo build-fw btt-ebb36-v1.2 --board --config-node 'firmware { status-pin "PB9" }'   # EBB36 keeping SWD usable
cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'bootloader "sd-card" offset=0x2000'   # SKR with the vendor's SD-card bootloader
cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'firmware { spare-pins "IO.1"; watchdog #true }'   # one host toggle pin, watchdog on
```

For an image that goes with a printer config use `cargo build-fw <printer.kdl> --device NAME` instead: its options come from the config, and the host refuses an image built with other options ("Checking a board file" below).

## Checking a board file

From the repository root:

```sh
kiseki-cli board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl
```

It prints the board's resources and two hashes: the board file's own hash and,
per link, the *base build hash* (board file and link) of a firmware image built
for that link. The hash an image reports also folds in the firmware options it
was built with, and a printer config is accepted against a device only when
that whole hash matches what the config implies: a changed board file, another
link or other options mean rebuilding and reflashing (an image built by
`cargo build-fw <printer config> --device D` always matches its config; a
generic-board build or a direct `fw/` build with other variables does not, and
`kiseki-cli machine` says so and ends with that command). `kiseki-cli` without
`--config` talks to any image.

```text
btt-skr-mini-e3-v3.0: BigTreeTech SKR Mini E3 V3.0 (BigTreeTech 3.0)
  hash      2ae4bbb6a61d56e8
  mcu       STM32G0B1RE, 512 KiB flash, app at +0x2000, HSE 8000000 Hz
  links     usb, tft-uart (default usb)
  ...
  link usb: device base build hash (board and link) b969263cc63160f6, inputs 23: 0:X-STOP ext-up, ...
```
