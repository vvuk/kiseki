# 2. Building firmware

Firmware is built with `cargo build-fw` from the repository root (or any
directory below it except `fw/`). It builds one device of a printer
config, or a board with no config, and derives every option of the image
from that config. Full reference: [`fw/README.md`](../../fw/README.md);
`cargo build-fw --help`.

| board | chip | firmware crate |
|---|---|---|
| BTT SKR Mini E3 V3.0 | STM32G0B1RE | `fw/kiseki-fw-stm32` |
| BTT EBB36 CAN V1.2 | STM32G0B1CB | `fw/kiseki-fw-stm32` |
| BTT Octopus V1.1 with the H723 | STM32H723ZE | `fw/kiseki-fw-stm32` |
| BTT Manta M8P V2.0 (the Trident) | STM32H723ZE | `fw/kiseki-fw-stm32`: **does not build yet** (thermistors on ADC1/ADC2, ksk-eipv) |
| BTT Eddy USB (probe only) | RP2040 | `fw/kiseki-fw-rp` |

The Octopus F407, F429 and F446 board files cannot be built: there is no
STM32F4 support.

## From a printer config (the usual way)

```sh
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main        # the SKR
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device eddy     # the RP2040 probe
cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --print   # show, build nothing
```

The tool reads the device and takes from it: the board, the link, the
bootloader and flash size, the device id (the link's `id=`, baked into the
image; without one the image derives its id from the chip's unique ID),
the CAN bit rate, the eddy probe bus (only when the `eddy-probe` is on this
device), the addressable-LED driver (only when a `neopixel` is on it),
`heat-without-watchdog`, and the device's `firmware { }` node (`watchdog`,
`tick-in-ram`, `step-output`, `status-pin`, `spare-pins`, `unused-motors`,
`hardware-pwm`, `log`). `--print` lists each option with the config line it came from.
`--device` may be left out when the config has one device.

The image reports a build hash over the board, the link, these options and
the cargo features. The host refuses at connect an image whose hash is not
the one the config implies, so an image built this way always matches its
config, and any other image (another config, board mode with other nodes,
a bench image) does not. Switching a board to another config means a
reflash.

Only the firmware-relevant part of the config is read, so a config with
unfilled `PLACEHOLDER`s still builds. `--board-dir` and `--include-dir`
work as for `kiseki-printer`. A simulator-only board or a `sim=#true` link
is refused.

