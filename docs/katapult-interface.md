# Katapult external interface (facts for Kiseki)

Kiseki firmware can hand a board back to the Katapult bootloader so that
Katapult's own flashtool can flash it (blt-0fv4). Kiseki never speaks the
Katapult or Klipper protocol; it only needs the facts below.
(Since flash slice 2, ksk-ymwh: `cargo fw flash ...` speaks
Katapult's documented flash protocol over USB serial with its own client,
section "Flash protocol" below and "What the flash client relies on";
built and tested on the simulator only.)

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
| Katapult on the SKR Mini E3 V3.0 here enters on a quick double reset: two quick probe resets left the board in the bootloader, one more reset booted the application. Tooling consequence: leave a pause (over ~500 ms) between resets | user statement; observed 2026-11-29 on the bench SKR | observed |
| Katapult does not read the reset-cause flags (RCC_CSR), so Kiseki still sees them after Katapult hands over (they are cleared only by RMVF, which Kiseki writes) | `src/bootentry.c`, `src/stm32/stm32g0.c` | src (absence of access) |

STM32G0 facts this depends on (not Katapult facts). RM0444 (STM32G0x1
reference manual) read 2026-11-27 through a **third-party HTML mirror**
(`docs.dirba.io/rm0444-stm32g0x1/`, revision not shown); st.com did not
serve the PDF here. Section numbers as in the mirror.

| fact | source | certainty |
|---|---|---|
| "Once running, the IWDG cannot be stopped." | RM0444 §28.3.1 (mirror) | high (manual text) |
| With the hardware watchdog option selected, "the watchdog is automatically enabled at power-on" | RM0444 §28.3.3 (mirror) | high |
| The IWDG counter in debug mode "either continues to work normally or stops, depending on the configuration" (DBGMCU) | RM0444 §28.3.5 (mirror) | high |
| Starting the IWDG forces the LSI on; it cannot be disabled afterwards | RM0444 §5.2.14 (mirror) | high |
| "A system reset sets all registers to their reset value unless otherwise specified in the register descriptions"; sources: NRST low, WWDG, IWDG, software reset, low-power security reset, option byte loader reset, POR/BOR | RM0444 §5.1.2 (mirror) | high |
| On a power reset caused by Standby/Shutdown exit, "Registers outside the V_CORE domain (RTC, WKUP, IWDG, and Standby/Shutdown mode control) are not impacted" | RM0444 §5.1.1 (mirror) | high; note it places the IWDG **outside** the core domain |
| **Whether a system reset (software reset, NRST) stops a software-started IWDG** | not stated: §28 says only that it cannot be stopped; §5.1.2's "all registers" is generic, and §5.1.1 puts the IWDG outside the V_CORE domain, which makes survival across a system reset plausible. A community report on another family (H7) describes the IWDG continuing after a software reset | the manual does not settle it; **measured 2026-12-02 on the SKR Mini E3 V3.0 (STM32G0B1), hardware test #45: it stops.** After the firmware's software reset into Katapult with the IWDG running (500 ms timeout), Katapult stayed enumerated for 12 s twice and flashed. Not measured on another chip family |
| The board's option bytes select the software watchdog (factory default) | — | uncertain, not read from the board; with the hardware watchdog selected, Katapult itself would be reset periodically |

