# Flashing an RP2040 over CAN

Status: DECIDED design (user, 2026-12-22). Nothing here is built. The four
points under "Decisions" are the user's; the rest is PROPOSED. The first
board is the Mellow Fly SHT36 V3. Read [../rp2040.md](../rp2040.md) "Image in SRAM" and "Safe
states", and [../katapult-interface.md](../katapult-interface.md) first.

## The proposal in short

Use the Katapult bootloader that the board ships with, as every STM32
toolhead on CAN already does. Kiseki's image moves behind it, 16 KiB into
flash, and `ks-fw flash` writes it with the CAN client it already has.
Kiseki adds one thing of its own: the image checks that it is complete
before it runs, and hands the board back to Katapult when it is not.

| it is | it is not |
|---|---|
| a second place for the RP2040 image, chosen by `bootloader "katapult"` | a change for boards on USB: the Eddy USB and the SKR Pico keep their image, build hash and way of flashing |
| the same command and procedure as an EBB36 on CAN | a bootloader of our own |
| a bootloader entry over the existing `kiseki/bootloader/enter` | a wire or evaluator change: `SCHEMA_HASH` stays |

## The three ways compared

- **A. Factory Katapult.** The image is linked behind it.
- **B. Own bootloader.** A small second program on `rp-pio-can`, speaking
  Katapult's external protocol so that the host side stays the same.
- **C. Two slots.** The running firmware receives the new image into the
  other half of flash; a small loader in the boot path starts it.

C is best built without the copy from one half to the other. The image runs
from SRAM, so a loader can check either slot and copy it straight there. The
same image file then works in both slots, and the old one stays intact.

| | A. Katapult | B. own bootloader | C. two slots |
|---|---|---|---|
| new code, estimated | 800 lines | 2 000 lines and a second image to maintain | 2 500 lines |
| host side | exists | exists | new flow, simulator support |
| wire | none | none | new endpoints, frozen from then on, because an old firmware must accept a new host's image |
| new `unsafe` | the boot assembly grows; no new item | raw copy and jump, flash writes: about 4 items | the same, about 4 items |
| flash used | 16 KiB for Katapult | 32 to 64 KiB reserved; its size is unmeasured | 64 KiB, and two slots of 256 KiB |
| first install | none if the factory Katapult is still there, else once over USB | once over USB, on every board | once over USB, on every board |
| power or bus lost during the write | stays in, or returns to, Katapult, except in a window of tens of ms | the same, without the window | the old image is untouched |
| a new image that starts but has no working link | BOOT button, unless it crashes repeatedly (slice F4) | the same | returns to the old image by itself |
| who drives the pins during the write | nobody: reset state | our code, safe levels | our code, safe levels |
| flash written by | Katapult | our bootloader | the running firmware |
| testable without hardware | host flow, linking, check value | also the bootloader's logic | nearly everything, in virtual time |

**Why A.** It is the least new code in the place where a mistake costs a
trip to the toolhead. A board as delivered needs no USB cable at all, and
the user has one procedure for every CAN board. It adds no flash-writing
code to Kiseki.

**Why not B.** It costs the most upkeep for what Katapult already does. Its
real gain is safe pin levels during the write.

**Why not C now.** It recovers best and is the one to build if A fails on
the bench ("Risks") or if recovery without the BOOT button becomes a
requirement. It costs about three times as much and freezes new endpoints.

**The licence and the clean room.** Katapult is GPL-3.0. It stays a separate
program that is already on the board and is spoken to over the bus, exactly
as on the STM32 boards. Kiseki neither ships nor links it. The facts used
here come from its documentation and its non-CAN source, and are recorded in
[../katapult-interface.md](../katapult-interface.md) "RP2040". Its CAN
source was not read.

## Layout

| flash | contents |
|---|---|
| `0x1000_0000` to `0x1000_00FF` | Katapult's second-stage boot code, which the ROM checks and runs |
| `0x1000_0100` to `0x1000_3FFF` | Katapult |
| `0x1000_4000` | Kiseki's vector table, then its boot code, then the image |

