# Bullet device firmware

A separate Cargo workspace (its own `Cargo.toml`, `Cargo.lock`, `target/` and
`.cargo/config.toml` with `target = "thumbv6m-none-eabi"`), so the host
workspace at the repository root and its `cargo test --workspace` are not
affected.

## Layout

```
fw/
  Cargo.toml             workspace + size-tuned release profile
  .cargo/config.toml     target thumbv6m-none-eabi, probe-rs runner, DEFMT_LOG
  bullet-fw-stm32/       one firmware crate per chip family (Embassy HAL)
    build.rs             board file -> memory.x + board.rs constants
    src/main.rs
```

One crate per **chip family** (`bullet-fw-stm32`, later e.g. `bullet-fw-rp2040`),
not per board: boards differ in data, and the data comes from the board file
(`BULLET_BOARD`) through `bullet-board` in `build.rs`. The chip is a Cargo
feature (`stm32g0b1re`, `stm32g0b1rc`, ...) because Cargo features cannot be set
from a build script; the build fails if the feature disagrees with the board
file's `mcu`. HAL-independent logic stays in `crates/bullet-fw-core`.

## Status

Boot scaffold only: clocks from the board file (HSE 8 MHz -> PLL -> 64 MHz on
the SKR Mini E3 V3.0), defmt over RTT, `panic-probe`, and a 1 Hz blink of the
board's status LED. No USB, protocol, steppers yet. The Embassy time driver
uses TIM3 at a 1 MHz tick (embassy-time `tick-hz-1_000_000`); this is only
Embassy's timer, not the protocol's device tick, which is a separate decision.

## Build

```sh
cd fw
cargo build --release                                  # SKR Mini E3 V3.0, STM32G0B1RE
BULLET_BOARD=boards/other.board.kdl cargo build --release   # another board (path from repo root)
BULLET_BOARD=path/to/skr-rc.board.kdl cargo build --release --no-default-features --features stm32g0b1rc
                                                       # a board file whose mcu is "STM32G0B1RC"
```

Device-instance choices (a firmware image is built for one device instance;
see "Choosing a link" in `docs/board-definition.md`) are environment variables
read by `build.rs`:

| variable | default | meaning |
|---|---|---|
| `BULLET_BOARD` | `boards/btt-skr-mini-e3-v3.0.board.kdl` | board file (relative to the repo root) |
| `BULLET_LINK` | first `link` in the board file | link to build (only reported for now; no link is brought up yet) |
| `BULLET_BOOTLOADER` | board file | `none` or `<kind>@<offset>`, e.g. `sd-card@0x2000` |
| `BULLET_FLASH_KIB` | board file | total flash in KiB |
| `BULLET_STATUS_PIN` | board's `led` | blink pin, only used when the board has no `led` |

For an RC part: `BULLET_FLASH_KIB=256 cargo build --release`.

Exactly one chip feature must be enabled. With none, or with two, the build
stops inside `stm32-metapac`'s build script (a panic, not our message): that
script runs before ours, so `build.rs` cannot report it first. Our `build.rs`
reports a chip feature that disagrees with the board file's `mcu`.

The `stm32g0b1rc` feature also enables embassy-stm32's `single-bank`: the
256 KiB G0B1 supports single- and dual-bank flash and embassy-stm32 requires a
choice. It only affects the (unused) flash driver; the address range is the
same. The 512 KiB RE is dual-bank only and needs no such feature.

The bootloader offset must be a multiple of 2 KiB (the G0 flash page; see
`bullet_board::APP_ALIGN`) and below the flash size; both are checked by
`bullet-board` for the board file and for the `BULLET_*` overrides.

The ELF is `fw/target/thumbv6m-none-eabi/release/bullet-fw-stm32`. Size:

```sh
arm-none-eabi-size target/thumbv6m-none-eabi/release/bullet-fw-stm32
```

The flash region in the generated `memory.x` is `0x0800_0000 + bootloader
offset` with length `flash-kib * 1024 - offset`. For the SKR Mini E3 V3.0 that
is `0x0800_2000`, length `0x7e000`. **If the chip on your board is an
STM32G0B1RCT6 (256 KiB)**, build with `BULLET_FLASH_KIB=256`, or change
`flash-kib 256` in the board file (and, to be exact, `mcu "STM32G0B1RC"` plus
`--no-default-features --features stm32g0b1rc`; that combination is verified to
build). The RE and RC differ only
in flash size, so either build runs on either chip as long as the image fits.

## Flash and run with a debug probe (probe-rs)

Wire the probe to the SKR's SWD header (SWDIO PA13, SWCLK PA14, GND, and RST if
available). Power the board (USB or 12/24 V). Then:

```sh
cd fw
cargo run --release
# same as:
probe-rs run --chip STM32G0B1RE target/thumbv6m-none-eabi/release/bullet-fw-stm32
```

This writes only the sectors from `0x0800_2000` up, so the stock SD-card
bootloader at `0x0800_0000` stays in place. After reset the bootloader runs
first (it checks the SD card, then jumps to `0x0800_2000`); the firmware sets
VTOR and the stack pointer itself (`cortex-m-rt` `set-vtor`, `set-sp`), so it
does not rely on the bootloader for that.

What you should see:

* The red **Status** LED (D16, PD8) blinks at 1 Hz: 0.5 s on, 0.5 s off.
* defmt output in the terminal, like:

  ```
  0.000000 INFO  bullet-fw-stm32 0.1.0 on btt-skr-mini-e3-v3.0 (STM32G0B1RE), board hash 693aa29fb886fe2c
  0.000000 INFO  app at 0x08002000 (bootloader sd-card), link usb, clock HSE -> 64 MHz, status LED PD8
  1.000000 INFO  alive 1
  2.000000 INFO  alive 2
  ```

  The timestamps should advance by 1.000 s per `alive` line; a clearly
  different rate means the clock setup is wrong. The board hash must match
  `cargo run -p bullet-cli -- board check boards/btt-skr-mini-e3-v3.0.board.kdl`
  run from the repository root.
* A panic prints its message over defmt and probe-rs exits with an error.

Use `probe-rs attach --chip STM32G0B1RE target/thumbv6m-none-eabi/release/bullet-fw-stm32`
to reconnect to running firmware without reflashing.

## Flash without a probe (stock SD-card bootloader)

```sh
cd fw
cargo build --release
arm-none-eabi-objcopy -O binary target/thumbv6m-none-eabi/release/bullet-fw-stm32 firmware.bin
# or: llvm-objcopy -O binary ... / rust-objcopy -O binary ... (cargo-binutils)
```

The `.bin` starts at `0x0800_2000` (the link address), which is where the
bootloader writes it. Copy `firmware.bin` to the root of a FAT32 micro-SD
card, put the card in the board with the power off, and power on. The
bootloader flashes the file and renames it to `FIRMWARE.CUR`
(UNVERIFIED: the rename is the vendor's documented behaviour, not tested here).
Then the status LED blinks at 1 Hz. Without a probe there is no log output.

To go back to stock firmware, flash the vendor's `firmware.bin` the same way.
