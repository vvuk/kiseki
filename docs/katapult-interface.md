# Katapult external interface (facts for Kiseki)

Kiseki firmware can hand a board back to the Katapult bootloader so that
Katapult's own flashtool can flash it (blt-0fv4). Kiseki never speaks the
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
the last 8 bytes of RAM at the moment it writes the request. Kiseki reserves
them in a Katapult build (see `fw/README.md`).

## Katapult and the independent watchdog (IWDG)

Checked 2026-11-27 for ksk-898b against `github.com/Arksine/katapult`
(default branch, commit `3b973a48`, dated 2026-10-01).

| fact | source | basis |
|---|---|---|
| Katapult's STM32 code neither starts, configures nor feeds the IWDG (no IWDG/watchdog register access anywhere under `src/stm32/` or the shared `src/*.c`; only the LPC176x and RP2040 ports have watchdog code) | search of `src/` | src |
| Katapult enters the application with its "start application" request + `NVIC_SystemReset`, then jumps from early boot code | `src/generic/armcm_canboot.c` (`application_jump`, `boot_start_application`) | src |
| With double-reset entry enabled, every boot waits up to ~500 ms in Katapult before the application starts | `src/bootentry.c` (`DOUBLE_CLICK_MAX_US`) | src |
| Katapult does not read the reset-cause flags (RCC_CSR), so Kiseki still sees them after Katapult hands over (they are cleared only by RMVF, which Kiseki writes) | `src/bootentry.c`, `src/stm32/stm32g0.c` | src (absence of access) |

STM32G0 facts this depends on (not Katapult facts):

| fact | source | certainty |
|---|---|---|
| Once started, a software-started IWDG cannot be stopped except by a reset | ST wiki "Getting started with WDG"; RM0444 IWDG chapter | high (stated by ST; RM0444 text not consulted: st.com did not serve the PDF here) |
| A **system reset** (software reset, reset pin, IWDG reset) returns the IWDG to its reset state (stopped) unless the option byte `IWDG_SW` selects the hardware watchdog, which restarts it after every reset | general STM32 behaviour; ST community answers; RM0444 "Reset" / "System reset" and IWDG "hardware watchdog" sections | **UNVERIFIED** against RM0444 wording; hardware test #45 checks it on the board |
| The board's option bytes select the software watchdog (`IWDG_SW` = 1, the factory default) | — | **uncertain**: not read from the board; if the hardware watchdog were selected, Katapult itself would be reset periodically and no Kiseki choice would matter |

Consequence (PROPOSED, `docs/decisions.md`): the IWDG is on in every build
by default. The reboot into Katapult is a system reset, which is expected
to stop the IWDG, so Katapult (which never feeds it) can flash for as long
as it likes. A `katapult` build prints a build warning until hardware test
#45 confirms this; `KISEKI_WATCHDOG=off` builds an image without the IWDG.

Stock SD-card bootloader: its behaviour with a running IWDG is
**unknowable** here (closed vendor binary). It only ever runs right after a
reset, and with the expected reset behaviour above the IWDG is stopped at
that point (power-on: always stopped). So it is in the same position as
Katapult and covered by the same hardware check (an SD-card flash after a
watchdog reset).

## Application offset on STM32G0B1

| fact | source | basis |
|---|---|---|
| Katapult on STM32G0 can be built with an 8 KiB (`0x2000`) or 4 KiB (`0x1000`) bootloader; the application then starts at `0x0800_2000` or `0x0800_1000` | `src/stm32/Kconfig` | src |
| Which of the two is the default for G0 | — | **uncertain**; the README says to match the application offset Katapult was built with. Kiseki uses `0x2000` (the SKR Mini E3 V3.0 stock layout) and lets `KISEKI_BOOTLOADER=katapult@0x1000` override it |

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

Kiseki's CAN reboot request (blt-0fv4, not implemented) is our own design and
does not use Katapult's CAN messages.

## Flashtool

| fact | source | basis |
|---|---|---|
| `python3 flashtool.py -d <serial device> [-b <baud>] -f <file.bin>` flashes over USB/UART; `-f` defaults to `~/klipper/out/klipper.bin`; `-b` defaults to 250000 and only matters for UART | README | doc |
| `-r` requests the bootloader and exits; `-s` reports status without flashing; `-v` verbose | README (`-r`), `scripts/flashtool.py` (`-s`, `-v`) | doc + src |
| Over USB, flashtool performs the 1200-baud touch itself (open at 1200 baud, DTR up, DTR down, close) **only** for a device that it recognises as Klipper (Klipper's USB id or manufacturer string). For any other device, `-r` instead writes a Klipper-protocol request, which Kiseki ignores. It then waits a few seconds for the device to re-enumerate as Katapult | `scripts/flashtool.py` | src |

Consequence: with Kiseki running, the reboot is done with `kiseki-cli
bootloader` (or the touch by hand with `stty`, see `fw/README.md`), then
flashtool is pointed at the Katapult device.

## What Kiseki relies on

1. The 1200-baud touch and the `kiseki/bootloader/enter` endpoint
   (`kiseki-cli bootloader`) are Kiseki's own triggers (the touch is a
   widespread CDC-ACM convention, not a Katapult requirement); both use the
   same reset path.
2. On it, a Katapult build writes `0x5984E3FA6CA1589B` to the last 8 bytes of
   RAM and performs a system reset.
3. Katapult then stays in the bootloader and enumerates with its own USB ids;
   the user flashes with Katapult's flashtool.