The image has no second-stage boot code of its own in this layout. The
start address is fixed at 16 KiB in Katapult's RP2040 build options.
Katapult reports it in its CONNECT reply, and `ks-fw` refuses a mismatch as
it does today. Katapult itself refuses a write below that address.

In the SRAM nothing moves. Katapult reads its request at `0x2004_1C00`, in
SRAM5. Kiseki's RAM region ends at `0x2004_0000`, so the slot is free.

## Choosing it

The printer config already has the override:

```kdl
bootloader "katapult" offset=0x4000
```

For an RP2040 it is refused today. It becomes valid with exactly this
offset. The board file keeps `bootloader "none"`, so the same board on USB
is unaffected. An RP2040 on CAN with `none` still builds and is still
flashed by hand over USB.

## Boot

The reset vector of an image behind Katapult points at the boot code, not at
cortex-m-rt's `Reset`. This matters: `Reset` is linked after the whole image,
so an interrupted write can leave it missing or old.

1. Stop the watchdog, reset SIO and core 1, set the safe pin levels, as
   today.
2. Compute the CRC-32 of the image in flash and compare it with the value in
   the image's header. `ks-fw` writes length and CRC there after the link.
3. Equal: go on to `Reset` and the copy into SRAM, as today.
4. Different: write Katapult's request and reset. The board waits in
   Katapult and can be flashed again.

An image without the stamp (length 0, from a plain `cargo build`) skips the
check. The CRC takes about 50 ms at 125 MHz (estimated, 160 KB).

The boot code cannot assume freshly reset peripherals: Katapult starts the
application after a processor reset, which on this chip leaves the
peripherals as they were. The first step puts CAN TX back under SIO at
high, whatever Katapult's PIO was doing. `embassy_rp::init` resets the rest.

## Entering the bootloader

The image reports `BootloaderKind::Katapult`. On `kiseki/bootloader/enter`
fw-core does what it does today: refuses while a stream runs, otherwise
stops motion, releases the drivers and turns the heaters off. After the
reply has left, the supervisor:

1. applies the terminal force, holds core 1 in reset and stops the watchdog;
2. clears its watchdog mark, so that this does not count as a timeout;
3. writes the request and resets the processor.

The request slot is a static that the linker script places, as on the
STM32, so it needs no `unsafe`. `kiseki/bootloader/enter` and
`kiseki/chip-id` are frozen, so a new host can flash an old firmware. The
chip id is the flash chip's 8-byte id, from which `ks-fw` already computes
Katapult's UUID.

## Does a flash write need core 1 held?

Not in A: Kiseki is not running when Katapult writes. For C the answer is:

- During an erase or a program nothing may read flash: neither core, nor
  DMA. The Kiseki image satisfies this by itself, because all code, constants
  and the vector table are in SRAM once it has booted.
- So neither core 1 nor interrupts would have to stop for the flash's sake.
  Holding core 1 in reset is still right, as a guard and because nothing
  should move.
- embassy-rp's flash driver cannot be used as it is. It pauses core 1
  through an interrupt that Kiseki's core 1 keeps disabled, and would wait
  for ever. It works only after `core1::stop`.

## What happens when something fails

| when | result | recovery |
|---|---|---|
| power, bus or host lost before the first page is written | the old image is whole and starts at the next power-on | run `ks-fw flash` again |
| bus or host lost during the write | Katapult keeps waiting | run it again |
| power lost during the write | the check fails, the board returns to Katapult | run it again |
| power lost while the first 4 KiB are written, after the vector table and before the boot code is complete | Katapult sees an application and starts a broken one | BOOT button and USB |
| the wrong image for the board | `ks-fw` refuses it by chip, start address and the must-match word, as for every board | |
| the image starts, but another hash comes back | reported as failed, as for every board | flash again |
| the image crashes before its link works | the watchdog restarts it for ever; with slice F4 it goes to Katapult after three times | F4: flash again; else BOOT |
| the image runs but its link does not | silent on the bus | BOOT button and USB |
| Katapult is missing or damaged | the board does not start or is not on the bus | BOOT and USB: Katapult again |