Consequence. If the IWDG survived the reset
into Katapult, Katapult (which never feeds it) is reset after 0.5 s; it has
already cleared its request slot, so the application starts again and the
image can never be flashed through Katapult. The `watchdog "off"`
fallback would itself need Katapult. Software cannot stop a started IWDG
(RM0444 §28.3.1, mirror). The firmware never jumps to the bootloader; it
**resets** into it (request word + system reset), and that reset is what is
expected to stop the watchdog. Recovery if it does not:
(a) **power-cycle** the board: a power-on reset certainly stops the IWDG,
and the application has not run yet, so Katapult starts with the watchdog
off; enter Katapult right then, before Kiseki starts: hold the bootloader
button through power-on (if that Katapult build has one), or press reset
once within Katapult's ~0.5 s double-reset window after power-on (if built
with double-reset detection; the power-on counts as the first reset); then
flash a `watchdog "off"` image. (b) A plain double press of reset
**without** the power cycle does not help: the first press already reboots
into Kiseki, which starts the IWDG, and a pin reset is just another system
reset. (c) SWD (`cargo fw debug-run --board btt-skr-mini-e3-v3.0 --config-node
'firmware { watchdog #false }' --dead-board`, writes only from
`0x0800_2000`; the board in Katapult does not answer, so its state is
unknown and the run asks on a terminal) is the last resort. No
application-side mechanism removes the dependency: the firmware does not
run while Katapult flashes, so it cannot feed or stop the IWDG then, and a
timeout long enough for a whole flashing session (the IWDG maximum is about
32 s at /256) would no longer catch hangs usefully. Until test #45 the IWDG was off by default in `katapult` builds (2026-11-27).
Since 2026-12-03 (user decision, `docs/decisions.md`) **the IWDG is on in
every image**, every bootloader (`watchdog "off"` /
`firmware { watchdog #false }` opts out, with a build warning). Measured on
the SKR Mini E3 V3.0 only (#45); the EBB36 (#88) and the Octopus H723
(#110) are not measured, and on such a board the recovery above applies if
the IWDG did survive.

Stock SD-card bootloader: its behaviour with a running IWDG is
**unknowable** here (closed vendor binary). It runs after every reset, also
after a watchdog reset; an SD-card flash normally happens at power-on, when
the IWDG is stopped. If the IWDG survives system resets, an SD-card flash
started right after a reset (not a power cycle) could be cut off by it:
flash from the SD card after a power cycle.

Reset flags with Katapult in front: Katapult hands over to the application
with its own software reset, so a Kiseki image behind Katapult always sees
`software` (and usually `pin`) set and cannot tell a Katapult hand-off from
its own reboot request; `independent_watchdog` and `power` remain
meaningful.

## Application offset on STM32G0B1

| fact | source | basis |
|---|---|---|
| Katapult on STM32G0 can be built with an 8 KiB (`0x2000`) or 4 KiB (`0x1000`) bootloader; the application then starts at `0x0800_2000` or `0x0800_1000` | `src/stm32/Kconfig` | src |
| Which of the two is the default for G0 | `src/stm32/Kconfig` (read 2026-11-27): the application-start `choice` has **no `default` line**; 8 KiB is its first entry, which Kconfig selects when nothing else is chosen | src; the README says to match the application offset Katapult was built with. Kiseki uses `0x2000` (also the SKR Mini E3 V3.0 stock layout) and lets `bootloader "katapult@0x1000"` override it |

## Application offsets on other chips (board files, 2026-11-27)

Read 2026-11-27 from `src/stm32/Kconfig` (commit not shown by the page).
No application-start choice has a `default` line; "first" = the entry
Kconfig selects when the user changes nothing (inference, not a statement
of the file). The user must build Katapult with the board file's offset.

| chip | application-start choices | first (used by Kiseki) |
|---|---|---|
| STM32G0B1 (SKR Mini E3 V3.0, EBB36) | 8 KiB `0x2000`, 4 KiB `0x1000` | `0x2000` |
| STM32F446, STM32F407, STM32F429 (Octopus V1.1) | 32 KiB `0x8000`, 16 KiB `0x4000` | `0x8000` |
| STM32H723 (Octopus V1.1 H723) | 128 KiB `0x20000` only | `0x20000` |

The F4 and H723 values equal the vendor SD-card bootloaders' offsets noted
in the Octopus board files.

## STM32H723 (Octopus V1.1 H723)

Read 2026-11-27 from `src/stm32/Kconfig` and `src/stm32/Makefile`
(`master`, commit not shown), for ksk-rm47.

| fact | source | basis |
|---|---|---|
| RAM for every STM32H7: start `0x24000000` ("Use AXI SRAM to persist reboot flag"), size `0x20000` (128 KiB); so the request slot is `0x2401_FFF8`..`0x2401_FFFF` | `src/stm32/Kconfig` (`RAM_START`, `RAM_SIZE` defaults `if MACH_STM32H7`) | src |
| Application start on the H723: the 128 KiB offset (`0x08020000`) is the only choice offered besides none | `src/stm32/Kconfig` (`STM32_APP_START_20000`, "128KiB offset" `if MACH_STM32H7 && !MACH_STM32H750`) | src |
| USB on the H7 uses the OTG core; on the H723 only "USB (on PA11/PA12)" is offered (PB14/PB15 is H743/H750 only) | `src/stm32/Kconfig` (`HAVE_STM32_USBOTG`, `STM32_USB_PA11_PA12`) | src |
| Flash size default for the H723: `FLASH_SIZE` `0x40000` (256 KiB) `if MACH_STM32H723`; behind the 128 KiB offset a default Katapult writes at most 128 KiB of application, although the chip has 384 KiB after the offset | `src/stm32/Kconfig` (`FLASH_SIZE`), read in review 2026-11-27 | src |
| Kiseki assumes a Katapult built for the chip's whole flash on every board (H723ZE: `CONFIG_FLASH_SIZE=0x80000`, writing `0x08020000..0x08080000`, 384 KiB), and does not model Katapult's default: the writable window is the chip's flash after the offset (`kiseki_board::model::Mcu::window_end_kib`; user decision 2026-12-05). Katapult reports no flash size, so nothing checks this. With a default H723 Katapult, an image over 128 KiB reaches an address past Katapult's end, which Katapult rejects (assumption 6): the write fails part-way, the board stays in Katapult with no runnable application, and the recovery is to rebuild Katapult for the whole flash and flash again. On the G0B1 the window is likewise the chip's flash; Katapult's G0B1 default is not recorded here, but hwtest 231 (2026-12-02) wrote and verified a 132 312-byte SKR image from `0x08002000` (ending near `0x08022500`) | Kiseki (`docs/decisions.md`, 2026-12-05) | decision |
| Katapult's "GPIO pins to set at startup" option drives the listed pins during Katapult's own wait, before Kiseki runs: leave it empty on boards whose power outputs are held off by pull-downs (the Octopus) | Katapult menuconfig option, as named in the H7 review (not re-read here) | review |
| The same linker script (`src/generic/armcm_link.ld`) serves every STM32, so the slot rule "last 8 bytes of RAM" holds for the H7 too | `src/stm32/Makefile` | src |

Kiseki's H723 image therefore links RAM as the AXI SRAM `0x2400_0000`,
128 KiB, with the slot as its own region (as on the G0).

### The H7 entry path and the request write (ksk-rjfh)

Read 2026-12-05 at commit `bc1ecea`, the commit of the Katapult the user
built for the Manta (`v0.0.1-96-gbc1ecea`): `src/generic/armcm_canboot.c`,
`src/bootentry.c`, `src/generic/armcm_link.lds.S`, `src/stm32/stm32h7.c`,
`src/stm32/dfu_reboot.c`, `src/stm32/Kconfig`, `src/canboot.h`.

| fact | source | basis |
|---|---|---|
| The slot is the linker symbol `_stack_end` = `RAM_START + RAM_SIZE - 8`; `.stack` and an 8-byte `.reserved` are both `NOLOAD`, so Katapult's own startup never writes the slot (its `.data` copy and `.bss` clear end below its stack) | `armcm_link.lds.S` | src |
| H7 defaults unchanged at this commit: `RAM_START 0x24000000` ("Use AXI SRAM to persist reboot flag"), `RAM_SIZE 0x20000`: slot `0x2401_FFF8`, as in Kiseki's ELF (`nm`). A user who changed only `FLASH_SIZE` keeps this slot | `src/stm32/Kconfig` | src |
| The first thing the reset handler does is read the slot as one `uint64` (for the "start application" value); the bootloader request (`0x5984E3FA6CA1589B`, native little-endian `uint64`, low word at the lower address) is compared later in `bootentry_check`, after `SystemInit` and the clock setup; neither touches the AXI SRAM. The reset cause is not read | `armcm_canboot.c` (`reset_handler_stage_two`), `bootentry.c`, `stm32h7.c` (`armcm_main`, `clock_setup`) | src |
| On the H7 Katapult enables the I- and D-cache in its clock setup (`SCB_EnableDCache` invalidates, it does not clean, so the read sees RAM) and writes its own slot values as one `uint64` store followed by a D-cache clean (`__CORTEX_M == 7`) | `stm32h7.c` (`clock_setup`), `armcm_canboot.c` (`boot_set_bootup_code`) | src |
| `dfu_reboot_check` is empty on the STM32 port (it reads nothing) | `src/stm32/dfu_reboot.c` | src |

So this Katapult build does read the slot Kiseki writes, with the same value
and byte order; nothing for the user to change in Katapult.

STM32H7 facts (not Katapult's), RM0468 Rev 3:

| fact | source |
|---|---|
| SRAM ECC: 7 bits per 32-bit word, but **8 bits per 64-bit word for the AXI SRAM** and ITCM | §2.4 "Embedded SRAM", p. 140 (also §3.2, p. 144) |
| "When a half word is written to an internal SRAM (except DTCM and ITCM) and a reset occurs, this half word is not really written to the SRAM after reset. This due to the ECC behavior." The read-back it recommends is for DTCM and ITCM | §2.4, p. 140 |
| The AXI SRAM is AXI target 7 with a 64-bit data bus; it accepts byte, half-word, word and double-word (64-bit) accesses | §2.2.3, Table 4 "AMIB configuration", p. 113; §2.4, p. 140 |
| The first 128 KiB at `0x2400_0000` are AXI SRAM under every `TCM_AXI_SHARED` setting (the shared 192 KiB is mapped above them) | §2.4, Table 8, p. 140 |
| A system reset "resets all registers"; the section says nothing about clearing SRAM (none of the reset sources is listed as clearing it) | §8.4.2, p. 311 |

Cause of ksk-rjfh (inference from the above, consistent with hwtest 271):
until 2026-12-05 the image wrote the slot as two 32-bit stores with a
`DMB` between them (seen in the Manta ELF's disassembly), i.e. two writes
narrower than the AXI SRAM's 64-bit ECC word. The general rule is ST's
AN5342 Rev 9 §2 "ECC overview", p. 4 (Table 4: H72x/H73x AXI SRAM ECC is
64 bits): a write smaller than the ECC word is a read-modify-write, the ECC
"does not write the value immediately" but "waits for the next write
access", and "a write operation is not completed in case of reset"; the
remedy is "a dummy incomplete word write after each regular one", to an
address "within the same memory". RM0468 Rev 3 §2.4 p. 140 is the part's
own statement, for a half word: it "is not really written to the SRAM
after reset". So Katapult read whatever the
word held before and started the application. The G0B1 is unaffected: its
SRAM has at most a parity bit per byte, no ECC word (RM0444 Rev 6 §2.3,
pp. 66-67), and the request lands there (hwtest 231).

Since ksk-rjfh the H7 image writes the slot with one `STRD` of both words
to the 8-byte aligned slot (one whole ECC word in one access; the D-cache
is off, so nothing needs cleaning), then `DSB`, then one store to another
AXI SRAM word and a `DSB`: this is ST's dummy incomplete write (AN5342
above), **required** (it completes a write the ECC still holds if the
`STRD` did not reach the controller as one whole 64-bit write, which is
inferred, not cited), so it must stay even if hwtest 273 passes. Then `SCB::sys_reset` (`chip::h7::store_katapult_request`).
The D-cache must stay off, or the slot's line (and the dummy word's) be
cleaned before the reset, or the slot be in a non-cacheable region: a dirty
line is not written back by the reset (the code notes this at
`enable_icache` and at the store). The G0 keeps its two 32-bit stores. Whether the request now lands on the
Manta: hwtest 273, **uncertain until tested**.

## STM32F103 (Sovol Zero toolhead, ksk-ve3r)

Read 2026-12-08 from `src/stm32/Kconfig`, `src/flashcmd.c`,
`src/stm32/flash.c` and `src/generic/armcm_link.lds.S` (`master`, commit
not shown), for the F1 fix round of ksk-ve3r.

| fact | source | basis |
|---|---|---|
| Every F103 build is named `stm32f103xe` (the `MCU` default `if MACH_STM32F103`), whatever the part: the name in a stock F103 setup says nothing about the part | `src/stm32/Kconfig` (`MCU`) | src |
| `RAM_SIZE` is `0x5000` (20 KiB, "Ram size of stm32f103x8") on every F103 but the x6 (`0x2800`), `RAM_START` `0x20000000`: the request slot is `0x2000_4FF8`..`0x2000_4FFF` on an F103xE too. On a part with more RAM than that, Kiseki's layout keeps the slot there, links `.data`/`.bss` above it (`0x2000_5000`, 44 KiB on a 64 KiB part) and puts its stack below it, from the slot down to `0x2000_0000` (ksk-151w; `kiseki_fw_support::boot::katapult_layout`); the one F103 with a build row, the Sovol Zero toolhead's F103xB (K-549), has exactly 20 KiB, so its slot is simply the end of its RAM; there the image puts its stack at the bottom of RAM and the statics between it and the slot (K-618) | `src/stm32/Kconfig` (`RAM_START`, `RAM_SIZE`) | src |
| `FLASH_SIZE` is `0x10000` (64 KiB, "Flash size of stm32f103x8") for every F103, with no prompt (not a menuconfig choice); it sizes Katapult's own link region (`rom` in the linker script) | `src/stm32/Kconfig` (`FLASH_SIZE`), `src/generic/armcm_link.lds.S` | src |
| The block write refuses only addresses below the application start (`CONFIG_LAUNCH_APP_ADDRESS`); no upper bound from `FLASH_SIZE` was found in the write path, and the F103 erase-page size is read from the chip's own flash-size register (1 KiB below 256 KiB, else 2 KiB). So an F103 image past `0x0801_0000` (on the toolhead's 128 KiB xB, flash runs to `0x0802_0000`) is probably written; **uncertain** until hwtest 335 flashes one (assumption 6 below) | `src/flashcmd.c`, `src/stm32/flash.c` | src |
| Application offsets offered for the F103: 8 KiB (`0x2000`), 20, 28, 32, 34 (Chitu) and 64 KiB, and 2 and 16 KiB HID-bootloader layouts; the Sovol stock setup uses 8 KiB | `src/stm32/Kconfig` (`STM32_FLASH_START_*`) | src |
| Clock: 72 MHz from a crystal by default (`CLOCK_FREQ` 72000000 `if MACH_STM32F103`, 64 MHz with the internal reference), so Katapult hands over with the PLL running; Kiseki stops it before its own clock setup (`chip/f1.rs` `stop_pll`) | `src/stm32/Kconfig` (`CLOCK_FREQ`) | src |

An F1 image with the USB link (ksk-pirk) is flashed by Katapult's USB
build the same way as the G0's: the client's MCU check accepts
`stm32f103xe` for an STM32F103CB, and the request slot is the same
0x2000_4FF8. Not run: no F103 USB board yet (hwtest 343).

## USB enumeration

| fact | source | basis |
|---|---|---|
| Default USB ids of Katapult: VID `0x1d50`, PID `0x6177`; serial number from the chip id by default; all configurable at Katapult build time | `src/Kconfig` (README: "USB ids" option) | src (defaults), doc (configurable) |
| Manufacturer/product strings, hence the exact `/dev/serial/by-id/` name | — | **uncertain**; look for the new entry after the reboot |
| Katapult on USB is a CDC-ACM serial device (`/dev/ttyACM*`) | README (`flashtool.py -d <serial device>`) | doc |

## CAN

Read 2026-11-27 (README, `src/Kconfig`, `src/stm32/Kconfig`,
`src/bootentry.c`, `protocol.md`; commit not shown).

| fact | source | basis |
|---|---|---|
| The README says CAN support "is currently limited to stm32 F-series, rp2040, and rp2350 devices" | README | doc |
| But the STM32 Kconfig enables FDCAN for the G0B1 (`HAVE_STM32_FDCANBUS` default y for G0B1, H7, G4) and offers "CAN bus (on PB0/PB1)" for FDCAN chips: the EBB36's pins | `src/stm32/Kconfig` | src; the two disagree: **uncertain** until hardware test 88 |
| F4 (F446, F407/F429) use bxCAN (`HAVE_STM32_CANBUS`) | `src/stm32/Kconfig` | src |
| The CAN bit rate is a build option, `CANBUS_FREQUENCY`, default 1000000; nothing mentions autobaud, so Katapult runs at the rate it was built for | `src/Kconfig`, README | src + doc |
| Boot entry (RAM request word, empty application, button, double reset) has no transport-specific branch: the same RAM request works for a USB or a CAN build | `src/bootentry.c` | src |
| Katapult on CAN uses its own protocol and addresses a node by a 6-byte UUID ("Get CANbus id" command) | `protocol.md` | doc |
| CAN flashing: `flashtool.py -i can0 -q` lists nodes (only with a single node waiting, per the README), `flashtool.py -i can0 -f <bin> -u <uuid>` flashes; `-i` defaults to `can0` | README | doc |
| The CAN identifiers Katapult uses | user-provided description 2026-12-01, section "CAN identifiers and node id assignment" below | user-stated, **not verified by us**; they are not Kiseki's discovery ids, so a node in Katapult is invisible to `ks-device devices` |

Kiseki enters Katapult on CAN with its own `kiseki/bootloader/enter`
request over the node link (heaters and drivers off, reply, RAM request,
reset), as on USB; it does not use Katapult's CAN messages. The user's
Katapult must be built for the bus's bit rate (Kiseki default 1 Mbit/s).

## Flashtool

| fact | source | basis |
|---|---|---|
| `python3 flashtool.py -d <serial device> [-b <baud>] -f <file.bin>` flashes over USB/UART; `-f` defaults to `~/klipper/out/klipper.bin`; `-b` defaults to 250000 and only matters for UART | README | doc |
| `-r` requests the bootloader and exits; `-s` reports status without flashing; `-v` verbose | README (`-r`), `scripts/flashtool.py` (`-s`, `-v`) | doc + src |
| Over USB, flashtool performs the 1200-baud touch itself (open at 1200 baud, DTR up, DTR down, close) **only** for a device that it recognises as Klipper (Klipper's USB id or manufacturer string). For any other device, `-r` instead writes a Klipper-protocol request, which Kiseki ignores. It then waits a few seconds for the device to re-enumerate as Katapult | `scripts/flashtool.py` | src |

Consequence: with Kiseki running, the reboot is done with `ks-device
bootloader` (or the touch by hand with `stty`, see `fw/README.md`), then
flashtool is pointed at the Katapult device.

## What Kiseki relies on

1. The 1200-baud touch (USB) and the `kiseki/bootloader/enter` endpoint
   (`ks-device bootloader`, USB or CAN) are Kiseki's own triggers (the touch is a
   widespread CDC-ACM convention, not a Katapult requirement); both use the
   same reset path.
2. On it, a Katapult build writes `0x5984E3FA6CA1589B` to the last 8 bytes of
   RAM and performs a system reset.
3. Katapult then stays in the bootloader and enumerates with its own USB ids;
   the user flashes with Kiseki's own client (`cargo fw flash ...`,
   flash slice 2, facts in "What the flash client relies on") or with
   Katapult's flashtool.

