# Klipper serial interface (facts for Kiseki)

What `ks-fw` needs in order to recognise a board running Klipper on a serial
port and ask it to reboot into Katapult: the block framing, the one
handshake command that every build has, the out-of-band bootloader
requests, and what the board does without Katapult. Nothing else of
Klipper's protocol is used or recorded.

Klipper is GPL-3.0. By clean-room exception 4 in `AGENTS.md` (user,
2026-12-19), a separate fact-extraction agent read Klipper's source at
commit `f4130aa9487b` (2025-05-30) for these interface facts only, and
wrote them in its own words. No Kiseki agent read Klipper, and no code,
structure or comments were copied. Everything here is in our own words,
from that agent's notes.

Legend: **src** = stated in the named Klipper source file (as reported by
the extraction); **inferred** = derived from it, not stated;
**computed** = worked out from the stated rules.

## Block framing

| fact | source | basis |
|---|---|---|
| A block is: length of the whole block (1 byte), sequence byte, payload, CRC (2 bytes, high byte first), sync byte `0x7E` | `src/command.h`, `src/command.c`, `klippy/msgproto.py` | src |
| Length 5 (no payload) to 64 bytes, so the payload is at most 59 bytes | `src/command.h` | src |
| Sequence byte = `0x10 \| (seq & 0x0F)`; a high nibble other than 1 is a framing error, in both directions | `src/command.c`, `klippy/msgproto.py` | src |
| The CRC covers the length byte, the sequence byte and the payload | `src/command.c` | src |
| CRC-16/MCRF4XX (reflected poly `0x8408`, init `0xFFFF`, no final xor): the same CRC as Katapult's frames (`docs/katapult-interface.md`), but sent **high byte first** | `src/generic/crc16_ccitt.c`, `klippy/msgproto.py` | src; check value `0x6F91` computed |
| Example: `identify offset=0 count=40` with sequence 0 is `08 10 01 00 28 5E 9F 7E`; with sequence 1, `08 11 01 00 28 42 24 7E` | — | computed |
| The board's expected sequence starts at 0 at reset and is kept until the next reset, across host connections | `src/command.c` | src |
| A valid block with another sequence is dropped and answered with a NAK; one with the expected sequence advances it (mod 16), its commands run, then the board sends an ACK | `src/command.c`, `src/generic/serial_irq.c` | src |
| ACK and NAK are the same 5-byte empty block carrying `0x10 \| next expected sequence` (after sequence 0: `05 11 8F 08 7E`). A host tells them apart by comparison: an empty block repeating the sequence last seen is a NAK | `src/command.c`, `klippy/chelper/serialqueue.c` | src |
| Every block the board sends carries its next expected sequence; a response already shows the advanced number | `src/command.c` | src |
| The board never retransmits, and the host does not acknowledge the board's blocks | `src/command.c`, `klippy/chelper/serialqueue.c` | inferred |
| Resynchronisation: a `0x7E` at the head of the receive buffer is dropped silently; any other framing error drops bytes up to and including the next `0x7E`; one NAK per run of errors until a valid block arrives | `src/command.c` | src |
| A host can put the board in sync by sending `0x7E` before its first block | `src/command.c`, `docs/Bootloader_Entry.md` | inferred |
| UART receive buffer 192 bytes, transmit 96; an overflow drops bytes, and the CRC failure forces a resend | `src/generic/serial_irq.c` | src |

## Payload encoding

| fact | source | basis |
|---|---|---|
| A command is its id, then its parameters in format order, without separators | `src/command.c`, `klippy/msgproto.py` | src |
| Integers use one variable-length encoding: 7 bits per byte, most significant group first, bit 7 set on every byte but the last; a first byte with bits 6 and 5 both set is negative (sign-extended) | `src/command.c` | src |
| Lengths: 1 byte for -32..95, 2 for -4096..12287, 3 for -2^19..3*2^19-1, 4 for -2^26..3*2^26-1, else 5. Examples: 0 `00`, 40 `28`, 95 `5F`, 96 `80 60`, -1 `7F`, 128 `81 00`, 300 `82 2C` | `src/command.c`; examples computed | src |
| Strings and buffers: a length byte, then the bytes, no terminator | `src/command.c`, `klippy/msgproto.py` | src |
| Command id 0, an id past the build's table, or a parameter running past the block **shuts the board down** (outputs go to their configured shutdown values) | `src/command.c` | src (trigger); effect inferred |

## Identify and the data dictionary

| fact | source | basis |
|---|---|---|
| Fixed in every build: id 1 = `identify offset=%u count=%c`, id 0 = `identify_response offset=%u data=%.*s`. Every other id depends on the build and may change with each build | `klippy/msgproto.py`, `scripts/buildcommands.py` | src; "may change" inferred |
| Request `01 <offset> <count>`; reply `00 <offset> <length> <data>`, up to `count` bytes of the dictionary from `offset`. An offset at or past the end gives an empty reply, which ends the read. Klipper's host uses 40-byte chunks | `src/basecmd.c`, `klippy/serialhdl.py` | src; wire form inferred |
| `identify` reads constant data only, changes no state but the sequence number, and is allowed while the board is shut down | `src/basecmd.c`, `src/command.c` | src |
| The dictionary is compact JSON compressed as a zlib stream (RFC 1950: header and Adler-32), level 9 | `scripts/buildcommands.py` | src |
| Top-level keys: `commands`, `responses`, `output` (debug builds), `enumerations`, `config`, `version`, `build_versions`, `app` (`"Klipper"`), `license` (`"GNU GPLv3"`). Older builds may lack `app` | `scripts/buildcommands.py` | src; the older builds inferred |
| `config.MCU` names the chip family: `stm32g0b1xx`, `stm32h723xx`, `stm32h750xx`, `stm32f103xe` (every F103 and N32G45x build), `rp2040` | `src/generic/armcm_boot.c`, `src/stm32/Kconfig`, `src/rp2040/Kconfig` | src |
| UART builds have `config.SERIAL_BAUD` and `config.RECEIVE_WINDOW` (192); USB builds have no `SERIAL_BAUD` | `src/generic/serial_irq.c`, `src/generic/usb_cdc.c` | src; USB inferred |
| `get_config` (allowed in shutdown; id from the dictionary) replies `config is_config=%c crc=%u is_shutdown=%c move_count=%hu`: whether a host configured the board and whether it is shut down | `src/basecmd.c` | src |
| Whether Katapult is installed is **not** in the dictionary | — | not found |

