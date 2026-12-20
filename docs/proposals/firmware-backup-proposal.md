# Firmware backup and restore through Katapult

Status: DECIDED design; every slice but S6 (RP2040, deferred) built (design pass 2026-12-19; slice 4
designed on the Klipper facts the same day). The direction (points 1 to 6
under "Decided") and decisions 1 to 9 under "Decisions" were decided by
the user on 2026-12-19 (decision 2 amended); what neither covers is
PROPOSED. Plan K-PLAN-32 (anchor K-1159,
slices K-1160 to K-1165); crates `kiseki-flash`, `kiseki-fwbuild`.
K-594 (a read mode that also dumps Katapult and system memory) overlaps:
its backup use is this design, its bootloader dump and system-memory
reads stay with it.

## What this is and is not

`ks-fw` (and `cargo fw`) learns to read a board's application area
through Katapult into a file, to write such a file back, and to do the
read by itself before it first flashes Kiseki over other firmware. With
it a user can move a board from Klipper to Kiseki and back without
keeping Klipper's build tree around.

| is | is not |
|---|---|
| `ks-fw backup`: the application area, from Katapult's application start to the board file's flash end, into `NAME.bin` + `NAME.backup.kdl` | a backup of Katapult itself, of option bytes, or of anything below the application start |
| `ks-fw restore FILE`: that pair written back, read back in full, and the board seen to come back as what it ran | a way to install Katapult, or to recover a board whose Katapult is gone (the debug probe does that) |
| an automatic backup inside `ks-fw flash` when the board does not run Kiseki | a backup of a board flashed by the debug probe or the RP2040 ROM (RP2040 PICOBOOT read: slice 6, deferred) |
| whole-printer backup and restore over the config's devices | a Klipper protocol client: on a serial port it sends Klipper only `identify` and the bootloader string (slice 4) |
| no wire, evaluator or firmware change; `SCHEMA_HASH` unchanged | a reader of Klipper's files or protocol: Klipper's code and docs stay unread |

### Decided (user, 2026-12-19)

1. `ks-fw backup` uses flash's board selection and Katapult entry; after
   CONNECT and the chip-family check it reads every block from the
   application start to the window end (`Mcu::window_end_kib`), then
   COMPLETE; nothing is written. `--out` is required.
2. `ks-fw restore <file>` takes either file of the pair, refuses a missing
   partner or a sha256 mismatch, checks the board, writes every block up
   to the last non-0xFF one, reads all of it back (sha256) before
   COMPLETE, then checks that the board comes back as non-Kiseki.
3. `ks-fw flash` backs up a board that does not run Kiseki, in the same
   Katapult session, after CONNECT and before the first SEND_BLOCK; on by
   default, `--no-backup` skips it; `--backup-dir` overrides where. A
   failed backup refuses the flash, nothing written.
4. The whole window is read, never stopped early at the "end" of an image.
5. Whole-printer backup and restore over `--config`: CAN nodes behind a
   USB-CAN bridge first, the bridge last, in both directions.
6. Katapult and option bytes are not backed up. RP2040 through PICOBOOT: a
   later slice, listed only.

## Facts it rests on

From `docs/katapult-interface.md` (new section "REQUEST_BLOCK addresses",
read 2026-12-19 for this design, interface facts only):

| fact | consequence here |
|---|---|
| REQUEST_BLOCK has no address check at all: it copies one block from whatever address it is given, below the application start too, and past the flash too | the client is the only bound. It reads only `[app_start, window_end)`. A backup of Katapult would be possible; it is excluded by decided point 6, and the client never sends a lower address |
| it never answers REQUEST_BLOCK with the error reply | the brief's rule "an error reply past some address ends the backup there" cannot trigger: there is no such reply. The rule is kept for a reply that does not come (below) |
| a read of an address the chip does not map is a bus fault, and Katapult's fault handlers loop forever (chip behaviour per reference manual, **not checked here**) | a board file that states more flash than the chip has would hang Katapult at the first unmapped block. Nothing has been written; a power cycle restarts the old application. New assumption 11 |
| Katapult's own `FLASH_SIZE` setting plays no part in a read | a default-built H723 Katapult (256 KiB) still reads the whole 384 KiB window |
| a page is erased only when the SEND_BLOCK of its first block arrives and it is not blank; a block written over different data gets the error reply | restore sends every block from the application start to the last non-0xFF one, all-0xFF blocks included (decided point 2) |
| REQUEST_BLOCK reads the flash (assumption 4) and has no side effect (assumed, `REQUEST_BLOCK_BEFORE_SEND`) | a backup is a sequence of reads that changes nothing, and it can run before the first SEND_BLOCK of a flash |

Where the board file's flash is not the chip's: the Sovol Zero main board
(`sovol-zero-main`, STM32H750) states 1024 KiB, and the H750's datasheet
flash is 128 KiB. A backup there reads up to 1 MiB, which is untested. If
it hangs, power-cycle the board (nothing written). Decision 7.

## Commands

### `ks-fw backup`

```sh
ks-fw backup --config printer.kdl --device toolhead --out toolhead.bin
ks-fw backup --config printer.kdl --device main --port /dev/serial/by-id/usb-Klipper_<...> --out main.bin
ks-fw backup --config printer.kdl --device toolhead --katapult-uuid 0a1b2c3d4e5f --out toolhead.bin
ks-fw backup --config printer.kdl --out backups/            # every device (slice 5)
```

| flag | meaning |
|---|---|
| board selection | as `flash`: `--config` + `--device`, `--board`, `--port`, `--katapult-uuid`, `--can-interface`, `--accept-unknown-state`, `--yes` |
| `--out NAME.bin` | required. Writes `NAME.bin` and `NAME.backup.kdl`. Refused if it does not end in `.bin` (the message names `NAME.bin`). If either file exists: asked on a terminal whether to overwrite; `--yes` overwrites without asking; no terminal and no `--yes`: refused (decision 2) |
| `--dry-run` | the plan: board, entry, window, expected blocks and time |