## What the flash client relies on (slice 2)

Every Katapult fact `crates/kiseki-flash` (`katapult/`, `katflow.rs`)
depends on. None is verified on hardware yet (hardware tests 231, 232).

| fact the client uses | source | verified on hardware |
|---|---|---|
| frame layout `01 88` cmd N payload CRC `99 03`, 8..128 bytes | protocol.md; user description 2026-12-01 | no |
| CRC-16/MCRF4XX over cmd, N, payload, low byte first | user description; consistent with protocol.md's examples | no |
| ACK `0xA0` with word 0 = the command; NACK `0xF1`; error `0xF2`; busy `0xF3` | protocol.md; user description | no |
| first bad frame one NACK, then silence until a valid frame; a corrupted length waits for that many bytes | user statement 2026-12-01 | no |
| CONNECT `0x11` (no payload) -> version, application start, block size, MCU string, NUL, version string | protocol.md | no; that CONNECT takes no payload is our reading |
| SEND_BLOCK `0x12` payload = address word + one block; reply echoes the address as word 1; first block at the application start | protocol.md | no |
| EOF `0x13` flushes; reply word 1 = pages written (informational: a reply with the echo only is accepted) | protocol.md | no |
| REQUEST_BLOCK `0x14` payload = address word; reply = address word + exactly one block | protocol.md | no |
| COMPLETE `0x15`: reply, then the application starts | protocol.md | no |
| COMPLETE in a session with nothing written (after a CONNECT mismatch, a failed read-back check or an interrupt before the first block) is accepted and starts the old application | **assumption**; the messages say "should start" | no |
| REQUEST_BLOCK returns the flash's contents (not a buffer of what was sent) | **assumption** (question 4); the read-back is an early diagnostic only, the come-back check proves the write | no |
| bytes that are not `0x01` outside a frame are dropped without a reply (the filler before a resend relies on it) | our reading of "drop bytes up to the next `0x01`" | no |
| no whole-area erase; each page or sector erased inside the SEND_BLOCK of its first block, unless already blank; the reply comes after the erase, and nothing is served meanwhile (up to 4 s on the H723) | user statement 2026-12-01; `src/stm32/flash.c` (section "Flash erase and resends") | no; hwtest 271 failed on it before ksk-n7vv |
| USB id `1d50:6177` (default; configurable at Katapult build time), CDC-ACM | `src/Kconfig`, README (section "USB enumeration") | no |
| the USB device appears on the same port path after the reset, within 10 s | assumption (same physical port) | no |
| the MCU string contains the chip name to its line (`stm32g0b1`) | **not in the recorded facts**: guess, question to the user | no |