The unprotected window is three or four pages of 256 bytes, some tens of
milliseconds (estimated) in a write of several seconds. The first row holds
because Katapult erases each 4 KiB sector only as it reaches it. It also
collects a 256-byte page before it writes, so the last page is on flash only
after EOF.

The BOOT button always works: the ROM reads it before it looks at flash.

## Pins

| state | heater, fans | driver ENABLE | CAN TX |
|---|---|---|---|
| request accepted, before the reset | driven off, fans low within 150 ms | driven off | driven high |
| from the reset until Katapult has set up its pins | pad pull-downs | floats between the pad's pull-down and the board's pull-up | pad pull-down only |
| in Katapult | pad pull-downs | as above | Katapult's |
| our boot code onwards | driven off | driven off | driven high |

The heater is off throughout, as in the ROM bootloader today. The fan of a
hot nozzle stops for the whole write, as it does when an STM32 toolhead is
flashed. The user guide should say to let the hotend cool first.

**CAN TX is the open point.** Katapult can wait 0.5 s for a double reset at
every boot, before it sets up CAN, with only the pull-down on TX. Today that
state lasts milliseconds. Whether Mellow's build has the wait, and whether
the transceiver reads the level as low, is not known. Many transceivers
release the bus by themselves after a few milliseconds; whether this one
does is not known either. The remedy is the same as in
[../rp2040.md](../rp2040.md) "CAN TX": a pull-up on the board.

## First install, and going back

| the board | what to do |
|---|---|
| as delivered | flash over CAN, naming the board by its Katapult UUID. Its Katapult runs at a fixed bit rate, 1 Mbit/s from the factory, and the bus must match |
| runs Kiseki or anything else written from the start of flash | Katapult is gone. Once: hold BOOT, plug in USB, copy a Katapult `.uf2` for the right bit rate, Mellow's or one of your own build; then flash over CAN |
| back to a USB-only image | hold BOOT, plug in USB, copy the image built with `bootloader "none"`. This replaces Katapult |

Kiseki's present procedure for this board replaces Katapult, so a board
that has had a Kiseki image needs the second row.

## Identity and the build hash

The bootloader offset is part of the must-match word, and 16 KiB already has
a code. So an SHT36 V3 image behind Katapult and one without are different
builds, and neither is taken for the other. No table changes. Images with
`bootloader "none"` keep their hash, so no board has to be flashed again.

## Costs

| | |
|---|---|
| flash | 16 KiB for Katapult, about 200 bytes of boot code; the image is 160 468 bytes with `precise-pio`, in a window of 2 032 KiB |
| RAM | 8 bytes in SRAM5, outside the image's region |
| wire, CPU while running | none |
| boot | the CRC, about 50 ms, plus Katapult's own time, up to 0.5 s if it waits for a double reset (unmeasured) |
| a flash run | about 10 s for write and read-back at 1 Mbit/s (estimated from 64-byte blocks; unmeasured) |

## Build plan

| slice | what | size | needs |
|---|---|---|---|
| F1 | bench, unattended, no new code: with a factory Katapult on the board, list it on the bus and connect with the existing client; record start address, block size, MCU name and version; measure CAN TX and the time from power-on to the first frame | none | the board on a CAN bus |
| F2 | the image: `build.rs` (offset layout, reset vector, request slot), boot check, bootloader entry, the stamp in `kiseki-fwbuild`, the config rule, `fw/check-rp-ram.sh`, a test config, `cargo fw plan` lines | 450 lines | F1 |
| F3 | the host: `choose_method`, `flash` over every device, messages, an RP2040 Katapult in the flash tests, user guide | 250 lines | F2 |
| F4 | after three watchdog resets in a row without a host session, go to Katapult (a count in a watchdog scratch register) | 100 lines | F2 |
| F5 | the hardware tests below | | F2 to F4 |