No image is built. Entry into Katapult is flash's: the Kiseki bootloader
request, the 1200-baud touch for a USB board that does not answer
Identify (K-929), `[0x02, uuid]` for a CAN board running Klipper named by
`--katapult-uuid` (K-925), a board already waiting (`--port`,
`--katapult-uuid`, a UART answering CONNECT). The same confirmations
apply: an unknown state, an unchecked identity, and "no Klipper host may
run for the board". A backup resets the board out of whatever it runs.

After COMPLETE the come-back check sees that the board runs what it ran,
as in restore (below).

### `ks-fw restore`

```sh
ks-fw restore toolhead.bin --config printer.kdl --device toolhead
ks-fw restore toolhead.backup.kdl --port /dev/serial/by-id/usb-katapult_<...>   # already waiting
ks-fw restore --config printer.kdl                                    # every device (slice 5)
```

The file argument is either half of the pair. `X.bin` looks for
`X.backup.kdl`, and `X.backup.kdl` for `X.bin`. A missing partner, a
length or sha256 that differs from the record, a record with `stopped-at`
(a partial read), or an unknown node in the record is refused before
anything is touched. The board is selected and entered as for flash,
including the locks, the state refusals (moving, drivers enabled) and the
confirmation, which names the file and what it holds.

### Automatic backup in `ks-fw flash`

| when | PROPOSED |
|---|---|
| the board did not answer as Kiseki before the session: the USB touch path, a CAN board running Klipper, a board already waiting in Katapult, and the UART path of slice 4 | backed up, unless the block at the application start reads erased (nothing to keep: a note says so) |
| the board answered as Kiseki | not backed up (its image is rebuildable). Decision 4 |
| `--no-backup` | skipped, with a notice before the confirmation |
| `--dry-run` | names the backup files it would write |

Location, in this order: `--backup-dir DIR`; with `--config C`,
`<dir of C>/<stem of C>/backups/` (owner's printers:
`configs/machines/bigfoot/backups/`); otherwise
`$KISEKI_DATA/firmware-backups/` (else `$XDG_DATA_HOME/kiseki`, else
`~/.local/share/kiseki`, as `firmware-builds/`). Names are
`<device>-<UTC timestamp YYYYMMDDTHHMMSSZ>.bin` and `.backup.kdl`.
`.gitignore` does not cover this today: slice 3 adds
`/configs/*/*/backups/`. Decision 5.

## The backup pair

`NAME.bin` holds the bytes from the application start, trimmed only of
trailing all-0xFF blocks (at least one block is kept). Katapult's
flashtool can write it as it is. Nothing is padded to the block size
beyond what was read.

`NAME.backup.kdl` is strict KDL, read with `kiseki-kdl`'s machinery, so
an unknown node is an error:

```kdl
firmware-backup version=1 {
    taken "2026-12-19T10:22:31Z" tool="ks-fw 0.4.0 (source 3f2a9c1e)"
    device "toolhead" config="bigfoot.kdl" board="btt-ebb36-v1.2"
    chip "STM32G0B1CB" family="stm32g0b1"
    katapult mcu="stm32g0b1xx" version="v0.0.1-96-gbc1ecea" protocol=0x00010000 \
        app-start=0x08002000 block-size=64
    link "can" interface="can0" katapult-uuid="0a1b2c3d4e5f"
    // or: link "usb" usb-path="1-1.3" serial="1d50:614e:4B0012..." katapult-serial="..."
    // or: link "uart" path="/dev/ttyS1" baud=250000
    uid-hash 0x1234567890abcdef          // only when the board ran Kiseki
    ran "klipper" evidence="can query reply: another firmware"
    // or: ran "kiseki" device-id="trident-ebb36-7572" build-hash="..." image-id="5d03b7f1"
    // or: ran "unknown" evidence="already waiting in Katapult"
    data length=131072 sha256="9f86d0..." window-end=0x08020000
    // a partial read only: stopped-at=0x08011000 reason="no reply to REQUEST_BLOCK for 10.0 s"
}
```

| field | source | used by restore for |
|---|---|---|
| `chip`, `family` | board file; Katapult's MCU string | refusing another chip family (`katflow::mcu_matches` on the restore-time CONNECT) |
| `app-start`, `block-size` | CONNECT | refusing a Katapult built with another offset or block size |
| `katapult-uuid` (CAN), `katapult-serial` (USB) | GET_CANBUS_ID; the Katapult device's sysfs serial | the identity checks below |
| `serial` (USB, what ran) | sysfs of the device before entry, when it had one | the come-back check |
| `uid-hash` | `kiseki/describe` when the board ran Kiseki | the identity check before the reset |
| `ran` | how the board answered before entry | which come-back check restore runs |
| `length`, `sha256`, `window-end` | the read | refusing a damaged pair; the extent check |
| `stopped-at` | a read that ended early | refusing restore |