## Assumptions not yet confirmed

The interface facts above leave six questions open (put to the user
2026-12-01, flash slice 2 handoff). The client keeps every assumed answer
in one place, `crates/kiseki-flash/src/katapult/assumed.rs` (one item per
question; a reply that contradicts one is reported naming it), so an answer
is a small change there and in the simulated bootloader's defaults
(`katapult/sim.rs`).

The order of the session is built so that each assumption is exercised as
early and as harmlessly as it can be: CONNECT and its checks, then a
read-back check of the first block and of the last block the image will
occupy (REQUEST_BLOCK, which by our reading changes nothing: see the table below) before the first SEND_BLOCK.
Anything unexpected up to that point sends COMPLETE and writes nothing.
SEND_BLOCK's reply can only be seen by sending one; it is checked on the
first block. Every message after Katapult is reached names both
recoveries: the same run again with `--port <node>`, and, if that fails
the same way, the debug probe (`--flash-method probe-rs --dead-board`,
hardware test 229), which does not depend on any of these assumptions.

| # | assumption | where the client relies on it | if it is wrong | revealed by |
|---|---|---|---|---|
| 1 | CONNECT's MCU type string contains the chip family (`stm32g0b1`, letters and digits, any case) | `assumed::MCU_FAMILY_CHARS`, `katflow::mcu_matches` | the check refuses after CONNECT, COMPLETE is sent, nothing is written: **safe** (the flash is refused until the rule is corrected) | 231 (the CONNECT line shows the string) |
| 2 | CONNECT takes no payload; its reply is [echo][version][application start][block size][MCU NUL version] | `assumed::CONNECT_*`, `proto::ConnectInfo::parse` | no ACK, an error reply, or misparsed facts: the CONNECT checks refuse, COMPLETE, nothing written: **safe** (unless a shifted word happens to equal the application start and a valid block size) | 231 |
| 3 | REQUEST_BLOCK's reply is [echo][address][exactly one block]; SEND_BLOCK's is [echo][address]; EOF's is [echo] with or without a page count | `assumed::BLOCK_ADDR_WORD`, `REQUEST_DATA_AT`, `EOF_PAGES_WORD`; `client::match_ack`, `request_block`, `eof` | REQUEST_BLOCK: found by the read-back check before any write, COMPLETE, nothing written: **safe**. EOF: any layout is accepted. SEND_BLOCK: found at the first block, at once (an acknowledgement carrying an address never sent): the first page is already erased, so the board has **no runnable application** and waits in Katapult, bootloader intact, COMPLETE not sent; `--port` fails the same way; recover with the debug probe | 231 (by its first lines) |
| 4 | REQUEST_BLOCK reads the flash, not a buffer, and is answered before EOF as well as after it | `assumed::READ_BACK_AFTER_EOF`; the read-back check before writing; the read-back after EOF | a buffer: the read-back after the write proves nothing (the come-back check, which requires the new image to boot and report the build hash just built and the image id of the image written, is what proves the write: the build hash covers board, link and options only, the image id the code (K-475); an image without an image id is not proven this way); REQUEST_BLOCK refused before EOF: the read-back check fails, nothing written, **safe** | 231 step "first block" (the read-back check describes the first block: the old image's vector table means it reads flash) |
| 5 | SEND_BLOCK of a block already written in the session (a resend after a lost reply) is accepted. **Answered by the source** (2026-12-05, "Flash erase and resends"): on STM32 an identical resend is acknowledged without writing; a different block where one is written gets the error reply | the retry rule (`client::transact`) | an error reply to the resend: it arrives late, while the next block waits; one error reply is answered by waiting and one resend, so a late one is never taken as a refusal of another block; only a resend of the same block refused twice fails (partial image, bootloader intact) | only with lost replies; not 231 |
| 6 | Katapult rejects an address past its flash; it reports no flash size | `kiseki_board::model::Mcu::window_end_kib` (the chip's flash end: Kiseki assumes a Katapult built for the whole flash, "STM32H723" above; the one source of the writable window, used by the firmware's flash budget and memory.x, the `plan` plan and the flash step); `katflow::check_extent` | the client never sends such an address: an image past the end is refused before anything is touched, and an image whose last block, padded to the block size CONNECT reported, would end past it is refused right after CONNECT (COMPLETE sent, nothing read or written). A Katapult built for less than the chip's flash (a default H723 one) is sent such an address: if it rejects it, the write fails part-way and the board waits in Katapult with no runnable application (rebuild Katapult for the whole flash); if it does not, the result is unknown | — |

Four more for Katapult on CAN (flash slice 4, ksk-z91r; questions 7 to
10, `assumed.rs` the same way):

| # | assumption | where the client relies on it | if it is wrong | revealed by |
|---|---|---|---|---|
| 7 | Katapult on CAN takes the CAN frames of one command frame sent `CAN_FRAME_GAP` (200 us) apart; its receive buffering is not stated | `assumed::CAN_FRAME_GAP`, `can::NodePort::send` | frames lost: the command gets no reply and is resent (slice 2's rule); every command lost the same way: the session fails before the first SEND_BLOCK (CONNECT or GET_CANBUS_ID), nothing written | 236 (resend counts) |
| 8 | GET_CANBUS_ID's results are the 6 UUID bytes in the query reply's order, then two zero bytes | `assumed::CANBUS_ID_AT`, `client::get_canbus_id` | a layout error naming question 8 before CONNECT: nothing written, the board waits in Katapult with its old image (power-cycle) | 236 |
| 9 | a board that just reset into Katapult has no node id and answers the query within 50 ms (`CAN_QUERY_WAIT`), within 10 s of the request | `canflow::wait_for_node` | no node appears under the computed UUID: failure, nothing written, the UUIDs seen are listed; `--katapult-uuid` with the right one is the way | 236 |
| 10 | set node id has no reply and takes effect at once | `can::set_node`, then GET_CANBUS_ID | GET_CANBUS_ID unanswered: refused before CONNECT, nothing written | 236 |

Two more readings the client depends on, not among the six questions:

| reading | where | if wrong |
|---|---|---|
| after a bad frame the bootloader rescans the swallowed bytes, or discards them (either works) | the filler of 128 bytes without `0x01` sent before a resend after a timeout (`assumed::FILLER`) | — both are handled; tested with a simulated bootloader of each kind |
| REQUEST_BLOCK has no side effect (erases nothing, starts no write state of the session, leaves no page buffer) and is accepted before the first SEND_BLOCK (`assumed::REQUEST_BLOCK_BEFORE_SEND`) | the read-back check before writing (`client::preflight`) | refused: the check fails, COMPLETE, nothing written (**safe**); a read that altered the session's state (for example what the first block is checked against): shown by hardware test 231's first lines |
| COMPLETE with nothing written starts the old application | the refusals after CONNECT | the board waits in Katapult: power-cycle (messages say "should start") |

## Flash protocol (facts used by flash slice 2)

Read 2026-12-01 from Katapult's `protocol.md` at the repository root
(`raw.githubusercontent.com/Arksine/katapult/master/protocol.md`; commit
not shown). Documentation only, no source.

| fact | source | basis |
|---|---|---|
| Frame: `0x01 0x88`, command byte, payload length in 4-byte words, payload, CRC16 little endian, `0x99 0x03` | protocol.md | doc |
| CRC covers command, length and payload; called "CRC16-CCITT", no parameters given | protocol.md | doc |
| The example frames `01 88 f1 00 68 95 99 03` (NACK) and `01 88 f2 00 00 bf 99 03` (error) match CRC-16/MCRF4XX (reflected poly 0x1021, init 0xFFFF, no final xor), not XMODEM, CCITT-FALSE or KERMIT | computed here from the doc's examples | inference, now confirmed by the user-provided description below; not yet checked against a real Katapult (slice 2 hardware test). The doc's busy example (`f3`) repeats the error frame's CRC, apparently a typo |
| Integers little endian; payloads multiples of 4 bytes | protocol.md | doc |
| CONNECT `0x11` -> protocol version (3 low bytes), application start address, block size (bytes, "typically 64"), MCU type string, NUL, software version string | protocol.md | doc |
| SEND_BLOCK `0x12`: address + block (short last block padded `0xFF`); first block at the start address; reply echoes the address | protocol.md | doc |
| EOF `0x13`: flush; reply carries pages written | protocol.md | doc |
| REQUEST_BLOCK `0x14`: address -> address + block data (read back) | protocol.md | doc |
| COMPLETE `0x15`: reply, then reset into the application | protocol.md | doc |
| GET_CANBUS_ID `0x16`: 6-byte UUID + 2 zero bytes | protocol.md | doc |
| ACK `0xA0` (payload begins with the 4-byte command echo); NACK `0xF1` (malformed, retry); error `0xF2`; busy `0xF3`; the last three carry no payload | protocol.md | doc |
| CAN arbitration ids for admin/query/set-id and node id assignment | not in protocol.md | **unknown**; to read from the README (or minimal source) before a CAN client is built |
| Katapult does not erase the application area; it wipes one page/sector just before it writes it | user statement 2026-12-01 | user-stated, **not verified by us** |

### Flash erase and resends (2026-12-05, ksk-n7vv)

Read 2026-12-05 from `github.com/Arksine/katapult` (default branch,
commit `3b973a48`): `protocol.md` (silent on erasing and timing), then,
where it is silent, the minimum of the source: `src/flashcmd.c` (the
SEND_BLOCK and EOF handlers) and `src/stm32/flash.c` (the STM32 block
write). For interface facts only, as the exception allows; no code,
structure or comments copied. Prompted by hardware test 271: the Manta M8P
V2.0 (STM32H723) failed at the first block with a USB write timeout.

| fact | source | basis |
|---|---|---|
| A SEND_BLOCK is handled to the end before anything else is read: the reply is sent after the block (and any erase) is done | `src/flashcmd.c` (the handler calls the flash write, then replies) | src |
| Erase unit ("page") per STM32 family: H7 128 KiB (every sector); F2/F4 16 KiB below `0x0801_0000`, 64 KiB to `0x0802_0000`, 128 KiB above; G0/G4 2 KiB; F0/F1 1 or 2 KiB | `src/stm32/flash.c` (page size by address and family) | src |
| A page is erased only when a SEND_BLOCK arrives for the page's first block and the page is not already blank (all `0xFF`); then that block is written. Other blocks are written into the erased page without erasing. No whole-area erase. So the H723 stalls at the first block of every 128 KiB sector that held data (the Manta's window `0x0802_0000..0x0808_0000`: up to three stalls), not once | `src/stm32/flash.c` (erase check in the block write) | src |
| The erase is a busy wait on the flash controller inside the command handler; on the H7 the controller's sector erase. While it runs Katapult serves no command (USB OUT transfers are not taken, so the host's writes back up; CAN frames beyond the controller's buffer are lost) | `src/stm32/flash.c` (waits on the busy flags) | src; that USB and CAN go unserved follows from the single command loop, **not observed** |
| H723 sector erase time: 128 KiB, x8 parallelism 2 s typical, 4 s maximum; x16 1.8/3.6 s; x32 1.1/2.2 s | DS13313 Rev 5 (STM32H723xE/G datasheet), Table 44 "Flash memory programming", p. 122 | datasheet |
| A resend of the page's first block, identical to what was written, with the rest of the page still blank: acknowledged, not written again (no second erase) | `src/stm32/flash.c` ("retransmitted request" case) | src |
| A resend of any other block identical to what is written: acknowledged, not written again | `src/stm32/flash.c` | src |
| A block written in the page that differs from the one sent: the error reply (an out-of-order write); a page-start block that differs where the page holds data: the page is erased again | `src/stm32/flash.c` | src: so a resend must be the same bytes for the same address, and a page-start block must never be resent after later blocks of its page were written (the client never does: a block is resent only until it is acknowledged, before the next is sent, and the stream keeps order) |
| A SEND_BLOCK address not aligned to the block size, or below the application start: the error reply | `src/flashcmd.c`, `src/stm32/flash.c` | src |
| EOF erases and writes nothing on STM32 (it reports the count of pages started); COMPLETE replies, then starts the application 100 ms later | `src/flashcmd.c` | src |
| REQUEST_BLOCK reads the flash itself (open question 4) | `src/flashcmd.c` (reads from the application flash) | src; the client still treats the read-back as a diagnostic only |

What the client does with this (`katapult/client.rs`, ksk-n7vv): a command
is given up only when nothing acceptable came back for 10 s since its first
send (`Retry::stall_bound`, more than twice the H723's 4 s maximum, the
slowest erase of any supported chip); resends after a timeout are spaced
0.5 s, 1 s, then 2 s (at most 8 sends), each the same frame for the same
address, so Katapult acknowledges the duplicates; a send that blocks (the
USB write backed up while Katapult erases) is waited on up to the same
bound (the serial port is non-blocking and every write has its own
timeout) and is not a link failure. On CAN a busy node does not hold the
host's sends back; what it loses is resent. Past the bound the run fails
with "no reply from Katapult to SEND_BLOCK for 10.0 s", the block and its
address, and the board waits in Katapult (run the same command again with
`--port <node> --yes`, or `--katapult-uuid <uuid> --yes` on CAN). Tested
on the simulated Katapult (`SimKatapult::erase_stall`, buffered and
blocking writes, CAN); not yet on hardware (hardware test 271 again).

### Frame and CRC: user-provided description (2026-12-01)

Source: user-provided description, 2026-12-01. Interface facts only, in
our own words; not verified on hardware by us.

| offset | bytes | content |
|---|---|---|
| 0, 1 | 2 | start `0x01 0x88` |
| 2 | 1 | command id (host -> device) or reply type (device -> host) |
| 3 | 1 | N = number of 32-bit payload words |
| 4 | 4N | payload, each word little endian |
| 4+4N | 2 | CRC-16 over offsets 2 .. 3+4N (type, N, payload), low byte first |
| 6+4N, 7+4N | 2 | end `0x99 0x03` |

| fact | |
|---|---|
| layout | the same in both directions; frame length 8+4N bytes, 8..128, so N <= 30 |
| CRC | CRC-16/MCRF4XX: width 16, poly 0x1021 (reflected 0x8408), init 0xFFFF, input and output reflected, no final xor; check value of ASCII `123456789` = `0x6F91`. Bitwise: start 0xFFFF; per byte xor it into the low 8 bits, then 8 times shift right, xoring 0x8408 when the dropped bit was 1 |
| wrong-variant tells | `123456789` -> `0x29B1` is CCITT-FALSE (not reflected); `0x906E` is X.25 (final xor 0xFFFF) |
| receiver | check start bytes, length within 8..128, end bytes, CRC; on any failure drop bytes up to the next `0x01` and resynchronise there; never answer a bad frame; the sender notices the missing reply and resends |
| replies | `0xA0` ACK (payload word 0 = the acknowledged command as a 32-bit value, then its results), `0xF1` NACK, `0xF2` command error (no payload) |
| example | COMPLETE `0x15`, no payload: `01 88 15 00 91 1B 99 03` (CRC of `15 00` = `0x1B91`) |

Checked here by computation: the check value `0x6F91`, the example's
`0x1B91`, X.25's `0x906E`, and the two `protocol.md` example frames all
agree with this CRC.

Differences from `protocol.md` (as read 2026-12-01):

| # | protocol.md | user description | consequence for the client |
|---|---|---|---|
| D1 | lists busy `0xF3` | lists only `0xA0`, `0xF1`, `0xF2` | accept `0xF3` as "retry later" anyway; harmless if never sent |
| D2 | no maximum frame length | 8..128 bytes, N <= 30 | the client never sends N > 30 (a 64-byte block + address is N = 17) and treats a longer frame as bad |
| D3 | NACK means "did not receive a well-formed command, retry" | see "NACK and resynchronisation" below (user statement 2026-12-01): only the FIRST bad frame is answered, with a NACK | the client resends on NACK **and** on a reply timeout; settled by the user's statement, still to be seen on a real Katapult (slice 2 hardware test) |
| D4 | no resynchronisation rule | drop to the next `0x01` | our simulated Katapult and our reply parser resynchronise the same way |
| D5 | CRC named "CRC16-CCITT" without parameters | full MCRF4XX parameters | none: consistent with our inference |

NACK and resynchronisation (user statement 2026-12-01, not verified by us):

| situation | what the bootloader does |
|---|---|
| first bad frame | sends one NACK (`0xF1`) and starts looking for the next `0x01` to resynchronise on |
| further bad frames before any valid frame | no reply; no second NACK until a valid frame has been received |
| a valid frame arrives | back to normal; the next bad frame is answered with a NACK again |
| the length byte is corrupted | the bootloader waits for the (wrong) number of bytes, so to the sender it looks like no reply |

Consequences for our client: a NACK and a missing reply both mean "resend";
after a timeout the frame may still be half-consumed on the bootloader's side
(a corrupted length), so a resend could itself be swallowed as the tail of
the bad frame. Whether the bootloader then rescans the swallowed bytes or
discards them is not stated ("drop bytes up to the next `0x01`" reads
either way); if it discards them, a block whose data holds a frame start
with a long length could capture every identical resend. The client
therefore sends 128 bytes without `0x01` before each resend after a
timeout: a frame that waits completes inside them and fails, and the
resend's own start is found under either reading. A resend must never be
counted as a second write (blocks are addressed, so writing a block twice
writes the same bytes; whether Katapult accepts it is question 5 above).
The simulated Katapult used in the tests behaves as this table says, with
either reading.

### CAN identifiers and node id assignment: user-provided description (2026-12-01)

Source: the user's description of Katapult's external CAN interface, not
verified by us on hardware (hardware test of flash slice 4). Standard 11-bit
identifiers.

Fixed identifiers:

| CAN id | direction | purpose |
|---|---|---|
| `0x3F0` | host to all nodes | admin commands, broadcast |
| `0x3F1` | node to host | admin replies |

Another firmware's CAN admin scheme uses the same two identifiers with
different command numbers, so each side ignores the other's assignments; a
bus may carry both. Checked against Kiseki's identifier map
(`docs/protocol.md` "CAN identifier map", 2026-12-01): `0x3F0`/`0x3F1` and
`0x200` upwards (Katapult node ids from 128) lie in Kiseki's unassigned range
`0x180..=0x6FF`, so there is no collision; Kiseki's own nodes use the same
`0x100 + 2N` mapping for `N` in `0..=63` (`0x100..=0x17F`), so a Katapult node
must never be given a node id below 128. Slice 4 marks these ranges in the
identifier map.

Admin commands on `0x3F0` (byte 0 is the command; other values are ignored):

| cmd | name | payload | node behaviour |
|---|---|---|---|
| `0x00` | query unassigned | `[0x00]` | only a node without an assigned id replies, on `0x3F1` |
| `0x11` | set node id | `[0x11, uuid0..uuid5, nodeid]` (8 bytes) | the node whose UUID matches takes `nodeid`; a node with another UUID that currently holds `nodeid` drops its id; ignored if shorter than 8 bytes |
| `0x12` | clear node id | `[0x12]` | every Katapult node drops its id |

Reply to a query, on `0x3F1`, 8 bytes: `[0x20, uuid0..uuid5, 0x11]`. `0x20`
means "I need a node id". The last byte names the set-id command the node
understands: `0x11` identifies a node in Katapult (a node of the other
firmware answers with a different value there), so the host keeps only
replies whose last byte is `0x11`.

UUID: 6 bytes from fasthash64 (seed `0xA16231A7`) of the chip's unique id,
the hash's LOW 6 bytes, least significant first, in the order they travel
(corrected 2026-12-02 by the user: the earlier text here said "the first 6
bytes"); see "fasthash64 and the CAN UUID" below. Kiseki computes it from
the `uid_hash` its own firmware reports (user decision 2026-12-02), so the
node is matched exactly; a board already waiting in Katapult is named by
the user with `--katapult-uuid`.

Per-node identifiers once assigned: CAN id = `0x100 + 2 * nodeid`.

| CAN id | direction | carries |
|---|---|---|
| `0x100 + 2n` (even) | host to node | command frames, as a byte stream |
| `0x100 + 2n + 1` (odd) | node to host | reply frames, as a byte stream |

- Byte stream: the `01 88 ... 99 03` frames of the flash protocol are not
  aligned with CAN messages; they are cut into pieces of up to 8 bytes in
  each direction and joined on arrival.
- Katapult's own flash tool starts at node id 128 (`0x200` host to node,
  `0x201` node to host; a second node 129: `0x202`/`0x203`). Node ids below
  128 are left to the other firmware's assignments, which use the same
  mapping.
- Conflict detection: a node that sees traffic it did not send on its own
  reply identifier assumes a duplicate id and drops its own. With the set-id
  rule above, two nodes cannot keep one id for long. (Source: the user's
  description above, the same text as the rest of this table. The simulated
  Katapult, `cansim.rs`, applies this drop to any foreign frame on its reply
  id, which is the reading of that sentence, not a separate fact; only
  `crowded_bus_addresses_only_ours` relies on it, through its stale node.
  A real node may differ in what counts as foreign.)
- Before an id is assigned a node listens only on `0x3F0`; anything it would
  have sent as a command reply is discarded.

Flashing sequence as described (the first step of Katapult's own tool makes a
node running the other firmware reboot into Katapult, with an admin command
Katapult itself ignores; Kiseki does not use it: a Kiseki device enters the
bootloader through Kiseki's own bootloader request):

1. Kiseki's bootloader request to the device (over Kiseki's CAN link).
2. On `0x3F0`: `[0x12]`, clearing the node ids of Katapult nodes already listening.
3. Optionally on `0x3F0`: `[0x00]`; collect `0x20` replies on `0x3F1`, keeping those whose last byte is `0x11`.
4. On `0x3F0`: `[0x11, uuid..., 128]`; the node now listens on `0x200` and replies on `0x201`.
5. The framed protocol over `0x200`/`0x201`: connect, write blocks, EOF, complete. `CMD_GET_CANBUS_ID` (`0x16`) confirms the UUID of the node being talked to.

What the CAN flash does with this (ksk-z91r): step 2 (`[0x12]`) is NOT sent: a board that just reset into
Katapult has no node id (question 9), and the set-id rule frees id 128
from a stale holder; step 3 is the wait (query until the computed UUID
answers); step 4 as described; step 5 starts with GET_CANBUS_ID.

Points for slice 4 that this raised: step 2 clears the ids of EVERY Katapult
node on the bus (harmless to nodes not in Katapult; say so in the plan
output); a bus shared with devices of another firmware must not be disturbed
(Kiseki sends only `0x00`, `0x11`, `0x12` on `0x3F0`); the one-interface
ownership lock (`can-<if>.lock`) already keeps a second Kiseki host off the
bus during the flash.

### fasthash64 and the CAN UUID: user-provided description (2026-12-02)

Source: the user's description of fasthash64 (Zilong Tan's fast-hash) and
of how Katapult derives its CAN UUID, with test vectors the user checked
against a C implementation and an independent Python version. Written down
here in our own words; no Katapult code read. Implemented once, no_std, in
`kiseki_proto::identity::fasthash64` and shared by the firmware and the
host.