To rename a board, change its `id=`, rebuild, flash, and add
`previous-id="<old id>"` to the link so the host can say the board needs
the new image ([page 5](05-printer-configuration.md#devices-and-links)).

## A board with no printer config

```sh
cargo build-fw btt-skr-mini-e3-v3.0 --board                      # a board id or a board file
cargo build-fw btt-ebb36-v1.2 --board --config-node 'link "usb"'  # the EBB36 on its USB-C port
cargo build-fw btt-octopus-v1.1-h723 --board
cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"'
cargo build-fw btt-skr-mini-e3-v3.0 --board --print              # the config made, the options, the cargo command
```

Board mode builds an in-memory printer config with one device `main` on
the board and its first link. Each `--config-node 'KDL'` (repeatable;
several nodes separated by `;`; `@FILE` reads a file) adds to it: a device
child (`link`, `jumper`, `bootloader`, `flash-kib`, `heat-without-watchdog`,
`firmware`) goes into `device "main"` and replaces the one of the same
name; any other node is top level (same type and name replaces;
`remove "<type>" "<name>"` takes one out). `device`, `format-version` and
`include` are refused.

| option | `--config-node` |
|---|---|
| link | `'link "usb"'`, `'link "can" bitrate=500000'` |
| device id | `'link "usb" id="eddy"'` |
| bootloader, flash size | `'bootloader "none"'`, `'bootloader "sd-card" offset=0x2000'`, `'flash-kib 128'` |
| eddy probe bus | `'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"'` (or `from="main:I2C1"`) and `'eddy-probe "p" bus="b" {}'` |
| heating without watchdog | `'heat-without-watchdog #true'` |
| firmware options | `'firmware { watchdog #false; tick-in-ram #true; step-output "timed"; status-pin "PB9"; spare-pins "IO.1"; unused-motors "MOTOR7"; hardware-pwm #false; log #true }'` |
| LED chain driver | `'neopixel "n" output="main:<chain>" { count 1 }'` |

The pin, motor and connector names are the ones in your board file; a
name the board does not have is refused.

Things like the I2C bus clock and the MCU pull-ups are not firmware options:
the device applies the printer config's `i2c-bus { speed-khz; internal-pull-ups }`
at run time.

Bench and test options are `--set KEY=VALUE` (`test-pwm-outputs`,
`test-neopixel`, `step-mirror`, `burst-limit`, ...) and cargo features
`--features bench-stream`. A `KISEKI_*` variable in the environment is
refused. `--out DIR` copies the result.

## Where the image goes

| board | image |
|---|---|
| SKR Mini E3 V3.0 | `fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32` |
| EBB36 | `fw/target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32` |
| Octopus H723 | `fw/target/thumbv7em-none-eabihf/release/kiseki-fw-stm32` |
| Eddy USB | `fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp` and `kiseki-fw-rp.uf2` beside it |

`cargo build-fw --flash` uses these directly. For flashing by hand with
Katapult, make a raw binary:

```sh
arm-none-eabi-objcopy -O binary fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32 kiseki.bin
```

The link fails when an image exceeds its size budget (85 % of the
application region on every board); `fw/README.md` "Size".

Boards with 128 KiB of flash or less after the bootloader offset (the
EBB36) build without logging:
the image writes no defmt log lines over a debug probe, and a fault shows
only on the status LED and over the protocol. To debug such a board with a
probe, rebuild with `firmware { log #true }` in its device node (or
`--config-node 'firmware { log #true }'` in board mode) and move the
status LED off an SWD pin (`status-pin`); such a debug image is not held to
the size budget (PROPOSED, not yet confirmed). The other boards log by
default; `log #false` turns it off. The setting is part of the image's
build hash, and since ksk-npum every build hash includes it: an image built
before that is refused by its printer config until it is rebuilt and
reflashed (SKR and Eddy USB included). A logging-on image built by hand in
`fw/` may use any `DEFMT_LOG` level but `off` (`debug`, `trace`, a
per-crate filter); all of them report the same build hash as the `info`
image `cargo build-fw` makes, so the hash does not tell such debug images
apart.

Every image has the hardware watchdog on. `firmware { watchdog #false }`
turns it off for bench work; the build warns, and such an image does not
heat ([Safety](08-safety-and-limits.md#the-watchdog-and-heating)).

## By hand in `fw/` (development path)

The same images come from `fw/` with `KISEKI_*` variables:

| board | command |
|---|---|
| SKR Mini E3 V3.0 | `cargo build --release` |
| EBB36, CAN | `DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small` |
| EBB36, USB | `DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_LINK=usb cargo build-small` |
| EBB36 with logging | `KISEKI_LOG=on KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small` |
| Octopus H723 | `KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7` |
| Eddy USB | `cargo build-rp`, then `cargo run -p kiseki-uf2 -- IN.elf OUT.uf2` from the root |

The build checks target, chip feature and profile against the board file
and stops with the right command, and so does a `DEFMT_LOG` that does not
fit the logging setting (defmt reads it in every crate; `fw/.cargo/config.toml`
sets `info`, so a board that builds without logging needs `DEFMT_LOG=off`
on the command line). The variables (`KISEKI_BOARD`,
`KISEKI_LINK`, `KISEKI_BOOTLOADER`, `KISEKI_DEVICE_ID`, `KISEKI_EDDY_PROBE`,
`KISEKI_WATCHDOG`, `KISEKI_LOG`, ...) and the measurement features (`bench-stream`,
`tick-profile`, and the fault-injection images such as `panic-test`) are
listed in [`fw/README.md`](../../fw/README.md). A direct build without the
config's options does not match the config's build hash; `cargo build-fw
... --print` shows the variables a direct build needs (`KISEKI_LOG` among
them: the tool always states it).

## Checking a board file

```sh
kiseki-device board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl
```

It prints the board's resources, the board file's hash and, per link, the
base build hash of an image for that link.