`ran "klipper"` is recorded only on evidence: a CAN node that answers the
query as the other firmware (K-925's excerpt), a UART board whose
`identify` dictionary says `app "Klipper"` (slice 4; then also
`version=` and `mcu=` from it), or a USB device whose manufacturer string
is `Klipper`. A USB device whose strings say nothing is `ran "other"` and
records the strings. A board already waiting in
Katapult is `unknown`. PROPOSED.

Files are written as `NAME.bin.tmp` and `NAME.backup.kdl.tmp`, fsynced,
then renamed, `.bin` first. A pair exists completely or not at all. The
timestamp comes from the `Env` (fixed in tests).

## Data flow

```text
flash selection + locks + state checks + confirmation        (flow.rs, katflow/canflow/uartflow)
  -> enter Katapult (request / touch / [0x02,uuid] / already waiting)
  -> Client: CONNECT, check family + app start + block size
     (backup)  read_window(app_start .. window_end)  -> BackupRecord + bytes -> sink.store()
     (restore) check record vs CONNECT + identity; preflight; transfer(every block to last non-FF);
               sha256(read-back) == record; COMPLETE
     (flash)   [auto: read_window -> sink.store(), must succeed] -> preflight -> transfer -> COMPLETE
  -> come-back check: Kiseki (id, build hash, image id) | other firmware (USB, CAN, UART rules)
```

PROPOSED structure:

| piece | where | what |
|---|---|---|
| `client::read_window(start, end, block, stop, progress)` | `kiseki-flash` `katapult/client.rs` | REQUEST_BLOCK per block, stop-and-wait like every command. Returns the bytes and, when it ended early, the address and why. Never sends an address outside `[start, end)`, and `end` must be block-aligned (a misaligned tail is read only when the last block ends at or before `end`; otherwise it ends one block early and records that) |
| `backup` module | `kiseki-flash` `backup.rs` (+ `kiseki-kdl`, `sha2` deps) | `BackupRecord`, the KDL writer and strict reader, pair lookup, trimming, sha256, atomic write. One place for the format, tested with the simulated Katapult |
| the session hook | `katflow::write_session` and its CAN/UART callers | an optional backup step between the CONNECT checks and `preflight`. A failure there sends COMPLETE and refuses (`ExitKind::Failed`, "nothing was written") |
| `BackupPlan` / `RestorePlan` | `kiseki-flash` `lib.rs` | `FlashPlan` without an image, plus the record. The common checks of `flow.rs` take a target without an ELF |
| `restore` flow | `kiseki-flash` `restore.rs` | identity checks, then `transfer()` with the record's bytes (it already sends every block and reads every block back), the sha256 of the read-back, COMPLETE, the come-back check |
| CLI | `kiseki-fwbuild` `args.rs`, `flash.rs` | the `backup` and `restore` subcommands; `--no-backup` and `--backup-dir` on `flash`; the default directory |
| whole printer | `kiseki-flash` `every.rs` | `backup_every` and `restore_every` over `sequence()` with a new order (below) |

## Identity checks

| check | backup | restore |
|---|---|---|
| chip family, application start | CONNECT vs the board file (as flash) | CONNECT vs the record, and vs the board file when one is given |
| block size | recorded | CONNECT must equal the record |
| extent | `window_end` from the board file | `app_start + length` (block-padded) <= the board file's window end (`katflow::check_extent`) |
| board running Kiseki, CAN | uid_hash -> UUID, matched as flash does | uid_hash's low 6 bytes == the record's `katapult-uuid`, **before the reset**; mismatch: refused, nothing touched |
| board running Kiseki, USB | Kiseki id and port path | the record's `uid-hash` when it has one, before the reset; otherwise the Katapult device's serial == the record's `katapult-serial` after the reset, before CONNECT's checks pass (mismatch: COMPLETE, nothing written). Whether Katapult's USB serial can be computed from the chip id before the reset is OPEN for slice 2 (read Katapult's serial-number derivation, interface fact) |
| CAN, already waiting | GET_CANBUS_ID | GET_CANBUS_ID == the record's `katapult-uuid` |
| UART | none (the port is named) | the record's `uid-hash` against a board running Kiseki, before the reset; nothing else beyond CONNECT |
| board id, device name | recorded | see the rule below the table |

The rule for a record of another board id or device name (decision 10
below): a notice is enough only when a serial number, a Katapult UUID
or a chip id's hash actually matched the record. When the record holds
nothing to compare by (a UART record without `uid-hash`; a USB record
without `serial`, `katapult-serial` and `uid-hash`), another board id or
device name is refused before anything is touched, naming both. With the
same board id and device name such a restore has its identity unchecked:
asked on a terminal, `--yes --accept-unknown-state` without one, naming
what could not be compared. A record that holds something to compare but
whose values the board did not show this time (nothing matched after
CONNECT) is refused for another board id or device name, and asked the
same way otherwise; both after the reset, with COMPLETE and nothing
written.

## Come-back checks

| what ran | USB | CAN | UART |
|---|---|---|---|
| `kiseki` | `flow::come_back` with the record's id, build hash and image id | `canflow::come_back` | `uartflow::come_back` |
| `klipper` / `other` | a non-Katapult USB device reappears on the same port path within the bootloader timeout, with the recorded VID:PID:serial when the record has one. A USB-CAN bridge running Klipper has no tty, so this lists USB devices, not ttys (new `Env::usb_devices`) | the UUID answers the query as the other firmware within the timeout (assumed: its host is stopped) | weak: Katapult no longer answers CONNECT on the port; a notice says that nothing else is checked |
| `unknown` | as `other`, without the serial | as `other` | as `other` |

A failed come-back check after a verified write exits 1, as flash does:
the bytes are on the board and the read-back matched, but the board was
not seen to start.

## Fault, stop, host loss, restart

| event | backup (alone or inside flash) | restore |
|---|---|---|
| Ctrl-C during the read | stop between blocks, COMPLETE, no files (the `.tmp` files removed). Inside flash: refused, nothing written | as flash: between blocks, the board left in Katapult with a partial image, exit 3, the rerun command given |
| no reply for `stall_bound` (10 s), link lost | the read ends. Alone: a partial pair is written as `NAME.partial.bin` + `NAME.partial.backup.kdl` with `stopped-at` (decision 1), exit 1, COMPLETE tried. Inside flash: refused, nothing written | as flash's `Stage::Writing` / `Verifying`: partial image, exit 3 |
| Katapult hangs on an unmapped read (assumption 11) | as "no reply": nothing written; the message says to power-cycle and names the board file's flash size | not reachable: restore reads only what it wrote |
| disk full, directory not writable | before the reset: the directory is checked for writability and free space of at least the window size; otherwise refused, nothing touched. Failing later: COMPLETE, refused, nothing written | — |
| read-back differs | — | `VERIFY FAILED`, no COMPLETE, exit 3 |
| host power loss | the board waits in Katapult or runs the old image; no pair (atomic write) | a partial image in Katapult; restore again with `--port` / `--katapult-uuid` (record unchanged) |
| restart after a failure | run again: the board found waiting is entered as "already waiting" | the same file with the waiting board's `--port` or `--katapult-uuid`. Restore must accept an already-waiting board for exactly this reason |