| item | fact |
|---|---|
| arithmetic | unsigned 64-bit, wrapping modulo 2^64 |
| constants | `M = 0x880355F21E6D1965`, mix multiplier `0x2127599BF4325C37` |
| mix(h) | `h ^= h >> 23; h *= 0x2127599BF4325C37; h ^= h >> 47` |
| start | `h = seed ^ (len * M)`, `len` the byte count |
| body | each complete 8-byte chunk read LITTLE-endian as `v`: `h ^= mix(v); h *= M` |
| tail | only when `len mod 8 != 0`: the 1..7 remaining bytes little-endian, upper bytes zero, as `v`: `h ^= mix(v); h *= M` |
| result | `mix(h)` |
| chip id | STM32: the 12 UID bytes in memory order; RP2040/RP2350: the 8-byte unique id of the flash chip, in the order the chip returns it |
| UUID | `h = fasthash64(uid, 0xA16231A7)`; `uuid[i] = (h >> 8i) & 0xFF` for `i = 0..5` (low byte first); Katapult's tools print it as the wire bytes in hex, in order |

Test vectors (input `00 01 02 ...`, seed `0xA16231A7`; pinned in
`kiseki-proto`'s tests):

| input length | fasthash64 | UUID (wire order) |
|---|---|---|
| 12 bytes | `0x3682FC2D02AEA490` | `90a4ae022dfc` |
| 8 bytes | `0x7B6C5DF64CAAEF65` | `65efaa4cf65d` |
| 0 bytes | `0x6B478D90C6641BBC` | `bc1b64c6908d` |

Kiseki's `kiseki/describe` `uid_hash` is this hash of the chip id (user
decision 2026-12-02; `0` still means "no chip id"), so the Katapult UUID of
a running board is `uid_hash`'s low 6 bytes. Not yet compared with a real
Katapult's query reply: hardware test 238.
