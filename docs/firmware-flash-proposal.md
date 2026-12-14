# Firmware flash step (ACCEPTED)

Status: ACCEPTED by the user 2026-12-01 (all eight questions in section 10 as recommended; bean ksk-qec4). Slice 1 (probe-rs) is built and run on the simulator only (section 11, bean ksk-nku4; hardware tests 229, 230); slice 2 (Katapult over USB) is built and run on the simulator and ptys only (section 12, bean ksk-ymwh; hardware tests 231, 232); slices 3 to 6 are not built. It
extends the firmware build tool (`docs/firmware-build-proposal.md`,
`crates/kiseki-fwbuild`) with `--flash`. Decisions: section 10 and
`docs/decisions.md` "Firmware flash step".

## 1. What it is and is not

| is | is not |
|---|---|
| `cargo build-fw <printer.kdl> --device D --flash`: build, find the board, check it is safe to reset, put it in its bootloader, write, verify, wait for the new image, identify it, compare the build hash | a way to install a bootloader (Katapult, or anything at `0x0800_0000`): that stays manual (`dfu-util`, `docs/user/05-flashing.md`) |
| one library (`kiseki-flash`) that `kiseki-fwbuild`, later `ks` and later the daemon call | a firmware updater inside the daemon (later slice, section 8 slice 6) |
| a clean-room MPL-2.0 Katapult client and PICOBOOT client written from their published interfaces | a wrapper around Katapult's GPL `flashtool.py` |
| a refusal to reset a board that is holding motors or heating, unless told so with a flag naming the consequence | a way to move, enable, heat or switch anything: the flash step never does |

User decisions this design rests on (2026-12-01, DECIDED):

| # | decision |
|---|---|
| U1 | The device id of a printer-config image is the config's `link id=`. |
| U2 | `link previous-id=` is the id before a rename: never in the image; the host never uses a device under it and reports an ERROR (rebuild and flash). The flash step looks for the board under `id`, then under `previous-id`. |
| U3 | Board search: bare ids; `--board-dir`, the config's directory, `configs/boards/`, `../boards/`. |
| U4 | The host refuses firmware not built for the config (build hash); `ks --allow-firmware-mismatch` for bench work. |
| U5 | Flashing with drivers held off is allowed without asking while the printer is on; nothing may enable a driver, move, heat or switch a fan without the user's go-ahead. A flash resets the board: an unbraked Z drops when drivers release. "Is this board holding motors / heating / printing" is a first-class question. |
| U6 | Exclusive device ownership (ksk-67fo) is assumed to exist. |

## 2. Methods

Method names (the `--flash-method` values): `probe-rs`, `katapult`
(USB serial or CAN, from the link), `rp2040-rom`. STM32 ROM DFU is out.

### 2.1 Debug probe (`probe-rs`)

| | |
|---|---|
| known | works today on the bench SKR (J-Link): `probe-rs download --chip STM32G0B1RE <elf>`, `probe-rs reset` (`fw/README.md`). probe-rs knows the G0B1, H723, RP2040. Writes only the ELF's sections, so the bootloader below the app offset is kept |
| unverified | probe-rs on the H723 and RP2040 here; an RP2040 over SWD needs a probe on the Eddy's SWD pads (not wired) |
| host needs | the `probe-rs` binary on `PATH` (we shell out, section 7), a probe, udev rule for it |
| board match | a probe says nothing about which Kiseki device it is wired to. Rule: exactly one probe attached (else `--probe VID:PID[:SERIAL]`), probe-rs's chip must equal the board file's `mcu`, and when the device answers on its link before the flash it is put in a safe state first (section 4). Success is judged only by the device answering under its id after the reset (section 4.4) |
| failure leaves | the previous image partly overwritten; the probe can always rewrite. Nothing else needed |

### 2.2 Katapult (USB serial, CAN)

Interface facts, all from Katapult's own documentation (`protocol.md` at
the repository root, read 2026-12-01; recorded in
`docs/katapult-interface.md` "Flash protocol"):

| item | fact |
|---|---|
| frame | `01 88` · command (1 B) · length in 4-byte words (1 B) · payload · CRC16 (2 B, little endian) · `99 03` |
| CRC | over command, length, payload: CRC-16/MCRF4XX (reflected poly 0x1021, init 0xFFFF, no final xor; check `0x6F91`), stated by the user 2026-12-01 and consistent with our inference from `protocol.md`'s two example frames; to be confirmed against a real Katapult in the slice 2 hardware test. Frames 8..128 bytes; bad frames unanswered, receiver resyncs at the next `0x01`; differences D1-D4 in `docs/katapult-interface.md` |
| integers | little endian; payloads a multiple of 4 bytes |
| CONNECT `0x11` | reply: protocol version, application start address, block size (typically 64), MCU type string, NUL, software version string |
| SEND_BLOCK `0x12` | address + one block (last block padded with `0xFF`); the first block must be at the start address; reply echoes the address |
| EOF `0x13` | flush buffered data; reply: pages written |
| REQUEST_BLOCK `0x14` | read back one block (verify) |
| COMPLETE `0x15` | reply, then reset and start the application |
| GET_CANBUS_ID `0x16` | reply: 6-byte UUID + 2 zero bytes |
| ACK `0xA0` (payload starts with the command echo), NACK `0xF1` (retry), error `0xF2`, busy `0xF3` | |

Already known (`docs/katapult-interface.md`): entry by Kiseki's
`kiseki/bootloader/enter` or the 1200-baud touch (RAM request word +
system reset); USB ids `1d50:6177`, serial from the chip id by default;
application offsets per chip; CAN bit rate fixed at Katapult build time.

| | USB serial | CAN |
|---|---|---|
| boards | SKR Mini E3 V3.0, Octopus V1.1 H723 (and F4 variants) | EBB36 CAN V1.2 |
| unverified | the protocol against a real Katapult (CRC as stated by the user, NACK behaviour as stated by the user, `docs/katapult-interface.md` "NACK and resynchronisation"); manufacturer/product strings | the CAN identifiers are now user-stated (`docs/katapult-interface.md` "CAN identifiers and node id assignment"); **formerly open: the CAN identifiers Katapult uses for its admin/query/set-id traffic and how a node gets a data id: not in `protocol.md`; must be read from the README or minimal source (interface facts only) before slice 4 (OPEN O1)**; whether Katapult's FDCAN on G0B1 works (test 88); "query lists nodes only with a single node waiting" (README) |
| host needs | nothing beyond Kiseki (serial access as today) | SocketCAN interface up at the Katapult build's bit rate (as for Kiseki) |
| failure leaves | see below | see below |