The tail after a restore: restore writes up to the record's length and no
further. Pages past it keep what they held, for example the end of a
larger Kiseki image. Katapult checks only the first word and the restored
firmware ends before them, so the board runs; a later backup of it
includes those stale bytes. They are left (decision 3).

## Klipper over a UART (slice 4)

Today `uartflow` refuses a port that answers neither CONNECT nor Kiseki,
because a UART has no touch. Slice 4 sends Klipper's own out-of-band
bootloader request instead, after checking with Klipper's `identify` that
the port really holds a Klipper board for this chip. Facts:
`docs/klipper-interface.md` (clean-room exception 4: a separate agent
extracted them from Klipper's source; no Kiseki agent read Klipper).

**Invariant (PROPOSED): `ks-fw` sends a Klipper board nothing but
`identify` (id 1) blocks, `0x7E` sync bytes and the 32-byte bootloader
string.** Command id 0, an id past the build's table, or a malformed
parameter shuts a Klipper board down, and every id other than 0 and 1
depends on the build. Not even `get_config`, though it would tell whether
a host had configured the board, is sent: the one invariant is worth more
than that line in the confirmation.

### Sequence

| step | what | refusal or failure |
|---|---|---|
| 1 | select the board as today: the config's `link "uart" path=`, or `--port`; claim the serial lock and open exclusively (`TIOCEXCL`, as today) | an open that fails because the port is held: **"a Klipper host (or another program) holds `/dev/ttyS1`: stop it (`sudo systemctl stop klipper`); nothing was sent"**. Klipper's host opens its port exclusively, so this is how a running Klipper host shows (root can bypass it; `ks-fw` is not run as root) |
| 2 | Katapult CONNECT probe at the link's `baud=` (as today) | Katapult answers: the board is already waiting; flow as today |
| 3 | Kiseki Identify at the link's baud (as today) | Kiseki answers: flow as today |
| 4 | Klipper identify at `--klipper-baud` (default: the link's `baud=`, Klipper's default being 250000 too): `0x7E`, then `identify offset=0 count=40` with sequence 0. A NAK carries the board's expected sequence; the block is resent once with it. Then chunks of 40 bytes until an empty reply (cap 64 KiB, bounded by `timeouts.bootloader`), inflated (zlib), parsed as JSON | no valid Klipper block: refused as today ("answers neither ..."), now naming `--klipper-baud`. Nothing was sent but probes |
| 5 | checks on the dictionary: `app` is `"Klipper"`; `config.MCU` names the board file's chip (`katflow::mcu_matches`, the same rule as Katapult's MCU string: `stm32f103xe` for an F103, `stm32f407` accepted for the GD32F425); `config.SERIAL_BAUD` equals the baud in use | no `app` (an older build): refused, "enter Katapult by hand and name it with `--port`". Another chip: refused, "another board on this port?". All before anything that changes the board: **nothing touched** |
| 6 | confirmation: board, port, Klipper `version`, `config.MCU`, then: the board is reset whatever it is doing; no Klipper host may run for it; **Katapult must be installed with application offset `0x...` at this baud: without it the board reboots into its ROM loader (STM32: USB DFU; F1/F4: a HID or stm32duino bootloader; RP2040: USB boot), and on some boards that mode powers a heater**. On a terminal, one question; without one, `--yes --accept-unknown-state` | not confirmed: refused, nothing touched |
| 7 | the auto-backup's directory check (slice 3), then `0x7E` and the 32-byte string at `--klipper-baud`; close | — |
| 8 | reopen at the link's baud (Katapult's) and send CONNECT until it answers, within `timeouts.bootloader`; then the session as today (backup, write, come-back) | below |

Why the probes of steps 2 and 3 are harmless to a Klipper board: they are
framing errors to it, which cost one NAK and change nothing. A shutdown
would need a valid Klipper block (a 16-bit CRC match, the sequence nibble
and the `0x7E` in place) carrying a bad id. A shutdown is also the safe
side.

The identify check replaces the bare `--runs-klipper` assertion of
the first version of decision 6. The board's identity is still unchecked beyond its chip family,
and its state is unknown; those are confirmed as on the CAN path (K-925).

### When Katapult does not answer

The dictionary does not show whether Katapult is installed. Klipper looks
for Katapult's signature and, without it, reboots into the chip's
fallback loader. During step 8's wait `ks-fw` also lists USB devices and
looks for a ROM loader appearing (ST DFU `0483:df11`, RP2040 boot
`2e8a:0003`); that shows only if the board's USB is connected to this
host. On timeout:

```text
error: Katapult did not answer on /dev/ttyS1 within 10 s: nothing was written
  The board left Klipper. Without Katapult (or with Katapult at another baud or
  offset) it is now in its ROM loader (STM32: USB DFU; F1/F4: HID or stm32duino;
  RP2040: USB boot), where some boards power a heater output.
  Switch the board's power off now. After power-on it runs Klipper again.
  [seen on USB: 0483:df11 STM32 BOOTLOADER on 1-1.4]
help: install Katapult (docs/user/05-flashing.md "Installing Katapult"), or check
  that it is built for 250000 baud and application offset 0x4000
```

Exit 1 ("failed after the board was reset, nothing written").

### Back to Klipper without a write

Klipper's dictionary command `reset` makes Katapult start the application
at once. `ks-fw` does not need it (COMPLETE starts the application from
Katapult, and `reset` has a build-dependent id), so it is not used.

### Facts used, by step

