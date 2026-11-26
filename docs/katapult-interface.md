# Katapult external interface (facts for Bullet)

Bullet firmware can hand a board back to the Katapult bootloader so that
Katapult's own flashtool can flash it (blt-0fv4). Bullet never speaks the
Katapult or Klipper protocol; it only needs the facts below.

Katapult is GPL-3.0. By a narrow exception granted by the project owner
(2026-11-26), its documentation and, where the documentation is silent, the
minimum of its source were consulted **only** for these external-interface
facts. No code, structure or comments were copied. Klipper source was not
read. Everything here is written in our own words.

Repository: `github.com/Arksine/katapult` (branch `master`, read 2026-11-26).
Legend: **doc** = stated in the README; **src** = read from the named source
file because the README does not say; **uncertain** = not confirmed.

## Staying in the bootloader after a reset

| fact | source | basis |
|---|---|---|
| Katapult enters the bootloader when: the application area is empty; a GPIO button is held (if built with that option); a rapid double reset (two resets within ~500 ms, if built with that option); or a request value is found in RAM at boot | README (menuconfig options, "automatically enters ... if the application area of flash is empty"); `src/bootentry.c` | doc + src |
| The request is a 64-bit value `0x5984E3FA6CA1589B`, compared as a native (little-endian on Cortex-M) `uint64` | `src/canboot.h` (value), `src/bootentry.c` (comparison width) | src |
| It is read from the last 8 bytes of RAM: address = RAM start + RAM size - 8 (the linker symbol `_stack_end`; Katapult's stack ends just below it) | `src/generic/armcm_canboot.c` (reads/writes the value at `_stack_end`), `src/generic/armcm_link.lds.S` (where `_stack_end` is) | src |
| STM32G0B1: RAM start `0x2000_0000`, size `0x24000` (144 KiB) in Katapult's config, so the slot is `0x2002_3FF8`..`0x2002_3FFF` | `src/stm32/Kconfig` | src |
| Katapult clears the value to 0 once it has decided to stay in the bootloader | `src/bootentry.c` | src |
| Reset type: any reset that keeps SRAM contents; Katapult itself uses a Cortex-M system reset (`SYSRESETREQ`) for its own application hand-off with the same mailbox. We use `SCB::sys_reset`. Katapult does not check the reset cause for the request | `src/generic/armcm_canboot.c`, `src/bootentry.c` | src; that SRAM keeps its contents across a G0 system reset is general STM32 behaviour, **not checked here, uncertain until tested** |
| A different value at the same slot (`0x7B06EC45A9A8243D`) is Katapult's "start the application" request; an application never needs to write it | `src/canboot.h`, `src/generic/armcm_canboot.c` | src |
| Katapult validates an application only by the first word at the application address being neither 0 nor 0xFFFFFFFF (the initial stack pointer) | `src/generic/armcm_canboot.c` | src |

Consequence for the application: it must not keep anything (stack, data) in
the last 8 bytes of RAM at the moment it writes the request. Bullet reserves
them in a Katapult build (see `fw/README.md`).

## Application offset on STM32G0B1

| fact | source | basis |
|---|---|---|
| Katapult on STM32G0 can be built with an 8 KiB (`0x2000`) or 4 KiB (`0x1000`) bootloader; the application then starts at `0x0800_2000` or `0x0800_1000` | `src/stm32/Kconfig` | src |
| Which of the two is the default for G0 | — | **uncertain**; the README says to match the application offset Katapult was built with. Bullet uses `0x2000` (the SKR Mini E3 V3.0 stock layout) and lets `BULLET_BOOTLOADER=katapult@0x1000` override it |

## USB enumeration

| fact | source | basis |
|---|---|---|
| Default USB ids of Katapult: VID `0x1d50`, PID `0x6177`; serial number from the chip id by default; all configurable at Katapult build time | `src/Kconfig` (README: "USB ids" option) | src (defaults), doc (configurable) |
| Manufacturer/product strings, hence the exact `/dev/serial/by-id/` name | — | **uncertain**; look for the new entry after the reboot |
| Katapult on USB is a CDC-ACM serial device (`/dev/ttyACM*`) | README (`flashtool.py -d <serial device>`) | doc |

## CAN

| fact | source | basis |
|---|---|---|
| CAN is supported on STM32 F-series, RP2040 and RP2350 only, so not on the G0B1 | README | doc |
| CAN flashing: `flashtool.py -i can0 -q` lists nodes, `flashtool.py -i can0 -f <bin> -u <uuid>` flashes | README | doc |

Bullet's CAN reboot request (blt-0fv4, not implemented) is our own design and
does not use Katapult's CAN messages.

## Flashtool

| fact | source | basis |
|---|---|---|
| `python3 flashtool.py -d <serial device> [-b <baud>] -f <file.bin>` flashes over USB/UART; `-f` defaults to `~/klipper/out/klipper.bin`; `-b` defaults to 250000 and only matters for UART | README | doc |
| `-r` requests the bootloader and exits; `-s` reports status without flashing; `-v` verbose | README (`-r`), `scripts/flashtool.py` (`-s`, `-v`) | doc + src |
| Over USB, flashtool performs the 1200-baud touch itself (open at 1200 baud, DTR up, DTR down, close) **only** for a device that it recognises as Klipper (Klipper's USB id or manufacturer string). For any other device, `-r` instead writes a Klipper-protocol request, which Bullet ignores. It then waits a few seconds for the device to re-enumerate as Katapult | `scripts/flashtool.py` | src |

Consequence: with Bullet running, the touch is done by hand (`stty`, see
`fw/README.md`), then flashtool is pointed at the Katapult device.

## What Bullet relies on

1. The 1200-baud touch is Bullet's own trigger (a widespread CDC-ACM
   convention, not a Katapult requirement).
2. On it, a Katapult build writes `0x5984E3FA6CA1589B` to the last 8 bytes of
   RAM and performs a system reset.
3. Katapult then stays in the bootloader and enumerates with its own USB ids;
   the user flashes with Katapult's flashtool.