F2 touches `fw/kiseki-fw-rp`, `fw/kiseki-fw-support`, `kiseki-config` and
`kiseki-fwbuild`; F3 `kiseki-flash` and `kiseki-fwbuild`.

F1 comes first because it can overturn the choice cheaply.

## Tests

Without hardware:

- the host flow against the simulated Katapult, in virtual time: an RP2040
  with 64-byte blocks and pages written late, the bus lost at any block, a
  second run that finishes the job, a wrong start address refused;
- the linked image, by `fw/check-rp-ram.sh`: the vector table at
  `0x1000_4000`, the reset vector and all code used before the check inside
  the first 4 KiB sector, the request slot at its address;
- the stamp: `ks-fw`'s CRC against a second implementation, and an image cut
  at every sector is found incomplete;
- build hashes: the Eddy USB, the SKR Pico and the SHT36 V3 on USB
  unchanged.

The boot assembly itself, and everything Katapult does on this chip, can
only be tested on the board. Hardware tests to file with F2 and F3:

1. flash over CAN from the factory state, then again from Kiseki; the
   build hash comes back;
2. cut the power at several points of the write; each time the board
   returns on the bus and takes the image;
3. pull the CAN cable during the write; run again;
4. heater, fan, ENABLE and CAN TX on the analyser from the request to the
   first frame of the new image;
5. a watchdog reset behind Katapult: the image comes back once and does not
   loop.

## Risks

| risk | how it shows | answer |
|---|---|---|
| the watchdog is still armed after it has fired, and Katapult does not stop it. Our boot code stops it first thing today, but Katapult now runs before it; the datasheet says only that the block keeps its state through such a reset | the board resets again and again in Katapult after a watchdog reset | hardware test 5, before anything prints with it. If so, C, or a Katapult built for this |
| CAN TX low for up to 0.5 s at every boot | other nodes go bus-off when this board restarts | F1; a pull-up |
| Mellow's build differs from upstream (start address, rate, an old version) | F1 | the CONNECT reply decides; an upstream build once over USB |
| the ROM or Katapult overwrites the request slot | the board starts the old image instead of waiting | hardware test 1. The slot is Katapult's own choice, and it keeps clear of the 256 bytes the ROM uses at the end of SRAM5 |
| nothing of the RP2040's CAN link has run on hardware | | its hardware tests come first |

## Where older text disagrees

- [../rp2040.md](../rp2040.md) "Image, flash and boot" says that Katapult on
  the RP2040 is not supported. This proposal would change that.
- [rp2040-can-proposal.md](rp2040-can-proposal.md) says `ks-fw flash`
  refuses the device and that the image refuses to enter a bootloader. Both
  stay true for `bootloader "none"`.
- [../katapult-interface.md](../katapult-interface.md) gives the request
  address as the last 8 bytes of RAM. On the RP2040 it is 1 KiB lower.

OPEN: whether other RP2040 toolheads ship Katapult with the same start
address (upstream allows no other); whether the RP2350, where Katapult has
its own double-reset and boot code, can use the same image layout.

## Decisions

By the user, 2026-12-22:

1. **An RP2040 on CAN is flashed through Katapult**, the one the board ships
   with. An image that starts but cannot talk needs the BOOT button.
2. **The config says that the board has Katapult**, with
   `bootloader "katapult" offset=0x4000`. It is never assumed: a board that
   has had a Kiseki image written from the start of flash has lost its
   Katapult, and an image built for one would not start.
3. **A board that crashes three times in a row waits in its bootloader.**
4. **A lost Katapult comes from Mellow or from the user's own build.** The
   user guide links to Mellow's download and says what an own build has to be
   set to (RP2040, start address of the application, CAN pins, bit rate).
   Kiseki ships no copy.