| step | facts (`docs/klipper-interface.md`) |
|---|---|
| 4 | block framing, CRC high byte first, sequence and NAK, integer encoding, ids 0 and 1, zlib + JSON |
| 5 | `app`, `config.MCU`, `config.SERIAL_BAUD` |
| 6, timeout | the fallback loaders and the DFU heater warning |
| 7 | the 32-byte UART string and the leading `0x7E` |
| 1 | `TIOCEXCL` |

### Tests (virtual time)

A simulated Klipper board in `kiseki-flash`'s tests, built from the facts
alone: framing, a sequence kept across connections, NAK, `identify`
serving a zlib dictionary, the bootloader string. It turns into the
simulated Katapult, or, with `no_katapult`, goes silent and puts
`0483:df11` on the simulated USB list. It records every decoded command
id; **any id but 1 shuts it down and fails the test**. Cases: start
sequences other than 0; a NAK; a corrupt reply; a dictionary without
`app`; another `config.MCU`; a `SERIAL_BAUD` other than the baud in use;
a port held; Katapult missing (the message above, nothing written); the
whole flash and backup; a Kiseki board and a waiting Katapult on the same
path untouched by the Klipper probe (it is never reached). The encoder is
checked against the extraction's computed frames
(`08 10 01 00 28 5E 9F 7E`, `08 11 01 00 28 42 24 7E`, ACK `05 11 8F 08 7E`).

### Cost

About 400 lines and tests. A new dependency for the inflate:
`miniz_oxide` (pure Rust, MIT/Zlib/Apache-2.0, already in `Cargo.lock`
through other crates); `serde_json` for the dictionary. The dictionary is
a few KiB, so the read takes about 100 identify round trips at 250000
baud, well under a second (unmeasured).

### The same check on the other entry paths

The fallback hazard is not the UART's alone: the 1200-baud touch (K-929)
resets a Klipper USB board the same way, and without Katapult that board
also lands in ROM DFU. Today the USB path says only "no Katapult device
appeared ... it probably runs that firmware still", which the facts
contradict for a Klipper board without Katapult. Separate issue, not
part of slice 4 (decision 9): identify over the USB tty before the touch
(same framing; no `SERIAL_BAUD` on a USB build), with the same app and
chip checks, the Katapult-must-be-installed line in the confirmation and
the switch-off message. Klipper's CAN path is not covered by the facts:
talking to a Klipper node needs Klipper's CAN admin id assignment, which
was not extracted. The CAN path keeps its query-reply evidence, but its
no-Katapult message ("restarts Klipper", `docs/user/05-flashing.md`) is
unverified and gets the same warning.

## Whole printer (slice 5)

PROPOSED order for both directions: CAN devices first, then the USB and
UART devices that are not the CAN interface, then the board that provides
the CAN interface (the device with a `bridge ... interface=` child whose
interface the CAN devices use, `docs/config.md`). Entering Katapult on the bridge removes `can0`, so it must
come after the nodes behind it. On restore the nodes come back as Klipper
over the bridge's Kiseki `can0`, and only then is the bridge returned to
Klipper. `flash_order` gets the same rule (today it puts every non-CAN
device after the CAN devices, in config order).

| command | `--out` / source |
|---|---|
| `backup --config C --out DIR/` | a directory, created if missing; `DIR/<device>.bin` + `.backup.kdl` per device; refused if any of those files exist; every device pre-checked first, as `flash_every` does |
| `restore --config C [DIR]` | `DIR` holds `<device>.bin` pairs, or, without `DIR`, the newest auto-backup per device in the config's backup directory. The pairs chosen are listed before the single confirmation; a device with no pair is skipped, and the list says so (decision 8) |

Boards running Klipper cannot be found from the config (they answer no
Kiseki discovery), and `--katapult-uuid` / `--port` are one-board flags.
So a whole-printer backup covers boards running Kiseki and boards already
waiting. The usual Klipper-to-Kiseki move makes its backups one board at a
time through flash's auto-backup, and the whole-printer restore uses them.

## Testing on the simulator (virtual time)

All of it in `kiseki-flash`'s tests with `SimKatapult` / `SimPort`,
`cansim`, the UART tests' simulated port and the test `Env`. No hardware.