Partial write (user statement 2026-12-01, not verified by us; DECIDED):
Katapult does not erase the application area; it wipes one page/sector
just before writing it. The client follows that: block by block, no
separate erase. A transfer cut off midway leaves a partial image (accepted
residual, no extra mechanism). What the user sees: the board does not come
back as Kiseki, or comes back with the wrong build hash; the tool says so.
Recovery: flash again (the bootloader is intact; reach it with `--port` /
`--uuid`, or Katapult's double reset / button / power cycle in the window).
A failure before the first SEND_BLOCK leaves the old image intact;
`COMPLETE` (sent on a clean abort) or a reset starts it.

**Own client or `flashtool.py`.** Recommendation: our own client.

| | own client (MPL-2.0, clean-room from `protocol.md`) | shell out to `flashtool.py` |
|---|---|---|
| licence | ours; facts only, no code read beyond the documented interface | running a GPL program as a separate process does not make Kiseki GPL (separate programs communicating at arm's length); Kiseki ships none of its code. Legal, but a runtime dependency on GPL software the user must install |
| user installs | nothing | Python 3, a Katapult checkout (path to `flashtool.py`), `pyserial`; for CAN its own deps |
| reboot into Katapult | ours (`kiseki/bootloader/enter`) | flashtool only touches Klipper devices; we still do the reboot ourselves |
| board matching, verify, build-hash check | integrated: we know the USB port path, the expected MCU, read back every block | parse its text output; no read-back control |
| testable | a simulated Katapult endpoint in virtual time (section 7) | only on the bench |
| size | ~600 lines (frame, CRC, six commands, retry), plus CAN transport ~300 | ~150 lines of process handling |

Fallback if our client fails on some Katapult version: the manual
`flashtool.py` path stays documented in `docs/user/05-flashing.md`.

### 2.3 RP2040 ROM (`rp2040-rom`): BTT Eddy USB

Facts: RP2040 datasheet (`rp2040_datasheet_build-4c5ccacb2c2f.pdf`, build
4c5ccacb2c2f), section 2.8.4 p. 142 and 2.8.5 p. 143 ff.

| item | fact |
|---|---|
| entry | Kiseki's `kiseki/bootloader/enter` with `BootloaderKind::RomUsb` (built); the BOOTSEL button at power-on |
| USB | `2e8a:0003`, two interfaces usable at once: mass storage (drive `RPI-RP2`, FAT16, files `INFO_UF2.TXT`, `INDEX.HTM`) and PICOBOOT (vendor bulk interface) |
| UF2 rules | family id `0xe48bff56`, 256-byte payloads, flash at `0x1000_0000`; the device reboots after the last block; partially filled sectors other than the last may be written wrongly (erratum RP2040-E14); `kiseki-uf2` completes every touched sector but the last with zero pages (closed in slice 3, section 13) |
| PICOBOOT | 32-byte commands, magic `0x431fd10b`; EXCLUSIVE_ACCESS `0x01`, REBOOT `0x02`, FLASH_ERASE `0x03` (4 KiB sectors), READ `0x84`, WRITE `0x05`, EXIT_XIP `0x06`, ENTER_XIP `0x07` |
| not in the doc | how a write error is reported over mass storage ("not all operating systems notify you") |

Options for writing:

| option | needs on Linux | fragility |
|---|---|---|
| (a) copy to a mounted `RPI-RP2` | a desktop automount, or `udisksctl mount` (udisks2 + polkit; usually absent on a headless Pi), or root | depends on the host's desktop stack; no verify; a write error may go unnoticed |
| (b) `--uf2-dir PATH`: the user mounted it | the user | works anywhere, manual, no verify |
| (c) PICOBOOT over USB bulk (pure-Rust `nusb`, no libusb) | a udev rule giving the user access to `2e8a:0003` (we ship it, as for probes) | no mount at all, exclusive access stops the mass-storage side interfering, READ verifies every page, REBOOT at the end |

Recommendation: (c) as the method, (b) as the documented fallback
(`--uf2-dir`), no automount handling. Failure leaves the RP2040 in its ROM
bootloader (it never leaves BOOTSEL until REBOOT or a full UF2), so
re-running the command recovers; the ROM cannot be damaged.

### 2.4 STM32 ROM DFU

Out. It is the first-install and last-resort path (`dfu-util`, BOOT0),
needs a jumper or button, and on these boards writes at `0x0800_0000`,
where Katapult lives. It stays in `docs/user/05-flashing.md`.

## 3. Choosing the method

From the board file's `mcu { bootloader }` (resolved with the device's
overrides) and the link kind, no new board-file facts and no printer-config
keys:

| bootloader | link | method |
|---|---|---|
| `katapult` | `usb` | `katapult` over the USB serial device |
| `katapult` | `can` | `katapult` over SocketCAN (interface from the config's CAN link) |
| `katapult` | `uart` | refused (Katapult on UART is possible but nothing here uses it; `--flash-method probe-rs`) |
| `none`, mcu RP2040 | `usb` | `rp2040-rom` |
| `none`, STM32 | any | `probe-rs` (the only way to write at `0x0800_0000` without DFU) |
| `sd-card` | any | refused: "copy the image to the SD card as firmware.bin, power cycle" (or `--flash-method probe-rs`) |

`--flash-method probe-rs` overrides any row (bench use: the SKR with the
J-Link). `--flash-method katapult` on a `none` board is refused (the
image is linked at the wrong offset). The image's offset must equal the
bootloader's: Katapult's CONNECT reply gives its start address, the tool
refuses a mismatch before the first block.

## 4. Finding the board and the safety sequence

### 4.1 Finding it

Order (the first hit wins; never more than one candidate acted on):

1. **Running Kiseki under `id`** (USB: serial number = device id, as the
   host finds it today; CAN: Kiseki discovery). Identify only.
2. **Running Kiseki under `previous-id`** (U2). The flash step is the one
   place that uses it. Printed: `found D under its previous id P; it will
   come back as I`.
3. **Already in its bootloader.** Only with an explicit selector:
   `--port /dev/serial/by-path/...` (Katapult USB), `--uuid` (Katapult
   CAN), `--usb-path 1-1.3` (RP2040 ROM). Without one the tool lists every
   bootloader device it sees (kind, USB path, serial, CAN UUID) and
   refuses: a waiting bootloader carries no Kiseki id.
4. **Brand-new board** (empty application: Katapult waits by itself) is
   case 3.

`--port` also overrides case 1 (a Kiseki device on a given tty; its
Identify must still give `id` or `previous-id`, else refusal).

Matching the bootloader device to the board just rebooted (cases 1, 2):

| link | rule |
|---|---|
| USB | record the device's USB physical path (sysfs bus-port chain, e.g. `1-1.3`) before the reboot; afterwards exactly one bootloader device of the expected kind (`1d50:6177` or `2e8a:0003`) must appear on **that path**. Bootloader devices on other paths are ignored. None within the timeout, or anything else on that path: refuse, list what was seen |
| CAN | (superseded by section 14: the node is addressed by the UUID computed from the board's `uid_hash`; other waiting nodes are ignored) before the reboot, ask the bus for waiting Katapult nodes: any present -> refuse (Katapult's query is reliable only with a single node waiting; flash or reset that one first, or `--uuid`). After the reboot exactly one new node must answer; its UUID is used for the session |
| probe | section 2.1 |
| every method | the bootloader's MCU (Katapult CONNECT string; RP2040 for PICOBOOT) must belong to the board file's chip family, else refuse before writing |

Rule stated once: **the tool writes only to a bootloader it either
watched the named board turn into, or that the user named explicitly; any
ambiguity is a refusal that lists the candidates.**

A config without `link id=` (chip-derived id): cases 1/2 find the device
only if `--port` is given or exactly one Kiseki device of that board
answers on the link; after the flash any id is accepted on the recorded
USB path / CAN UUID and printed.

### 4.2 Ownership (ksk-67fo)

The flash step takes the device's ownership lock **for the whole run**,
from before Identify to after the post-flash Identify, so a daemon
retrying every 2 s cannot grab the board while it is in its bootloader or
before it is verified. This needs the lock to be keyed by **device id**
(a lock file per id), not only by tty: the tty changes three times during
a flash. Requirement on ksk-67fo (stated there by a pointer).

If the lock is held (a daemon or a `ks machine` session):
refuse, naming the holder: `device D is owned by kiseki-daemon (pid N).
Stop it (systemctl stop kiseki) and run this again.` Flashing
through a running daemon (an API method `firmware.update` that releases
the device after its own idle check and calls this library) is slice 6,
recommended later (Q4).

### 4.3 Before entering the bootloader

The device answers Identify (works across schema versions). Then:

| board state | how known | default | with `--force-release` |
|---|---|---|---|
| schema matches, every driver disabled, no stream | `GetPosition.enabled` per motor | proceed | proceed |
| a stream running or queued | `GetPosition`; the firmware also refuses (`MotorsMoving`) | refuse | refuse (no flag overrides moving) |
| a driver enabled (holding) | `GetPosition.enabled` | refuse: `motor M (Z) is enabled and holding; resetting releases it` | proceed after the warning below |
| a heater armed or on | not read (as built, K-515, user decision 2026-12-10) | proceed: bootloader entry cuts heaters in firmware first; probe-rs is a debug path that halts the MCU and leaves them as they are | proceed, same |
| schema differs (old image: Identify only, ksk-qung) | Identify's schema hash | state unknown: interactive prompt with the warning (`y` to continue); non-interactive needs `--accept-unknown-state` (PROPOSED, section 11) and, since the identity is then not checked, `--probe ... --yes` | proceed (a driver enabled still needs `--force-release`; unknown state still needs `--accept-unknown-state` non-interactively) |
| a print in progress | only a daemon knows; with the lock (4.2) a daemon-owned board never reaches this row | refuse via 4.2 | refuse via 4.2 |

These reads are session traffic and restart the board's host-loss timer
(ksk-qung: only Identify/Describe do not); harmless, since the tool holds
the ownership lock and resets the board seconds later.

Warning printed whenever a driver is enabled or the state is unknown, and
the device drives a motor the config maps to Z (config knows; generic
mode: always):

```
Flashing resets D: its drivers release, an unbraked Z axis DROPS
```

(one yellow line since K-733, section 16)

(Bootloader-entry methods only; superseded by K-515 for the checks: the
tool reads no heater state, and a probe-rs flash leaves heaters as they
are.)

Bootloader entry itself is the existing endpoint (releases drivers,
heaters safe, then resets; `kiseki-fw-core` `enter_bootloader`). On a
schema-mismatched image the endpoint may not decode; then USB uses the
1200-baud touch, CAN has no fallback (refuse: `flash D by probe or
Katapult button`). A board with `sd-card` or `None` refuses entry
(`NotSupported`): section 3.

### 4.4 After writing

1. Method-specific end: Katapult EOF + read-back of every block +
   COMPLETE; PICOBOOT READ of every page + REBOOT; probe-rs `download` +
   `reset`.
2. Wait for the device under the **new** id (`link id=`; never under
   `previous-id`) on the same USB path / the CAN bus; timeout 10 s USB,
   10 s CAN, 15 s RP2040 (PROPOSED, generous; Katapult's double-reset wait
   adds 0.5 s).
3. Identify; compare schema hash and **build hash with the one just
   built**. Only then: `Device is ready as 'I'` (K-733, section 16).
4. The tool does no clock exchange, enables nothing, clears no fault.

| failure | board left in | printed recovery |
|---|---|---|
| no bootloader appeared | running its old image (entry refused or reset failed) or in an unknown bootloader | the candidates seen; `ks devices` |
| write/verify error, Katapult | Katapult with a partial image (or the partial image running); accepted residual | flash again: re-run with `--port`/`--uuid` naming the bootloader (double reset / button / power cycle in the window to reach it); the bootloader is intact |
| write/verify error, RP2040 | ROM bootloader | re-run with `--usb-path`; BOOTSEL + power cycle |
| probe-rs error | partial image | re-run |
| new image did not come back, or wrong id / build hash | whatever booted | the observed id and hash; mismatch is a failure (exit 1), never "success with warning" |

Exit codes: 0 success, 1 flash or verify failure, 2 refused before
touching the board (safety, ambiguity, lock), 3 board left in its
bootloader.

## 5. Command grammar

```
cargo build-fw <printer.kdl> [--device D] --flash
    [--flash-method probe-rs|katapult|rp2040-rom]
    [--port TTY | --uuid UUID | --usb-path BUS-PORTS | --probe VID:PID[:SN]]
    [--force-release] [--yes] [--print]
cargo build-fw <board> --board [build flags] --flash --port TTY|--uuid U|--usb-path P ...
```

| question | proposal |
|---|---|
| build-then-flash only? | yes: `--flash` always builds first (cargo is a no-op when nothing changed); the hash compared after the flash is the one this run computed. No `--flash-only IMAGE` (an image without its options cannot be checked). Amended 2026-12-05: `--flash --elf FILE` flashes a prebuilt image whose embedded build hash matches the config's (section 15) |
| generic board | allowed, but only with an explicit selector (no config id to look for); success = the board answers Identify on that path with the image's build hash |
| several devices | one device per run until slice 5; then `--device all` (or a list): devices flashed **one at a time**, CAN nodes first, then USB, each verified before the next, stop at the first failure; the safety check runs for all of them before the first is touched (as bring-up does) |
| dry run | `--print` with `--flash`: the build plan plus the flash plan (device, how it will be found, method, selector, what will be checked), touches nothing; with `--probe-board` it also runs Identify and the state reads, still no reset |
| non-interactive | no TTY on stdin: never prompts; anything that would prompt is refused: unknown state needs `--accept-unknown-state` (PROPOSED, section 11), an unchecked identity `--probe ... --yes`, an enabled driver `--force-release`; `--yes` answers the "flash D now?" confirmation that is shown before any reset when interactive. Interactive default: one confirmation per device |

## 6. Where the code lives, time, tests

| piece | where |
|---|---|
| `kiseki-flash` (new library crate, std, host): plan, finding (USB sysfs scan behind a trait, CAN), state check, methods (`katapult` frame/CRC/session over a byte link or CAN, `picoboot` over a bulk-pipe trait, `probe-rs` subprocess), post-flash verify | `crates/kiseki-flash` |
| CLI flags, printing | `crates/kiseki-fwbuild` (calls the library) |
| later | `ks flash` (an existing ELF for bench work, with its hash read from the ELF), daemon `firmware.update` |

Host rules: every timeout and wait through `kiseki-time` (`Clock`), so
the whole sequence runs in virtual time in tests; serial through
`kiseki-link`'s `SerialLink`, CAN through its SocketCAN I/O; USB bulk via
`nusb` behind a trait. probe-rs as a subprocess (its crate would add a
large dependency tree to the build tool; the binary is already the bench
tool).

| test | where | CI |
|---|---|---|
| Katapult frames and CRC against the doc's example frames; a simulated Katapult (in-memory flash, block size, NACK/busy injection, cut-off mid-transfer) | `kiseki-flash` unit + a sim endpoint on `vlink` | yes |
| whole flow on the simulator: `BootloaderKind::Simulated` device enters, a sim Katapult appears on the same link "path", flash, the sim device comes back with the new build hash; refusals (enabled driver, moving, lock held, ambiguous candidates, wrong MCU, wrong offset, wrong hash after) | `kiseki-flash/tests`, virtual time | yes |
| USB matching on a fake sysfs tree (`testdata/sysfs-*`: before/after snapshots, two boards, a stray bootloader) | unit | yes |
| PICOBOOT command encoding; a sim ROM (erase/write/read/reboot) | unit | yes |
| real Katapult USB, CAN; real PICOBOOT; probe-rs | bench only | no |

## 7. Costs

| | |
|---|---|
| firmware flash/RAM | none: no firmware change (entry endpoint and 1200-baud touch exist) |
| wire | none; `SCHEMA_HASH` unchanged |
| host | new crate ~1500 lines + tests; deps `nusb` (pure Rust) |
| time, Katapult USB | ~100 KiB / 64 B = ~1600 blocks, one round trip each, plus read-back: estimated 5-10 s; unmeasured |
| time, Katapult CAN | 64 B block ~10 frames at 1 Mbit/s: estimated 5-15 s with read-back; unmeasured |
| time, PICOBOOT | erase + write + read of ~100-200 KiB: estimated under 5 s; unmeasured |

## 8. Staged plan

| slice | content | crates | size | hardware tests (added when built) |
|---|---|---|---|---|
| 1 | library skeleton, finding (id, previous-id, `--port`), ownership lock, state check and refusals, `--print` plan, **probe-rs method**, post-flash identify + build-hash check; sim flow with a sim "probe" | kiseki-flash (new), kiseki-fwbuild | ~700 | SKR on the Ender, J-Link: flash with drivers off (no one needed beyond the bench agent; nothing energised); refusal with X held (user present: needs a driver enabled) |
| 2 | **Katapult over USB**: own client, USB path matching, read-back, recovery texts; sim Katapult | kiseki-flash, `docs/katapult-interface.md` | ~700 | SKR via Katapult USB, drivers off; a cut cable mid-transfer is NOT tested on hardware (sim only); Octopus H723 when it is on the bench |
| 3 | **RP2040 ROM via PICOBOOT** (+ `--uf2-dir` fallback), udev rule | kiseki-flash | ~500 | Eddy USB: flash, verify, comes back (nothing energised on that board) |
| 4 | **Katapult over CAN** (first: read the CAN ids, O1) | kiseki-flash | ~400 | EBB36 on can0: flash with drivers off; user present when the EBB drives E (an enabled extruder refuses) |
| 5 | several devices per run (`--device all`, order, pre-check of all) | kiseki-fwbuild, kiseki-flash | ~200 | Ender (SKR + Eddy) in one run |
| 6 | later, own design: `ks flash`, daemon `firmware.update` | kiseki-cli, kiseki-daemon | — | — |

## 9. Older text that disagrees

* `docs/firmware-build-proposal.md` section 1 ("is not ... a flasher")
  and 4.5 ("flash: out of scope"): this proposal adds the flash step;
  pointer added there.
* `docs/katapult-interface.md` intro ("Kiseki never speaks the Katapult
  or Klipper protocol"): this proposal would speak Katapult's flash
  protocol from its documented interface; pointer added, and the
  protocol facts are recorded there.
* `docs/user/05-flashing.md` describes today's manual path; unchanged
  until a slice is built.

## 10. Decisions (DECIDED by the user 2026-12-01: every recommendation below accepted)

1. **Katapult client.** (a) own MPL-2.0 client from Katapult's `protocol.md`;
   (b) shell out to the user's `flashtool.py`. Recommend (a): no Python or
   Katapult checkout needed, verify and board matching integrated,
   testable on the simulator.
2. **Default when the board is energised** (driver enabled).
   (a) refuse, `--force-release` to proceed with the Z warning; (b) prompt
   interactively; (c) proceed with a warning. Recommend (a), with the
   prompt only for the unknown-state case (old schema): the reset drops an
   unbraked Z, so it must be deliberate.
3. **RP2040 writing.** (a) PICOBOOT over USB (udev rule), `--uf2-dir` as
   fallback; (b) automount via udisks; (c) only a user-given mount path.
   Recommend (a): no mount stack, exclusive access, verified.
4. **Flashing through a running daemon.** (a) out of scope now: the tool
   refuses while the daemon owns the device and says to stop it; (b) in
   scope: a daemon API method. Recommend (a) now, (b) as slice 6 with its
   own design.
5. **Several devices in one run.** (a) one device per run; (b) `--device
   all`, one at a time, CAN first, stop on first failure. Recommend (b)
   as slice 5, after single-device flashing is proven.
6. **Build-then-flash only.** (a) `--flash` always builds; (b) also
   `--flash-only IMAGE`. Recommend (a): the hash checked afterwards is the
   one this run computed; a bench `ks flash ELF` can come later.
   Amended by the user 2026-12-05: `--flash --elf FILE` is allowed, since
   the image carries its build hash and keeps both checks (section 15).
7. **First slice.** (a) probe-rs first (works today on the SKR + J-Link);
   (b) Katapult USB first (the user-facing path). Recommend (a): the
   framework, safety checks and verify land on a method already proven.
8. **Ownership lock keyed by device id** (requirement on ksk-67fo).
   (a) lock file per device id held across the whole flash; (b) tty lock
   only, and the daemon may race the re-enumeration. Recommend (a).

## 11. Slice 1 as built (ksk-nku4, simulator only)

`crates/kiseki-flash` (library, no CLI parsing): `plan(Target, Request)`
resolves the method and the finding (pure; `FlashPlan::describe` is the
`--print` text), `flash(&FlashPlan, &mut dyn Env)` runs it. `Env` is the
machine (by-id listing, sysfs USB path, opening a session, running a tool,
the terminal); `SystemEnv` is the real one (real clock, `SerialLink`,
`kiseki-host` `Client`, subprocesses), the tests use a fake in virtual
time (`src/tests.rs`) and the real one over ptys with a fake `probe-rs`
(`tests/pty.rs`). `kiseki-fwbuild` gained `--flash` and its flags
(`src/flash.rs`, `FlashFacts` in its `Plan`).

As built, in order: identity locks (`Claim::UsbId` of `id` and
`previous-id`) for the whole run; find under `id`, then `previous-id`, or
`--port` (or a `path=` in the config); open (the serial node's lock while
open), Identify (`identify_stable`, any schema), the device id must be
`id` or `previous-id`; on this host's schema the state reads (Describe with the
chip UID's hash, `Position` per available motor; heaters are not read); the port is closed;
the refusals; `probe-rs list`; the one probe chosen, named in full
(`VID:PID:SERIAL`) with `--non-interactive` on every later call; the
identity check (`probe-rs read ... b32 <UID address> 3`, compared with the
UID hash the board reported); the notice naming probe, chip and the board
checked; the confirmation; `probe-rs download --chip <mcu> --probe P
--non-interactive --verify <elf>`; `probe-rs reset --chip <mcu> --probe P
--non-interactive`; poll the by-id directory every 100 ms for 10 s for the
new id (on the USB path recorded before, when both are known), Identify,
compare id, schema hash and build hash.

Differences from sections 2 to 5:

| item | as built | status |
|---|---|---|
| `download` | with `--verify` (probe-rs 0.31 reads the sections back) | impl |
| heater on, probe-rs | not checked (K-515, user decision 2026-12-10): probe-rs is a debug path; the halted MCU leaves heaters armed and configured as they are | impl |
| no bootloader entry | the probe needs none; the state check is the only step before the probe halts the chip | impl |
| board not answering | refused unless `--dead-board` (new flag); with it the state and the identity are unknown (see the two rows below) and success is the new id answering with the hash | PROPOSED |
| probe bound to the board checked (review finding 1) | the chip's 96-bit UID is read through the chosen probe (`probe-rs read`, G0B1 at 0x1FFF 7590, RM0444 Rev 6 section 41.1 p. 1368; H723 at 0x1FF1 E800, RM0468 Rev 3 section 66.1 p. 3315; `ChipFamily::uid_address`) and its hash compared with `uid_hash`, a new read-only field of `kiseki/describe` (wire change: `SCHEMA_HASH` changes, `PROTOCOL_VERSION` not; Describe stays `Never` in the liveness table); a mismatch refuses before any write naming both. The read runs only after the state check passed (not moving): probe-rs 0.31's help does not say whether `read` halts the core, so it is treated as a possible halt of milliseconds (outputs frozen, nothing reset; the G0 freezes its watchdog in debug halt). The chip name itself is not compared (probe-rs is told `--chip <mcu>`); a probe on another chip gives another UID (or a failed read) | PROPOSED |
| identity not checked | a board on another schema or not answering (`--dead-board`), a chip without a memory-mapped UID (RP2040) or a failed UID read: the notice says IDENTITY NOT CHECKED and that the probe writes whatever board it is wired to; a confirmation naming probe and chip is required, under the shared rule (`confirm.rs`, user decision 2026-12-02): `--probe` with `--yes` answers it without a question, on a terminal or not; a terminal without `--yes` is asked; no terminal without `--yes` is refused | DECIDED (user, 2026-12-02) |
| state unknown (review finding 3) | asked on a terminal; without one refused before the probe is touched, unless `--accept-unknown-state` (new flag); `--force-release` and `--yes` never accept it. The warning names the drivers (an unbraked Z drops); heaters are not part of it | PROPOSED |
| a dead host's board | every pre-flash request is a read (`PRE_FLASH_REQUESTS`, checked at compile time against the liveness table and on the wire in `tests/dead_host.rs`), so retrying a refused flash never restarts the host-loss timer; since K-515 the flash tool reads no heater state, so a board whose host timed out (heaters off, no thermal reports) reads a known state and flashes without `--accept-unknown-state` (`tests/dead_host.rs`) | impl |
| probe pinned (review finding 4) | `list` cannot take `--probe` (probe-rs 0.31); every later call takes the chosen entry's full selector and `--non-interactive`; a `list` line without a readable VID:PID refuses | impl |
| a tool timed out | killed with its whole process group (`process_group(0)`, `killpg` SIGKILL), then reaped | impl |
| interrupted (Ctrl-C, SIGTERM, SIGHUP; delta review finding 1) | the tool runs probe-rs in its own process group, so a terminal's Ctrl-C reaches only the tool; while a probe-rs call runs the tool handles SIGINT, SIGTERM and SIGHUP (`signal-hook`, the daemon's mechanism; `env.rs` `interrupt`). During `download` the first signal is HELD: the write is let finish (a cut-off write leaves a partial image that may not start; a whole one is the better state, and the write takes seconds, bounded by the download timeout), the lock stays held, and the run then stops BEFORE the reset, exit 1, "flash interrupted ... NOT reset ... run the flash again". A second signal, or one during any other probe-rs call, stops the call at once: SIGTERM to its process group, SIGKILL after 2 s, reaped, locks held until then, exit 1 naming the interruption and that the state is unknown (possibly a partial image; this method never writes the bootloader region). With no probe-rs running a signal ends the tool at once (exit 128 + signal, as the default; nothing is being written). `cargo build-fw` is `cargo run`, which execs the tool on Unix: there is no cargo parent left to die (checked: the tool's parent is cargo's own parent) | PROPOSED |
| CAN and UART links | refused in slice 1 ("finding a device on a CAN link is not built yet"); slice 4 | PROPOSED |
| image without an id (generic board, config without `link id=`) | needs `--port`; afterwards the id it answered with before must come back | PROPOSED (smaller than "exactly one device answers") |
| the Z warning | printed whenever a driver is enabled or the state is unknown, not only when the config maps a motor to Z | PROPOSED |
| ownership window | the identity locks are held from before the first byte to the end of the come-back check, so another Kiseki process cannot open the board (by node or by-id path) while the tool's own session is closed and probe-rs runs (`tests/pty.rs`, a second process) | impl |
| timeouts | download 300 s, `list`/`reset` 30 s, come-back 10 s polled at 100 ms | PROPOSED |
| tool environment | cleared to `PATH HOME USER LANG LC_ALL TERM NO_COLOR` (a `PROBE_RS_*` preset cannot change the chip or probe); output inherited (streams to the terminal) | impl |
| `--probe-board`, `--uuid`, `--usb-path`, `--device all` | not built (`--uuid`/`--usb-path` name their slice) | later slices |
| exit codes | build errors 1; flash 1 / 2 as section 4.4; 3 unused in slice 1 | impl |
| the "comes back" match | the new id on the recorded USB path (sysfs bus-port chain); a pty or a path that cannot be read is matched by id only | impl |

Not shown without hardware (tests 229, 230): the real `probe-rs list`
format, `--verify` on the G0B1, the re-enumeration time after `reset`,
that Katapult below the application survives, the state read on a real
board, that `probe-rs read` of the UID works on the G0B1's system memory
(its help says "only supports RAM addresses": if it refuses, the identity
is "not checked" and the confirmation is required) and whether it halts
the core.

## 12. Slice 2 as built (ksk-ymwh, simulator and ptys only)

Code in `crates/kiseki-flash`: `katapult/proto.rs` (frames, CRC-16/MCRF4XX,
the resynchronising `Scanner` used by both sides, `ConnectInfo`; pure),
`katapult/client.rs` (the `Port` trait, `Client` with the retry rule,
`transfer`: blocks, EOF, read-back of every block, COMPLETE, stopping
between blocks), `katapult/sim.rs` (`SimKatapult`: the bootloader's side as
a byte-in/byte-out machine with page-wise erase-on-write, the user's NACK
rule, busy and wrong-read-back faults; `SimPort`: in-memory in virtual time
with drop, corrupt, long-length, truncate, delay and cut-off faults),
`image.rs` (flat binary from the ELF through `kiseki_uf2::load_segments`),
`katflow.rs` (the method's flow), `usb.rs` (sysfs: `usb_ttys`,
`is_katapult`, `KATAPULT_USB_ID`). `Target` gained `app_start` and
`flash_end` (from the board file and the `bootloader` option's `@offset`,
`kiseki-fwbuild`); `Env` gained `is_katapult`, `usb_ttys`, `touch_1200`,
`open_katapult` (raw `serialport` port holding the node's serial lock),
`read_image`, `hold_interrupts`; `Session` gained `enter_bootloader`.

The flow, in order: the image is read and checked (starts at the
application start, fits the flash) before anything else; identity locks;
`--port` naming a node with Katapult's USB id goes to case 3 below;
otherwise slice 1's finding, Identify, state reads and refusals unchanged
(heaters are not checked, see the table); the
board's USB port path must be known, else refused before the reset; the
confirmation (slice 1's rule); from here signals are held; the bootloader
request (`kiseki/bootloader/enter`; an image on another schema: the
1200-baud touch; a DTR request that fails once the port is open is not
a failure, since the board resets on DTR falling and the request can fail
as it leaves the bus, seen on the SKR, ksk-pkgs: the wait decides); poll `/sys/class/tty` every 100 ms for 10 s for exactly
one device with USB id `1d50:6177` on that port path; open it raw (its node
lock held while open); CONNECT; check application start, block size and
MCU string (a mismatch: COMPLETE, nothing written); SEND_BLOCK for every
block (the last padded with `0xFF`), EOF, REQUEST_BLOCK of every block
compared with the image, COMPLETE; close; slice 1's come-back check (the
new id on the same USB path, Identify, schema and build hash).

Case 3, a board already in Katapult: only by `--port NODE`, and only when
sysfs shows Katapult's USB id on that node; nothing Kiseki is sent; the
state needs no reading (no Kiseki image runs); the identity is not checked,
so the shared rule applies (`--port` with `--yes` answers it without a
question; a terminal without `--yes` is asked; no terminal without `--yes`
is refused; user decision 2026-12-02, ksk-31m9); no separate notice is
printed: `Found bare Katapult bootloader`, `Writing image directly` and
`Continue?` are the whole prompt, and the unchecked identity is named in
the refusal and `--yes` lines (user decision 2026-12-13, K-733); then the
same CONNECT ... COMPLETE and the come-back check on that node's USB path.

| item | as built | status |
|---|---|---|
| method | `katapult` + USB is the default for a Katapult board (the SKR needs no `--flash-method`); CAN still refused (slice 4); `--dead-board`, `--probe` refused with it | PROPOSED |
| matching | USB port path + USB id `1d50:6177` (Katapult's default; a Katapult built with other ids is not recognised); path unknown: refused before the reset; several on the path: refused (exit 3) | PROPOSED |
| CONNECT checks | application start, block size (multiple of 4, at most 112: REQUEST_BLOCK's reply, echo + address + block, must fit one frame), MCU string containing the chip name to its line; the format of the MCU string is not in the recorded facts | PROPOSED |
| heater on | not checked: the entry cuts heaters first in firmware (`enter_bootloader`, fw-core test `bootloader_entry_turns_heaters_off`) | impl |
| lost replies | a link error or timeout on the bootloader request, and a missing COMPLETE acknowledgement, are not failures by themselves: the later checks decide (a real board resets right after replying) | PROPOSED |
| read-back check before writing | after CONNECT's checks and before the first SEND_BLOCK, REQUEST_BLOCK of the first block and of the last block the image will occupy, every assumed reply property checked (echo, address, exactly one block); anything unexpected: COMPLETE, nothing written, the assumption named; the first block is described (vector table, erased, or neither: a diagnostic for question 4) | PROPOSED |
| retry | resend on NACK, busy (50 ms pause), timeout (a 128-byte filler without `0x01` before the resend); the waits after timeouts grow 0.5 s, 1 s, then 2 s; at most 8 sends per command; a missing reply or a blocked send ends the command only when nothing acceptable came back for 10 s since its first send (`Retry::stall_bound`: Katapult erases a page or sector inside SEND_BLOCK and serves nothing meanwhile, up to 4 s for an H723 128 KiB sector; ksk-n7vv, `docs/katapult-interface.md` "Flash erase and resends"), "no reply from Katapult to SEND_BLOCK for 10.0 s"; NACK, busy and error replies that use up the 8 sends end it at once; acknowledgements matched by command echo and block address (an address sent earlier: a late reply, skipped; one never sent: the layout is wrong, failure at once); one error reply is waited past and answered by one resend, a second after that refuses | PROPOSED |
| layout failures | every unconfirmed layout is kept in `katapult/assumed.rs` and named in the message when contradicted; SEND_BLOCK's reply can only be checked on the first block, after its page was erased: the message says so (no runnable application, bootloader intact, COMPLETE not sent); EOF's reply is accepted with or without a page count; a wrong assumption after the write never ends in COMPLETE | PROPOSED |
| recoveries | every message after Katapult is reached names both: the same run with `--port <node>`, and the debug probe (`--flash-method probe-rs --dead-board`, test 229), which depends on none of the assumptions | PROPOSED |
| Katapult's own end | the image must also end within Katapult's default flash size where it is smaller than the chip's (STM32H723: 256 KiB from the flash start), else refused before anything is touched | PROPOSED |
| erase | none: blocks only (DECIDED); the simulated Katapult erases a page just before writing it, so the old image behind the new one's last page is kept and bytes of a written page not in the image are erased | DECIDED / impl |
| verify | every block read back after EOF and compared (DECIDED); a difference: exit 3, "VERIFY FAILED", no COMPLETE. The read-back is an early diagnostic: whether REQUEST_BLOCK reads the flash (not a buffer) is unconfirmed (question 4), so what proves the write is the come-back check (the new image boots and reports the build hash just built) | DECIDED |
| signals | from the bootloader request to the end: counted, the transfer stops before the next block, no COMPLETE (before the first block: COMPLETE, the old image should start); the come-back wait ends at a signal (written and started, not checked); a command in flight is not cut (at most 10 s, the stall bound); SIGKILL is the only hard stop; locks held until the run returns; exit 3 with the recoveries; output after a hangup never panics | PROPOSED |
| exit codes | 3 for every failure with the board left in Katapult | impl |
| `--usb-path` | stays slice 3 (RP2040); `--port` is the Katapult selector, as section 4.1 says | impl |
| progress | not printed per block (a line before and after) | impl |

Recovery texts per stage: before the first block the old image is intact
(COMPLETE sent where possible, else power-cycle); during the writes a
PARTIAL image, Katapult waiting, flash again with `--port <node>` (after a
reset reach Katapult by its double reset or button); during the read-back
or on a mismatch, the same; no Katapult on the path: nothing written, the
board probably runs its old image.

Tests: protocol vectors and scanner (`katapult/proto.rs`); the client
against `SimPort` under every injected fault, bounded sends, a cut-off and
a wrong read-back failing loudly (`katapult/mod.rs`); the whole flow on a
fake machine in virtual time, refusals included (`tests_katapult.rs`);
end to end on the system environment over ptys with a private sysfs, by-id
and `/dev` tree (`tests/katapult_pty.rs`, `tests/katapult_interrupt.rs`,
`realtime` group, each binary under 10 s).

Residual risk (review fix round): one assumption can only be checked by a
command that changes the flash: SEND_BLOCK's reply layout. If it is wrong,
the first block's page is already erased when the reply shows it; the board
then has no runnable application, waits in Katapult with the bootloader
intact, every rerun with `--port` fails the same way, and the way back is
the debug probe (hardware test 229) until the interface description is
corrected (`docs/katapult-interface.md` "Assumptions not yet confirmed").
Every other assumed layout is exercised by CONNECT or by REQUEST_BLOCK
before anything is written. Whether REQUEST_BLOCK reads the flash cannot be
shown by the tool; the read-back check describes the first block before the
write (the old image's vector table shows the flash), and the come-back
check proves the write either way.

Not shown without hardware (tests 231, 232): every interface fact in
`docs/katapult-interface.md` "What the flash client relies on": the CRC on
a real Katapult, the NACK behaviour, the CONNECT layout and MCU string,
block size, REQUEST_BLOCK's reply layout, page-wise erase, the USB id and
the time Katapult takes to appear, the come-back after COMPLETE.

## 13. Slice 3 as built (ksk-gfgx, simulator and fakes only)

Code in `crates/kiseki-flash`: `picoboot/proto.rs` (the 32-byte command,
the status reply; every value from the RP2040 datasheet build
4c5ccacb2c2f section 2.8.5 pp. 143-148, tables 175-187), `picoboot/client.rs`
(the `PicobootUsb` trait: bulk out, bulk in, the two vendor control
requests; `Picoboot`: token, data phase, zero-length acknowledgement, a
stall read out with GET_COMMAND_STATUS and cleared with INTERFACE_RESET;
`write_image`), `picoboot/sim.rs` (`SimRom`: NOR flash that ANDs without an
erase, alignment and range refusals with table 187's status, faults: stall,
short read, vanish, timeout, wrong read-back; and the mass-storage UF2 rule
for comparison), `picoboot/usb.rs` (the only real USB I/O: sysfs scan for
`2e8a:0003` with the usbfs node's access checked without opening it, nusb
open of the vendor interface found by class and endpoint type, the udev
rule text), `rpflow.rs` (the method's flow, `--usb-path`, `--uf2-dir`,
`--print`). `kiseki-uf2` gained `flash_pages` (the pages both ways write,
with the RP2040-E14 fill), `check_e14`, `uf2_pages`, `rp2040_pages`.
`cargo build-fw` gained `--usb-path` and `--uf2-dir`; in board mode a
`--device-id` is now the id the flash step uses.

The flow, in order: the ELF's flash pages are derived and checked against
the board file's flash (aligned, inside `0x1000_0000` + flash size; the
RP2040 wraps writes past the end) before anything else; identity locks;
`--uf2-dir` or `--usb-path` go to case 3 below; otherwise slices 1 and 2's
finding, Identify, state reads and refusals; an image on another schema is
refused (no host-side way into the ROM but its own request); the board's
USB port path must be known, else refused before the reboot; the
confirmation; signals held; `kiseki/bootloader/enter` (`RomUsb`; a lost
reply is not a failure by itself); poll sysfs every 100 ms for 10 s for
exactly one `2e8a:0003` device on that path; its usbfs node must be
writable (else the udev rule is printed, exit 3, nothing written); open and
claim the PICOBOOT interface; EXCLUSIVE_ACCESS, EXIT_XIP; per sector:
FLASH_ERASE of the sector, WRITE of its pages; READ of every page, compared;
REBOOT (flash boot, 500 ms); slice 1's come-back check on the same path
(new id, Identify, schema and build hash), 15 s.

Case 3: `--usb-path PATH` names an RP2040 in BOOTSEL (the first flash of a
blank Eddy USB: BOOT held at plug-in); exactly one boot device on that path
or refused; nothing Kiseki is sent; the shared rule for an unchecked
identity (`--usb-path` with `--yes`, else a terminal answer); then the same write
and come-back check. `--uf2-dir DIR`: the drive the user mounted;
`INFO_UF2.TXT` must say `Board-ID: RPI-RP2`; the mount's port path from
sysfs (`/sys/dev/block/M:m`), compared with `--usb-path` if given; if it
cannot be established the write is UNVERIFIED (said in the notice) and
follows the shared rule for an unchecked identity (`--uf2-dir` with
`--yes`, else a terminal answer; user decision 2026-12-02); `kiseki.uf2` written and synced; the come-back check.

| item | as built | status |
|---|---|---|
| method | `rp2040-rom` is the default for an RP2040 board file with `bootloader "none"` on USB; `--dead-board`, `--probe` refused with it; `--usb-path`, `--uf2-dir` refused with the other methods | PROPOSED |
| USB library | `nusb` 0.2 (pure Rust, MIT/Apache-2.0, no C libusb), behind `PicobootUsb` | PROPOSED |
| matching | USB port path + `2e8a:0003`; path unknown: refused before the reboot; several on the path: exit 3; a BOOTSEL board only by `--usb-path` | PROPOSED |
| permission | usbfs node checked with `access(2)` before opening; missing: the udev rule printed (`docs/user/examples/60-kiseki-rp2040.rules`) | PROPOSED |
| what is written | the pages of `kiseki_uf2::rp2040_pages`, the same pages as the UF2 file's: identical bytes over the image's pages (tested on the simulated ROM for a contiguous and a sparse image); NOT identical over the rest of the last sector, which PICOBOOT leaves at 0xFF (the sector is erased) and the ROM's UF2 path leaves "erased but undefined" (datasheet 2.8.4.2 p. 143, erratum RP2040-E14 p. 603; the simulator models it as a pattern; nothing executes there); erase only the sectors holding a page; flash past the last sector untouched (an older, longer image's tail stays, never executed) | PROPOSED |
| erratum E14 | `kiseki-uf2` completes every touched sector but the last with zero pages; `check` refuses a file of the RP2040 family that breaks it (other families are not subject to this bootrom erratum). The Eddy USB image today is contiguous (410 pages from `0x1000_0000`), so its UF2 is unchanged | impl |
| verify | READ of every page after all writes, compared; a difference: exit 3, "VERIFY FAILED", no REBOOT | PROPOSED |
| interrupts | checked before every sector (write and read-back); before the first erase nothing is written; after it a PARTIAL image, no REBOOT, exit 3, recovery: run again with `--usb-path` (after a power cycle hold BOOT at plug-in); the ROM cannot be damaged | PROPOSED |
| `--uf2-dir` | only for a board already in BOOTSEL; no read-back over mass storage (the come-back check decides); a failing sync or a vanished drive after the last byte is not a failure; the board's identity cannot be checked: the shared rule (`--uf2-dir` with `--yes` answers it, also on a terminal and also for an UNVERIFIED drive; a terminal without `--yes` is asked; no terminal without `--yes` refused; user decision 2026-12-02) | PROPOSED |
| other schema | refused (no fallback to reach the ROM) | PROPOSED |

Tests: command vectors byte by byte from tables 175-181 and 187
(`picoboot/proto.rs`); the client and `write_image` against `SimRom`: NOR
semantics, alignment refusals and pipe recovery, layout refused before any
command, a random sparse-image property (every erase and write aligned,
only the image's sectors erased, flash equals the image), UF2 and PICOBOOT
leaving the same bytes over the image's pages, every fault at its stage, interrupts between
sectors (`picoboot/mod.rs`); the sysfs scan and the shipped udev rule
(`picoboot/usb.rs`); the mount's block device to a port path and the UF2
write (`usb.rs`); the whole flow on a fake Eddy USB that re-enumerates as
the simulated ROM on the same fake port path and comes back as whatever the
flash then holds (`tests_rp2040.rs`: success, wrong port, two on the path,
path unknown, moving/other schema, another bootloader, permission
guidance, interrupt then a re-run by `--usb-path`, faults, a wrong image
coming back, a blank board in BOOTSEL, `--uf2-dir` verified, wrong drive,
wrong port, unverified with and without a terminal); fix round: the
terminal x `--yes` matrix for a named board (`--usb-path`, `--uf2-dir`), a
drive that vanishes after the last byte (success through the come-back
check, and its failure text) against a write that fails mid-way (PARTIAL), a
timeout followed by INTERFACE_RESET, a boot device replugged between scan
and open, `INFO_UF2.TXT` variants. All in virtual time;
no real-time test was needed.

Not shown without hardware (Eddy USB hwtest beans):
that the ROM enumerates on the same port path after the firmware's reboot
request and how long it takes; the PICOBOOT interface on a real RP2040
(command and status layout, the acknowledgement packets, stall and
INTERFACE_RESET recovery, nusb's claim of the interface while the
mass-storage side is mounted); erase/write/read timing (estimate under 5 s
for 100 KiB); REBOOT starting the new image; the udev rule; the contents of
`INFO_UF2.TXT`; a mount's sysfs block device leading to the USB port.

## 14. Slice 4 as built (ksk-z91r, simulator and in-memory CAN only, NOT on hardware)

User decisions of 2026-12-02 (DECIDED, `docs/decisions.md`): the Katapult
CAN UUID is computed, not discovered: `kiseki/describe` `uid_hash` is
REDEFINED as fasthash64 (seed `0xA16231A7`) of the raw chip id (STM32: 12
UID bytes in memory order; RP2040: the 8-byte flash-chip id) and the UUID
is its low 6 bytes, low byte first (`docs/katapult-interface.md`
"fasthash64 and the CAN UUID"); no new wire field, `SCHEMA_HASH` changes
through `SEMANTIC_REVISION` 1 (`docs/protocol.md`); a normal CAN flash
needs no extra flag; a board already in Katapult only by
`--katapult-uuid` with the shared rule for an unchecked identity; "the
next Katapult that appears" is not built.

Code in `crates/kiseki-flash`: `katapult/can.rs` (the admin ids and
commands, query and set-id, `CanPort` (raw frames of an interface),
`NodePort` (slice 2's byte `Port` over a node's id pair: pieces of up to 8
bytes, 200 us apart, frames on other ids ignored), UUID parsing and
printing, compile-time checks that Kiseki's ids stay clear of Katapult's),
`katapult/cansim.rs` (`CanKatapult`: the admin rules around slice 2's
`SimKatapult`, the duplicate-id drop, stream frame faults; `attach` to an
in-memory virtual-time bus), `canflow.rs` (plan, `--print`, the flow),
`client::get_canbus_id`; `env.rs` gained `Env::can_port` (SocketCAN in
`SystemEnv`, the interface lock shared with the run's), `DynCan` (a
`CanPort` as kiseki-link frame I/O, for discovery and node links) and a
generic `LinkSession`; `flow.rs` gained `check_known` (the state
refusals, shared by every method). `kiseki-proto`: `fasthash64`,
`uid_hash`, `katapult_can_uuid`, `SEMANTIC_REVISION`; fw-core's describe
uses `uid_hash`. `cargo build-fw` gained `--katapult-uuid` and
`--can-interface`; `Target` the config's CAN interface and bit rate.
`ks identify` prints the Katapult CAN UUID.

The flow, in order: image read and checked; the interface lock
(`can-<if>`) and the device-id locks (id and previous id) for the whole
run; `--katapult-uuid` goes to case 3 below; Kiseki discovery: a bring-up
on the interface (reset of node ids, refused while a device's host is
alive, as at a host start), the device under `id`, then `previous-id`;
its identity (another schema: refused, see below); the state reads over
its node link (`Never`-class: Describe with `uid_hash`, Position per
motor); `uid_hash` 0: refused; slice 1's
refusals (moving always; a driver enabled unless
`--force-release`); a query: a Katapult node already answering with this
board's UUID refuses (two chips, one UUID), other waiting nodes are named
and ignored; the notice and confirmation; signals held; the bootloader
request over the node link (a lost reply is not a failure by itself);
query every 100 ms for 10 s until the computed UUID answers (a signal meanwhile: exit 3, the board may be in Katapult, the message gives the rerun with `--katapult-uuid <computed UUID>`; a timeout: exit 1, the same rerun given, the UUIDs seen listed as information only); set node id
128 for that UUID; GET_CANBUS_ID on `0x200`/`0x201` must give it (else
nothing is written); slice 2's session (CONNECT checks, read-back check
before writing, blocks, EOF, read-back of every block, COMPLETE); the
come-back check: passive discovery scans (they change nothing) until the
device answers under its new id, with this host's schema and this run's
build hash, 10 s.

Case 3, `--katapult-uuid UUID`: nothing Kiseki is sent; no separate notice
is printed (the header and `Writing image directly` precede `Continue?`;
the unchecked identity is named in the refusal and `--yes` lines, user
decision 2026-12-13, K-733); the shared rule (`--katapult-uuid` with
`--yes`, a terminal question, or refused without a terminal;
`confirm.rs`); a query
(informational: a node still holding an id from an interrupted run does
not answer it); set-id, GET_CANBUS_ID (no answer: refused, nothing
written), the session and the come-back check. The image must carry a
device id (else nothing could be checked afterwards).

| item | as built | status |
|---|---|---|
| method | `katapult` on a CAN link is the default for a Katapult board (the EBB36 needs no `--flash-method`); `--port`, `--dead-board`, `--probe`, `--usb-path`, `--uf2-dir` refused with it | PROPOSED |
| interface | the config's `link "can" interface=`; `--can-interface` for a board without a config (with one it must agree); its bit rate for the discovery timeouts | PROPOSED |
| finding | a Kiseki bring-up (resets every Kiseki device's node id on the interface, as a host start; the interface lock keeps other Kiseki hosts off) rather than a passive scan, because the state reads need a node link | PROPOSED |
| clear `[0x12]` | NEVER sent: it drops the id of every Katapult node on the bus; a board that just reset into Katapult has none (question 9), and set-id for our UUID makes a stale node holding 128 drop it (user-stated rule); a stale node holding another id is untouched | PROPOSED |
| node id | 128 (`0x200`/`0x201`), the first id Katapult's own tool uses | PROPOSED |
| pacing | 200 us between the CAN frames of one command (question 7); stop-and-wait per command as on USB | PROPOSED |
| other nodes | query replies with a last byte other than `0x11` and frames on other ids are ignored, never answered; other Katapult nodes are named in a note and never addressed | PROPOSED |
| `uid_hash` 0 or another schema | refused before anything is reset, naming `--katapult-uuid` and listing the Katapult nodes waiting without an id. An image from before decision 1 reports `uid_hash` with the old meaning; it cannot be told by the value, but its schema hash differs (`SEMANTIC_REVISION`), so it is refused as "another schema": no state, no UUID. Such a board is reached by its double reset or button (or the old `ks bootloader`) and flashed once with `--katapult-uuid` | PROPOSED |
| unknown state | not accepted on CAN (`--accept-unknown-state` has nothing to act on: without the state reads there is no UUID) | PROPOSED |
| recovery | every failure with the board left in Katapult names `--katapult-uuid <uuid>` (the computed one) and the debug probe by hand (`fw/README.md`); exit codes as slice 2 (3 left in Katapult) | PROPOSED |
| come back | passive discovery scans for 10 s, schema and build hash compared | PROPOSED |
| `ks identify` | prints `Katapult CAN UUID <12 hex>` when `uid_hash` is known (what `--katapult-uuid` takes) | PROPOSED |

Differences from section 8 and 4.1: the CAN row of 4.1 ("before the
reboot any waiting Katapult refuses; after it exactly one new node must
answer") is replaced by addressing the computed UUID (user decision 2):
other waiting nodes no longer refuse; `--uuid` is called
`--katapult-uuid`; section 4.3's "CAN has no fallback" for another schema
holds (refused). Bus-wide sends are stated in `--print`.

Tests: the user's three fasthash64 vectors, the UID vector and the
schema-hash change (`kiseki-proto`); UUID parsing, the query-reply filter,
Kiseki's ids clear of Katapult's (`katapult/can.rs`); the admin rules, two
Katapult nodes and another firmware's node on one bus, the stream reaching
only the node given the id (`katapult/cansim.rs`); the whole flow on an
in-memory virtual-time CAN bus with a real simulated Kiseki CAN device
(fw-core discovery, describe, bootloader request) that turns into the
simulated Katapult node and comes back as a new simulated device with the
written build hash (`tests_can.rs`): success, the simulator's describe and
the host's hash agree, a crowded bus (another waiting Katapult, a stale node
holding 128, another firmware's node), stream frame faults, the node never
appearing under the computed UUID, no chip id, not found (waiting nodes
listed), a signal while waiting for the node and a timeout with another UUID on the bus (both name the computed UUID), a signal mid-transfer then the rerun by `--katapult-uuid`, the
three confirmation cases, `--katapult-uuid` without a node, a wrong build
hash and no come-back. `cargo build-fw` plan and flag tests
(`kiseki-fwbuild` `tests/printer.rs`). Not tested: a real SocketCAN
interface (no `vcan` test was added; residual: a non-Katapult node of other firmware whose id maps to `0x200`/`0x201` would mix frames into the session, which fails safe by the CRC, resend rules and the read-back of every block; `SystemEnv::can_port` is the existing
`SocketCanIo` behind the trait); another schema on CAN (the simulator has
no knob for its schema hash; the check is the same comparison as slice 2's).

Not shown without hardware (tests 236 to 238): every CAN fact in
`docs/katapult-interface.md` (ids, query reply, set-id, the byte stream,
GET_CANBUS_ID, questions 7 to 10), that the EBB36's Katapult runs FDCAN at
1 Mbit/s (test 88), that `uid_hash`'s low 6 bytes are the UUID a real
Katapult reports, timing of a flash over CAN.

## 15. Flashing a prebuilt image (ksk-uxyw, simulator and fakes only, NOT on hardware)

`cargo build-fw <printer.kdl> --device D --flash --elf FILE` (or
`<board> --board ... --flash --elf FILE`) flashes an image built earlier,
typically on another machine: the printer host that cannot build gets the
`ks-fw` binary, `configs/` and the ELF (user decision 2026-12-05,
amending decision 6).

**The image's identity.** Each firmware crate (`kiseki-fw-stm32`,
`kiseki-fw-rp`, `main.rs`) has `static IMAGE_BUILD_HASH: u64 =
board::BOARD_HASH`, and builds its `CoreConfig::board_hash` from
`*core::hint::black_box(&IMAGE_BUILD_HASH)`, so the static stays in flash
as 8 little-endian bytes with a symbol, without `unsafe`, and the value
Identify reports is the one stored. Before this the hash was only an
inline constant: split in literal pools on thumbv6m, `movw`/`movt`
immediates on the H723, not readable. `kiseki_flash::image::build_hash`
finds the symbol in the ELF symbol table (a defined `STT_OBJECT`: the
plain name, or rustc's v0 or legacy mangling of `IMAGE_BUILD_HASH` at the
root of `kiseki_fw_stm32` or `kiseki_fw_rp`; exactly one, 8 bytes), maps
its address through the one `PT_LOAD` segment whose file bytes hold it to
its load address, and reads the 8 bytes there in the flat image (the
bytes written). `kiseki_uf2::load_segments` refuses segments whose load
ranges overlap, so the flat image does not depend on segment order.
Cost: 16 bytes of flash on the EBB36 `release-small` image (measured
before logging was off by default: 107 312 -> 107 328 bytes of 131 072);
with logging off (ksk-npum) the Trident `tool` image is 88 528 bytes of
flash (text 88 360 + data 168). No wire or evaluator change.

**The run.** `--elf` requires `--flash`; `--out` and `--clippy` are
refused with it; `--features` and `--set` are taken: the cargo features
are in the hash, and so is each `--set` option that changes the image
(`test-pwm-outputs`, `test-neopixel`, `steps-per-tick-limit`, `step-mirror`,
`boot-marker`; `BuildOptions::image_build_hash`, the function both build
scripts use; `allow-placeholder`, `opt-level`, `size-budget-pct` change no
byte and stay out). The `--elf` path never looks for the checkout, never
runs cargo (no `cargo metadata`), and uses as its root the directory found
by `plan::find_root`: the nearest ancestor of the input file's directory,
then of the working directory, that holds `configs/boards` (else the
working directory). The root serves board mode's lookup by id and the
`board` option's text; a printer config's boards are found as for a build.
The build hash holds the board's content and link, not its name or path,
so where a board file lies never changes it. The plan
is the build's (`plan::plan`) with the ELF in place of the build output
and no UF2 (`plan::into_prebuilt`). `flash::check_elf` then reads the file
and calls `kiseki_flash::check_prebuilt` (hash equal to the plan's, and
`image::flat_binary`: starts at the application start, fits the flash);
a failure is a refusal (exit 2) naming both hashes. That read is only the
early refusal. The flash plan's own refusals follow, then the flow:
`kiseki_flash::flash` reads the file once, first thing, and
`Target::prebuilt` makes it run `check_prebuilt` on those bytes before the
identity locks, the board, a probe or a bus is touched. Every method
writes exactly those bytes: Katapult (USB and CAN) and `rp2040-rom` (the
PICOBOOT pages and the `--uf2-dir` UF2) take the buffer, and probe-rs is
given a private copy (`private::PrivateCopy`: a new mode-0700 directory
under the temp directory, the file created exclusively with mode 0600),
never the user's path, so replacing the file after the check changes
nothing written. The copy is made just before `probe-rs download` (after
Identify, the state checks and any confirmation) and removed right after
it, before the reset: while probe-rs runs a signal is held until the tool
is reaped, so the copy is removed then too. Only a kill that cannot be
caught (SIGKILL, power loss) during the download leaves it behind, as
`<temp dir>/kiseki-flash-<pid>-<random>/`. Everything after is
unchanged, including the come-back check, whose hash is the plan's (equal
to the ELF's). `--print --elf` prints the resolved board, options, expected
hash, the ELF's hash and the flash plan (probe-rs's write line says it runs
on the private copy); a mismatch prints the plan and exits 2.

**Limitation: the device id.** The id (`device-id`) is not in the build
hash (the host checks it on its own). Two devices on the same board file
and link with the same options have equal hashes, so the image built for
one passes `check_prebuilt` for the other; it is written, and the
come-back check fails (no device answers under the expected id). Same
board and options, so electrically harmless; not changed (no hash change
for it).

Tests: `image.rs` (symbol forms, longer or foreign identifiers that are
not it, undefined/section/function symbols, no symbol table, outside every
segment, in two segments, a load address other than the virtual one read
from the flat image, overlapping segments, every truncation without a
panic); `kiseki-uf2` (overlapping segments refused); `private.rs` (the
copy's bytes, modes, removal); the `*_replaced_after_the_check_*` tests
of Katapult USB, CAN, RP2040 and probe-rs (a file whose content changes
after the first read: read once, the checked bytes written; probe-rs gets
a removed private copy); `kiseki-fwbuild` `tests/printer.rs` (each bench
option that changes the image: the plan's hash equals the build script's
from the options file and is its own);
`tests_katapult.rs`, `tests_can.rs`, `tests_rp2040.rs`, `tests.rs`
(`prebuilt_*`: a matching image flashes and comes back over Katapult USB,
Katapult CAN and the RP2040 ROM; another build's image, no identity, the
wrong start address and a missing file are refused with nothing logged,
no Katapult command, no reset, the CAN device still on the bus);
`kiseki-fwbuild` `tests/elf.rs` (arguments, a deployed tree without `fw/`
hashes as the checkout for both Trident devices and board mode by id, the
check against the plan, the binary's `--print` from a deployed tree with
`CARGO` pointing nowhere: a match exits 0, the `main` ELF for `tool`
exits 2). Checked by hand: the real EBB36 (`release-small`) and Octopus
H723 images built by `cargo build-fw --out` match from a copied `configs/`
tree, and the `main` image is refused for `tool`.

Not shown without hardware: flashing from the CM5 (hwtest 268).

## 16. The output as built (K-733)

What the tool prints was rewritten in K-733 ("CLI messages" in
`docs/development.md`); nothing about what is checked, refused or written
changed. The shape of a run:

```
Kiseki Firmware Tool 0.1
image: fw/crankyfrank-main.elf
build hash: 0x02ec11d81175db3c

main: /dev/serial/by-id/usb-katapult_stm32h750xx_3B001D...-if00
Found bare Katapult bootloader on USB 5-1

Writing image directly
Continue? [y/N] y

Katapult reports: MCU `stm32h750xx`, application at 0x08020000, block 64 bytes, version `32c53b2-dirty`
Flash before writing: the current image (stack and reset vector as expected)

writing 157540 bytes (2462 blocks of 64) to 0x08020000:
writing   [####################] 100%
verifying [####################] 100%

Done: verified 2462 blocks (4 resends, 2 NACKs)
Device is ready as 'main'
```

* The banner, `image:` and `build hash:` come from `cargo build-fw`
  (`--elf` prints `elf hash:` instead); the rest from `kiseki-flash`
  through `Env::say`, with `Env::styles` deciding whether escapes are
  written (a terminal and no `NO_COLOR`; tests and pipes see none).
* Per device: a blank line, then `name: <target>` (the serial node, the
  CAN `interface:id` or `interface:uuid`, the USB path, the UF2 drive, or
  `debug probe only (...)`), then the facts found, one per line.
* Yellow: notices the user should read (a bare bootloader, an unchecked
  identity on the probe, RP2040 and dead-board paths, an unknown state,
  the reset warning, a build-hash difference allowed by a flag). A board
  already waiting in Katapult and named by `--port` or `--katapult-uuid`
  prints no separate identity notice (owner's choice, K-733): the header
  and `Writing image directly` are the whole prompt above `Continue?`.
  Bold: the thing a line is about (path, hash, address, probe).
* Confirmations are the single question `Continue? [y/N]`; the lines
  above it say what is about to happen. The flag rules are unchanged
  (`confirm.rs`).
* Failures: one short first line, then at most a few lines of state and
  one `help:` line, then any list (`Katapult nodes on can0:`, `Kiseki USB
  devices:`, `Debug probes:`) indented under its own heading.
  `cargo build-fw` prints the first line red and ends with a red
  `Failed.`; the exit codes are unchanged. "Nothing was touched" is no
  longer repeated in the messages: a refusal says it once, and one after
  the board was reset or its node id set says `Nothing was written.`
  instead.
* The `--print` plan output is unchanged, including the `--elf` identity
  line (plain and worded as before: scripts parse it).