## Reboot into the bootloader

| fact | source | basis |
|---|---|---|
| No dictionary command enters the bootloader on a UART or USB board; the requests are out of band | `src/generic/serial_irq.c`, `src/generic/usb_cdc.c`, `docs/Bootloader_Entry.md` | src |
| UART: exactly these 32 bytes: `0x20 0x1C 0x20`, ASCII `Request Serial Bootloader!!`, `0x20 0x7E`. The board reads it as a 32-byte block with a valid sequence byte and a wrong CRC; the framing error drops exactly those 32 bytes, and when they are this string the board enters the bootloader | `src/generic/serial_irq.c`, `src/command.c` | src; the CRC values computed |
| The string must start at the head of the receive buffer: send `0x7E` first | `docs/Bootloader_Entry.md`, `src/command.c` | src |
| The UART check exists only on the UART receive path | `src/generic/serial_irq.c` | src |
| USB CDC: line coding 1200 baud with DTR cleared (checked after every line-coding and control-line request); Klipper's own tool raises DTR, sets 1200, drops DTR and closes. This is Kiseki's 1200-baud touch | `src/generic/usb_cdc.c`, `scripts/flash_usb.py` | src |
| Both requests act at once, whatever the board does (shut down, configured, printing); interrupts go off, no shutdown handler runs, and the board resets | `src/generic/serial_irq.c`, `src/generic/usb_cdc.c`, `src/generic/armcm_reset.c` | src |
| The board may queue a NAK before it resets; whether it is sent is not guaranteed. Nothing else is answered | `src/command.c`, `src/generic/armcm_reset.c` | inferred |
| Builds for STM32, RP2040, SAM, SAMD and LPC176x always support the request; AVR and HC32F460 ignore it | `src/*/Kconfig` | src; the ignoring inferred |
| How Klipper finds Katapult (ARM): it reads the vector table at the boot flash address (STM32 `0x0800_0000`, RP2040 `0x1000_0100`); Katapult is present when the 64-bit value ending just before the reset handler (address of vector word 1, minus 9) is `0x21746F6F426E6143` ("CanBoot!"). It then writes Katapult's request `0x5984E3FA6CA1589B` at the address in vector word 0 (Katapult's initial stack pointer) and resets | `src/generic/armcm_reset.c` | src; that the slot is the end of RAM is Katapult's fact (`docs/katapult-interface.md`) |
| **Without Katapult** (no bootloader, no signature, misaligned): STM32 G0, F0, F4, F7 and H7 reboot into the chip's ROM USB DFU loader (a flag in RAM, then early boot jumps to the ROM); F4 first tries a HID bootloader, by the flash-start option; F1 goes to a HID or stm32duino bootloader, never ROM DFU; RP2040 reboots into the ROM's USB boot (mass storage and PICOBOOT) | `src/stm32/stm32*.c`, `src/stm32/dfu_reboot.c`, `src/stm32/stm32f1.c`, `src/stm32/stm32f4.c`, `src/rp2040/main.c` | src |
| Klipper's documentation warns that on some boards (Octopus Pro v1 named) entering DFU can power a heater | `docs/Bootloader_Entry.md` | src |
| After the reset the outputs are at the chip's reset state, and Katapult or the ROM loader owns the pins | — | inferred; which outputs come up energised in ROM DFU or BOOTSEL is board hardware, **not known** |
| The dictionary command `reset` (allowed in shutdown) writes Katapult's "start the application" value `0x7B06EC45A9A8243D` to the slot and resets, so Katapult starts Klipper at once | `src/generic/armcm_reset.c` | src |

## Baud and a running Klipper host

| fact | source | basis |
|---|---|---|
| UART default 250000 baud, changed only under low-level build options; USB ignores the baud except for the 1200 trigger | `src/Kconfig`, `src/generic/usb_cdc.c` | src |
| Klipper's host opens its port exclusively (`TIOCEXCL`), so another process's open fails while it runs; root may bypass that (Linux) | `klippy/serialhdl.py` | src; the open error and root bypass inferred |
| Two hosts on one link share one sequence counter: each sees the other's blocks NAKed, and garbage read as a bad command id shuts the board down | `src/command.c` | inferred |
| A running Klipper host shuts down when the board restarts ("spontaneous restart") or stays away (lost communication) | `src/sched.c`, `klippy/mcu.py` | src; the second inferred |

## Open points

| point | consequence for Kiseki |
|---|---|
| whether a NAK gets out before the reset | ignored: the host waits for Katapult, not for a reply |
| whether older builds lack `app` | a dictionary without `app` is not taken as Klipper (`docs/proposals/firmware-backup-proposal.md`, slice 4) |
| which outputs a board energises in ROM DFU or BOOTSEL | the reason the reboot is refused unless Katapult is confirmed installed, and the message on a missing Katapult says to switch the board off |
| `TIOCEXCL` bypass by root | `ks-fw` is not run as root (`docs/user/05-flashing.md`) |