| test | shows |
|---|---|
| backup of a window holding an image, a gap of 0xFF and stale data near the end | the bytes equal the simulated flash up to the last non-0xFF block; the sha256 and the KDL round trip; only `[app_start, window_end)` was requested (the sim logs every address) |
| sim: REQUEST_BLOCK outside its flash stops answering forever (assumption 11's behaviour, new `SimKatapult::hang_outside`) | the client never triggers it; a board file one block too large ends the backup as "no reply", writes nothing to the board, and leaves a partial pair |
| restore of a backup whose image holds an all-0xFF block at a page start over stale bytes (regression for decided point 2) | the flash after restore equals the backup over its length; `reerased` stays 0; no block skipped |
| restore refusals: missing partner, sha256, partial record, another family, app start, block size, UUID, uid_hash | each refused with nothing sent (or, after the reset, COMPLETE and nothing written: zero SEND_BLOCK in the sim's log) |
| auto-backup inside flash | every REQUEST_BLOCK of the backup precedes the first SEND_BLOCK; the pair exists before the first SEND_BLOCK; a failed backup (link cut, disk full by a failing sink) gives zero SEND_BLOCKs and COMPLETE |
| interrupts at each phase, faults of `Fault` (drop, corrupt, long length, cut-off) during the read | the outcomes in the table above |
| CAN (cansim): Klipper node via `[0x02, uuid]`, backup, flash, restore, come-back as the other firmware | the whole round trip on one simulated bus |
| whole printer: bridge + CAN node | the order of both directions, and a failure that stops the run before the bridge |
| virtual-time duration of a full G0B1 window over each simulated link | the time model below (simulated, not measured) |

## Costs

| cost | number |
|---|---|
| wire, firmware, evaluator | none |
| flash/RAM on the device | none |
| host RAM | one window, at most 2 MiB (RP2040, slice 6); 504 KiB on a G0B1 |
| disk per backup | at most the window less the trailing 0xFF: <= 504 KiB (SKR, G0B1), <= 120 KiB (EBB36), <= 384 KiB (H723) |
| time per block, estimated, **unmeasured** | USB full speed: one 12-byte request and an 80-byte reply, about 1 to 2 ms round trip. CAN 1 Mbit/s: 12 classic frames, about 2 ms. UART 250000 baud: 92 bytes, about 3.7 ms |
| time for a whole window, from those estimates | SKR Mini E3 V3 (8064 blocks of 64 B) 8 to 16 s over USB; EBB36 (1920 blocks) about 4 s over CAN; Manta H723 (6144) 6 to 12 s; SV06 ACE main (7936 over UART) about 30 s. The hwtests record the real ones |
| restore | as a flash of the same length: writes, the erases (H723 up to 4 s per 128 KiB sector), and the full read-back |
| code, rough | S1 ~900 lines + tests; S2 ~600; S3 ~250; S4 ~400; S5 ~300 |

The read is stop-and-wait. Pipelining several REQUEST_BLOCKs is an
optimisation idea (an issue), not part of this design.

## Build plan

| slice | what | crates | blocked by |
|---|---|---|---|
| S1 | `read_window`; the backup pair (format, strict reader, atomic write, trimming); `ks-fw backup` / `cargo fw backup` for USB (Kiseki, touch, waiting), CAN (Kiseki, K-925, waiting) and UART (Kiseki, waiting); come-back checks for `kiseki` and `other`; assumption 11 in `assumed.rs`; sim `hang_outside`; user doc section | `kiseki-flash`, `kiseki-fwbuild` | — |
| S2 | `ks-fw restore`: pair lookup, identity checks, every block written, full read-back and sha256, come-back; restore of an already-waiting board | same | S1 |
| S3 | auto-backup in `flash`: the session hook, `--no-backup`, `--backup-dir`, default directories, `.gitignore` line, `--dry-run` line | same | S1 |
| S4 | Klipper reboot over a UART: identify check, `--klipper-baud`, the bootloader string, the no-Katapult message, the simulated Klipper board | `kiseki-flash`, `kiseki-fwbuild` | S1 (the backup record's `ran`); the facts are in `docs/klipper-interface.md` |
| S5 | whole-printer backup and restore, bridge-last order (flash too) | `kiseki-flash` `every.rs`, `kiseki-fwbuild` | S2, S3 |
| S6 | RP2040 through PICOBOOT read | `kiseki-flash` `picoboot` | deferred |

Hardware tests (filed in the printers' plans): back up deadender's SKR
Mini E3 V3 running Klipper over USB and compare the prefix with the
user's own `klipper.bin`; the same on bigfoot's EBB36 over CAN; a full
round trip Klipper -> Kiseki -> Klipper on bigfoot with the Klipper host
reconnecting; the SV06 ACE main board over its UART once S4 exists.

### As built: S1

`ks-fw backup` (`kiseki-flash` `backup.rs`, `client::read_window`; the
CLI in `kiseki-fwbuild`) as designed above, with the user's amendment to
decision 2 and these differences:

- `--out` must end in `.bin`. An existing `NAME.bin`, `NAME.backup.kdl`
  or partial file is overwritten after a question on a terminal, or with
  `--yes`; with neither, the run is refused before the board is touched.
- The record has `board` as a node of its own and `device "<name>"
  config=...` only when a config names the device. `link "usb"` records
  `usb-path`, `usb-id` (the running firmware's `VID:PID` from sysfs),
  `serial` (the running firmware's USB serial number, sysfs `serial` of
  the device behind the named tty, when it was listed) and
  `katapult-serial` (the Katapult device's, read when its node is found);
  each only when sysfs shows it. `serial` holds the serial number alone,
  not `VID:PID:serial` as in the example above.
- A USB board that does not answer Identify is recorded as `ran "other"`:
  its USB strings are not read, so `ran "klipper"` comes only from a CAN
  node answering the query as another firmware.
- A window that is not a whole number of Katapult's blocks is refused
  after CONNECT (COMPLETE, nothing read) instead of read one block short.
- Files are put in place without replacing one that appeared after the
  check (`link`, not `rename`) unless the user agreed to overwrite; the
  record goes first and the raw file last. A complete backup removes an
  earlier partial pair; a partial pair leaves an earlier complete one.
- The directory is checked for writability before the reset (a probe
  file), not for free space.
- The pair is written before COMPLETE; a lost COMPLETE reply is a notice,
  and the come-back check decides. The partial pair is not trimmed.
- The come-back check of a board found waiting (`unknown`): over USB as
  `other`; over CAN its UUID answering as another firmware, else only a
  notice (a node with its node id set does not answer the query, so a
  Katapult still waiting cannot be seen that way); over a UART that
  Katapult no longer answers CONNECT.

### As built: S3

The automatic backup in `ks-fw flash` as designed above (decisions 4
and 5), with these choices:

- The hook is in `katflow::write_session`, after CONNECT and its checks
  and before the read-back check: a board whose entry path recorded
  anything but `ran "kiseki"` is read. It reads the first block first;
  erased, it notes so and reads nothing more. Every REQUEST_BLOCK of the
  backup precedes the first SEND_BLOCK.
- The directory is made and probed with a file on the entry paths of
  boards that did not answer as Kiseki (the USB touch, a waiting
  Katapult on USB, CAN or a UART, a CAN node running Klipper), before
  their question, and by the pre-check of the USB touch and the UART
  Klipper paths; a pair name already taken is refused there too. Free
  space is not checked (K-1188). A board that answers as Kiseki gets no
  directory.
- Inside a flash a read that ends early, an interrupt or a pair that
  cannot be put in place sends COMPLETE and refuses the flash (exit 1,
  nothing written). A read that ends early leaves no file, not a partial
  pair; a pair name taken during the read keeps the data in the `.tmp`
  files; the pair is never put over an existing file.
- The time stamp is the run's start (`ks-fw` takes it once), so every
  device of one `flash` run shares it.
- `--backup-dir` is relative to the caller's directory; `--no-backup`
  and `--backup-dir` do not go together. `debug-run` and the daemon's
  Setup flashing take no backup.

### As built: decision 9 (K-1171)

- The Klipper client (`kiseki-flash` `klipper.rs`) is shared with
  slice 4: framing, the integer encoding, `identify` with up to two
  resends per chunk on a NAK (with its sequence) and up to two after a
  lost or corrupt response (with the sequence an ACK carried); a board
  that sends no valid block is asked twice before it counts as not
  Klipper; zlib through `miniz_oxide` and JSON through
  `serde_json`. A late ACK of the previous chunk (it repeats the
  sequence just sent) is ignored, not taken for a NAK.
- USB: a board that does not answer Kiseki's Identify is asked
  Klipper's `identify` (the tty opened exclusively, then closed) before
  the touch. Klipper with `app` Klipper and a matching `config.MCU`: the
  question names its version and chip, that no Klipper host may run and
  that Katapult must be installed (application start, ROM loader,
  heater); the record says `ran "klipper"` with `version=` and `mcu=`.
  Klipper with another chip or without `app`, or a Klipper dictionary
  that cannot be read: refused, nothing sent but `identify`. **A board
  that does not answer `identify` at all (other firmware, or a Kiseki
  image that hangs) still gets the touch after today's question
  (K-929), which now also says that Katapult must be installed and what
  the ROM loader may do.** `--check` and the check pass of a run of
  every device ask `identify` too and check the backup directory.
- The no-Katapult failure after the USB touch and after the CAN reboot
  of another firmware (the wait over, interrupted, or the CAN query
  failing) says to switch the board's power off now, names
  the ROM loaders, and lists any `0483:df11` / `2e8a:0003` device seen on
  this computer's USB during the wait (sysfs, nothing opened). After a
  touch of a board that did not answer as Klipper it adds that its
  firmware may not reset on the touch.
- Over USB the wait for Katapult looks for ROM loaders on every pass,
  after any reset (a Kiseki board's request into Katapult too): one on
  the board's own USB port path ends the wait at once with that
  failure; one on another path is only listed.

### As built: S4

Slice 4 as designed, on the client of decision 9's issue
(`klipper.rs`), with these choices:

- In `uartflow::running`, after Kiseki's Identify fails, the Kiseki
  session's port is closed and Klipper's `identify` runs at
  `--klipper-baud` (default the link's `baud=`) on a port opened
  exclusively; a held port (`EBUSY`) is refused as a Klipper host to
  stop, on every open of the UART path.
- The checks are the dictionary's `app`, `config.MCU` and
  `config.SERIAL_BAUD`, all before the question. A board that sends no
  valid Klipper block is refused as before, the message naming
  `--klipper-baud`.
- The question is asked on a terminal unless both `--yes` and
  `--accept-unknown-state` are given; without a terminal both are needed.
  The auto-backup's directory check comes before it.
- The request is `0x7E` and the 32-byte string on a fresh exclusive open
  at `--klipper-baud`, closed at once; then CONNECT at Katapult's rate
  (the board file's `bootloader "katapult" baud=`, else the link's)
  until Katapult answers within `timeouts.bootloader`. On timeout the
  message is the one above, with the ROM loaders seen on USB looked up
  once when the wait ends.
- The record is `ran "klipper" evidence=... version=... mcu=...`.
- `--klipper-baud` exists on `flash` and `backup`.

### As built: S2

`ks-fw restore FILE` (`kiseki-flash` `restore.rs`; the CLI in
`kiseki-fwbuild`) as designed above, with these choices:

- The pair is read and checked first (`restore::load`): the partner, the
  strict record, no `.partial` name and no `stopped-at`, the length and
  sha256, and a length that is a whole number of the record's blocks.
  Then, still before anything is touched, against the board file: the
  chip family (and Katapult's recorded MCU string through
  `katflow::mcu_matches`), the application start, the same link kind,
  and `katflow::check_extent` with the record's block size. Another board
  id or device name follows the rule under "Identity checks": a notice
  only when something of the identity matched (`restore::check_session`
  decides after CONNECT), refused before anything is touched when the
  record holds nothing to compare, and with nothing to compare and the
  same names the unchecked-identity question (`restore::unchecked_identity`).
- Identity before the reset: the chip id's hash of a board running
  Kiseki against the record's `uid-hash` (both known, USB and UART); over USB the
  running firmware's serial number against the record's `serial`, only
  when the device has the record's `usb-id` (the same firmware: a Kiseki
  image has another serial number than the Klipper that was read); over
  CAN the Katapult UUID the board will answer under (from its chip id or
  `--katapult-uuid`). After CONNECT: the block size and application start
  against the record's, Katapult's USB serial number and the CAN UUID
  against the record's; a mismatch sends COMPLETE, nothing written.
  Katapult's USB serial number is not computed before the reset (the
  OPEN point of the identity table): it is compared after the reset only.
- The write is the flash's (`client::transfer_verified`): every block of
  the record's length, all-0xFF ones included, each read back and
  compared, then the sha256 of the read-back against the record before
  COMPLETE. A sha256 difference is `VERIFY FAILED` like a block
  difference (no COMPLETE, exit 3).
- The come-back check uses what the record says ran. Over USB a restore
  waits for a non-Katapult device on the port path with the recorded
  serial number (when there is one; a device with another one is named
  in the failure), then asks it Klipper's `identify` (only identify) and
  prints its app and version; not answering is no failure. Over a UART a
  record of Klipper needs Katapult gone and Klipper's `identify` to
  answer at `--klipper-baud` (default the link's `baud=`) within the
  come-back time. Over CAN, as a backup's.
- A restore takes no automatic backup of what the board runs.
- `--dry-run` prints the restore plan (the file, the checks, the blocks).

### As built: S5

`backup_every` and `restore_every` (`kiseki-flash` `every.rs`) over the
same `sequence()` as `flash_every`, with these choices:

- The order (`flash_order`, for flash too): CAN devices, then the
  others, then every non-CAN device with a `bridge` node
  (`Target::bridge`, the config's `bridge ... interface=`), each group in
  the config's order. A bridge whose interface no CAN device uses goes
  last as well.
- `backup --out DIR/`: a trailing `/` marks the directory (created when
  missing); with one device (or `--device`) it writes
  `DIR/<device>.bin`. Existing files of every device are named in one
  question on a terminal (decision 2 as amended), `--yes` overwrites, and
  otherwise the run is refused before any check. Each device's check is
  a write probe of the directory and the flash's pre-check, which also
  refuses a device not flashed through Katapult (`backup::check_plan`,
  shared with `backup()`); so does a restore's (`restore::check_plan`). A
  config with such a device (an RP2040 Eddy) is backed up one device at a
  time with `--device`. `--dry-run` creates nothing.
- `restore --config C [DIR]`: `DIR/<device>.bin` (either half of a pair
  present makes it the device's, so a half pair is refused, not skipped),
  or without DIR the newest `<device>-<YYYYMMDDTHHMMSSZ>.bin` in the
  automatic backup directory (`--backup-dir` names another) that is a
  complete pair recorded as Klipper or another firmware. Newer ones that
  are not (a damaged or half pair, one recorded as Kiseki, one taken of a
  board already waiting in Katapult, which may hold part of an image a
  failed flash wrote) are passed over, each named with why. A record taken
  with another printer config's file name gets a line saying so. Every
  pair is loaded and checked before anything is touched; a device without
  one is skipped and listed so. The list and one question (or `--yes`)
  come before the checks; that answer stands for each device's plain
  question only (`RestoreSpec::confirmed`; the plans keep their own
  `--yes`). An unknown state, an unchecked identity and a board's
  warnings before its reset are still asked per board, unless `--yes
  --accept-unknown-state` was given. A write that fails on a board names
  the one-board command (`--device NAME FILE`) for its recovery.
- The flags for one board are refused without `--device`, as for flash.

## Where older text disagrees

- `docs/katapult-interface.md` "UART": "a device running something other
  than Klipper must request the bootloader its own way", and
  `uartflow.rs`'s "There is no touch on a UART: a board that answers
  neither is refused". Slice 4 changes that for a port whose `identify`
  answers as Klipper. A pointer to this proposal is there; the code text
  changes with the slice.
- `docs/user/05-flashing.md` said a Klipper board without Katapult
  "fails with nothing written" over USB and "restarts Klipper" over CAN.
  The manual now says what `docs/klipper-interface.md` shows: over USB it
  reboots into its ROM loader (switch it off), and over CAN what it does
  is not known. The code side (the identify check and the switch-off
  message) is decision 9's issue.
- The brief's client rule that "an error reply past some address ends the
  backup there" does not match the source: REQUEST_BLOCK has no error
  reply, and a read past the flash hangs Katapult. The client therefore
  never reads past the board file's flash end, and a missing reply ends
  the read.

## Decisions (user, 2026-12-19)

All nine were decided as recommended, decision 2 amended.

1. **A backup read that ends early (alone, not inside flash):** written
   as `NAME.partial.bin` + `NAME.partial.backup.kdl` with `stopped-at`;
   restore refuses them.
2. **`--out` without `.bin`, or existing files** (amended): `--out`
   without `.bin` is refused. If `NAME.bin` or `NAME.backup.kdl` exists,
   `ks-fw backup` asks on a terminal whether to overwrite; `--yes`
   overwrites without asking; with no terminal and no `--yes` it refuses.
   The pair is replaced atomically as written (`.tmp`, fsync, rename).
3. **Pages past the restored length:** left as they are.
4. **When flash backs up automatically:** whenever the board did not
   answer as Kiseki and its first block is not erased, boards already
   waiting in Katapult included.
5. **The backup directory next to a config:**
   `<config dir>/<config stem>/backups/`, with `.gitignore`
   `/configs/*/*/backups/`.
6. **How slice 4 decides a UART board runs Klipper:** Klipper's
   `identify` on the config's UART path or `--port` (`app` Klipper,
   matching `config.MCU`, `SERIAL_BAUD` equal to the baud in use), then
   the confirmation (unknown state, Katapult must be installed, the
   ROM-loader heater warning) or `--yes --accept-unknown-state`; no
   assertion flag; `--klipper-baud` defaulting to the link's `baud=`.
7. **The read's end:** the board file's flash end everywhere; a hang is
   documented with the power cycle; the Sovol Zero is marked untested.
8. **Whole-printer restore source:** a directory of `<device>.bin` pairs,
   defaulting to the newest auto-backup per device, listed before one
   confirmation; devices without a pair are skipped.
9. **The identify check before the USB 1200-baud touch** (K-1171, not
   slice 4): identify over the USB tty before the touch, the same app and
   chip checks and confirmation as the UART; anything else refused as
   today; the switch-off message when Katapult does not answer, on USB
   and CAN.

Decided by the user on 2026-12-20, as built: a USB board that does not
answer Klipper's `identify` still gets the 1200-baud touch after the
confirmation; `--klipper-baud` is ignored without a notice on USB and CAN
devices.

10. **Restore identity** (2026-12-20, set by the coordinator in the S2
    review's fix round; PROPOSED to the user): another board id or device
    name in the record is a notice only when a serial number, Katapult
    UUID or chip id's hash matched. With nothing to compare it is refused,
    naming both; with nothing to compare and the same names, the restore
    is an unchecked identity, asked on a terminal or answered by `--yes
    --accept-unknown-state`. A whole printer's one question answers
    neither.
