# Firmware backup and restore through Katapult

Status: PROPOSED (design pass 2026-12-19). The direction (points 1 to 6
under "Decided") was decided by the user on 2026-12-19; everything else
here is PROPOSED, and the points still open are marked OPEN and listed
under "Decisions needed from the user". Plan K-PLAN-32 (anchor K-1159,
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
| whole-printer backup and restore over the config's devices | a way to reach a board running Klipper over a UART before slice 4's facts exist |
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
| REQUEST_BLOCK has no address check at all: it copies one block from whatever address it is given, below the application start too, and past the flash too | the client is the only bound. It reads only `[app_start, window_end)`. A backup of Katapult would be possible; it is excluded by decision 6, and the client never sends a lower address |
| it never answers REQUEST_BLOCK with the error reply | the brief's rule "an error reply past some address ends the backup there" cannot trigger: there is no such reply. The rule is kept for a reply that does not come (below) |
| a read of an address the chip does not map is a bus fault, and Katapult's fault handlers loop forever (chip behaviour per reference manual, **not checked here**) | a board file that states more flash than the chip has would hang Katapult at the first unmapped block. Nothing has been written; a power cycle restarts the old application. New assumption 11 |
| Katapult's own `FLASH_SIZE` setting plays no part in a read | a default-built H723 Katapult (256 KiB) still reads the whole 384 KiB window |
| a page is erased only when the SEND_BLOCK of its first block arrives and it is not blank; a block written over different data gets the error reply | restore sends every block from the application start to the last non-0xFF one, all-0xFF blocks included (decision 2) |
| REQUEST_BLOCK reads the flash (assumption 4) and has no side effect (assumed, `REQUEST_BLOCK_BEFORE_SEND`) | a backup is a sequence of reads that changes nothing, and it can run before the first SEND_BLOCK of a flash |

Where the board file's flash is not the chip's: the Sovol Zero main board
(`sovol-zero-main`, STM32H750) states 1024 KiB, and the H750's datasheet
flash is 128 KiB. A backup there reads up to 1 MiB, which is untested. If
it hangs, power-cycle the board (nothing written). OPEN, decision 7.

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
| `--out NAME.bin` | required. Writes `NAME.bin` and `NAME.backup.kdl`. PROPOSED: refused if it does not end in `.bin` (the message names `NAME.bin`); refused if either file exists, with no flag to overwrite (decision 2) |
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
| the board answered as Kiseki | not backed up (its image is rebuildable). OPEN, decision 4 |
| `--no-backup` | skipped, with a notice before the confirmation |
| `--dry-run` | names the backup files it would write |

Location, in this order: `--backup-dir DIR`; with `--config C`,
`<dir of C>/<stem of C>/backups/` (owner's printers:
`configs/machines/bigfoot/backups/`); otherwise
`$KISEKI_DATA/firmware-backups/` (else `$XDG_DATA_HOME/kiseki`, else
`~/.local/share/kiseki`, as `firmware-builds/`). Names are
`<device>-<UTC timestamp YYYYMMDDTHHMMSSZ>.bin` and `.backup.kdl`.
`.gitignore` does not cover this today: slice 3 adds
`/configs/*/*/backups/`. OPEN, decision 5.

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
query as the other firmware (K-925's excerpt), or a USB device whose
manufacturer string is `Klipper`. A USB device whose strings say nothing
is `ran "other"` and records the strings. A board already waiting in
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
| UART | none (the port is named) | none beyond CONNECT; the confirmation says so |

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
| no reply for `stall_bound` (10 s), link lost | the read ends. Alone: a partial pair is written as `NAME.partial.bin` + `NAME.partial.backup.kdl` with `stopped-at` (OPEN, decision 1), exit 1, COMPLETE tried. Inside flash: refused, nothing written | as flash's `Stage::Writing` / `Verifying`: partial image, exit 3 |
| Katapult hangs on an unmapped read (assumption 11) | as "no reply": nothing written; the message says to power-cycle and names the board file's flash size | not reachable: restore reads only what it wrote |
| disk full, directory not writable | before the reset: the directory is checked for writability and free space of at least the window size; otherwise refused, nothing touched. Failing later: COMPLETE, refused, nothing written | — |
| read-back differs | — | `VERIFY FAILED`, no COMPLETE, exit 3 |
| host power loss | the board waits in Katapult or runs the old image; no pair (atomic write) | a partial image in Katapult; restore again with `--port` / `--katapult-uuid` (record unchanged) |
| restart after a failure | run again: the board found waiting is entered as "already waiting" | the same file with the waiting board's `--port` or `--katapult-uuid`. Restore must accept an already-waiting board for exactly this reason |

The tail after a restore: restore writes up to the record's length and no
further. Pages past it keep what they held, for example the end of a
larger Kiseki image. Katapult checks only the first word and the restored
firmware ends before them, so the board runs; a later backup of it
includes those stale bytes. PROPOSED: leave them (decision 3).

## Klipper over a UART (slice 4, facts pending)

Today `uartflow` refuses a port that answers neither CONNECT nor Kiseki,
because a UART has no touch. The user wants `ks-fw` to send Klipper's
reboot-to-bootloader request on the port. A user-granted clean-room
exception (2026-12-19) lets a separate fact-extraction agent read
Klipper's source for that serial interface only. It writes the facts in
its own words, and they are recorded with their sources in
`docs/klipper-interface.md` or `docs/katapult-interface.md`. No Kiseki
agent reads Klipper itself. Slice 4 is designed on those facts once they
exist; until then:

| fact | status |
|---|---|
| the frame of a request to a Klipper board over serial (framing, CRC, sequence byte) | PENDING (fact extraction) |
| whether the reboot command's id is fixed, or must first be learned from the board (an identify or dictionary exchange) | PENDING. If a handshake is needed, the slice implements only what the facts name, nothing more |
| the baud a Klipper board's UART runs at, and whether it can differ from Katapult's build rate | PENDING. PROPOSED `--klipper-baud` (default: the link's `baud=`); Katapult is then reached at the link's baud |
| what the board does on the request (reset into Katapult's RAM request, a delay), and what the host must do after it | PENDING |

PROPOSED safety stance, the same as CAN K-925:

- Only for a port the user names with `--port`, together with an explicit
  assertion flag `--runs-klipper` (decision 6). Never guessed: the port
  is first probed with CONNECT, and when Katapult answers, the board is
  already waiting.
- The state is unknown and the identity unchecked. A terminal
  confirmation, or `--yes --accept-unknown-state`, is required, and it
  says that no Klipper host may run for the board, because the request
  resets the board under it.
- The serial lock on the port is taken before anything is sent. A port
  held by another process is refused (`flow::port_held`).
- After the request, CONNECT until Katapult answers, bounded as today.
  If no answer comes: "nothing written; the board probably still runs
  Klipper".
- It works for `flash`, `backup` and, through the auto-backup, flash's
  first move.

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
| restore of a backup whose image holds an all-0xFF block at a page start over stale bytes (regression for decision 2) | the flash after restore equals the backup over its length; `reerased` stays 0; no block skipped |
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
| code, rough | S1 ~900 lines + tests; S2 ~600; S3 ~250; S4 ~300 (estimated before its facts); S5 ~300 |

The read is stop-and-wait. Pipelining several REQUEST_BLOCKs is an
optimisation idea (an issue), not part of this design.

## Build plan

| slice | what | crates | blocked by |
|---|---|---|---|
| S1 | `read_window`; the backup pair (format, strict reader, atomic write, trimming); `ks-fw backup` / `cargo fw backup` for USB (Kiseki, touch, waiting), CAN (Kiseki, K-925, waiting) and UART (Kiseki, waiting); come-back checks for `kiseki` and `other`; assumption 11 in `assumed.rs`; sim `hang_outside`; user doc section | `kiseki-flash`, `kiseki-fwbuild` | — |
| S2 | `ks-fw restore`: pair lookup, identity checks, every block written, full read-back and sha256, come-back; restore of an already-waiting board | same | S1 |
| S3 | auto-backup in `flash`: the session hook, `--no-backup`, `--backup-dir`, default directories, `.gitignore` line, `--dry-run` line | same | S1 |
| S4 | Klipper reboot over a UART: `--runs-klipper`, `--klipper-baud`, the request frame | `kiseki-flash`, `kiseki-fwbuild`, the interface doc | the Klipper serial facts (fact-extraction agent) |
| S5 | whole-printer backup and restore, bridge-last order (flash too) | `kiseki-flash` `every.rs`, `kiseki-fwbuild` | S2, S3 |
| S6 | RP2040 through PICOBOOT read | `kiseki-flash` `picoboot` | deferred |

Hardware tests (filed in the printers' plans): back up deadender's SKR
Mini E3 V3 running Klipper over USB and compare the prefix with the
user's own `klipper.bin`; the same on bigfoot's EBB36 over CAN; a full
round trip Klipper -> Kiseki -> Klipper on bigfoot with the Klipper host
reconnecting; the SV06 ACE main board over its UART once S4 exists.

## Where older text disagrees

- `docs/katapult-interface.md` "UART": "a device running something other
  than Klipper must request the bootloader its own way", and
  `uartflow.rs`'s "There is no touch on a UART: a board that answers
  neither is refused". Slice 4 changes that for a port asserted to run
  Klipper. A pointer to this proposal is added there; the code text
  changes with the slice.
- The brief's client rule that "an error reply past some address ends the
  backup there" does not match the source: REQUEST_BLOCK has no error
  reply, and a read past the flash hangs Katapult. The client therefore
  never reads past the board file's flash end, and a missing reply ends
  the read.
- `docs/user/05-flashing.md` "Every device in one run": CAN devices first,
  then the rest in config order. Slice 5 puts the CAN-interface board
  last.

## Decisions needed from the user

1. **A backup read that ends early (alone, not inside flash).** (a) Write
   `NAME.partial.bin` + `NAME.partial.backup.kdl` with `stopped-at`;
   restore refuses them. (b) Write nothing. (c) Write under the normal
   names with `stopped-at`. Recommend (a): the bytes read may still be
   useful, and the name keeps flashtool users from writing half an image.
2. **`--out` without `.bin`, or an existing file.** (a) Refuse both, with
   no overwrite flag. (b) Refuse, with `--overwrite`. (c) Append `.bin`
   and overwrite silently. Recommend (a): a backup can be the only copy of
   a board's firmware, and refusing costs the user one rename.
3. **Pages past the restored length.** (a) Leave them as they are.
   (b) Erase every non-blank page up to the window end by sending all-0xFF
   page-start blocks (needs a page-size table per family, and costs up to
   4 s per H723 sector). Recommend (a): the board runs either way, and (b)
   adds a per-chip table for no functional gain.
4. **When flash backs up automatically.** (a) Whenever the board did not
   answer as Kiseki and its first block is not erased, already-waiting
   boards included. (b) Only on the Klipper entry paths (touch, K-925,
   UART S4). (c) Also boards running Kiseki. Recommend (a): a board found
   waiting in Katapult after a manual double reset is the common case of
   moving from stock firmware.
5. **The backup directory next to a config.** (a)
   `<config dir>/<config stem>/backups/` (`configs/machines/bigfoot/backups/`,
   with `.gitignore` `/configs/*/*/backups/`). (b)
   `<config dir>/<config stem>.backups/`. (c) Always
   `$KISEKI_DATA/firmware-backups/<config stem>/`. Recommend (a): it is
   what was asked, and it keeps a printer's backups beside its config.
6. **How a UART board is declared to run Klipper (slice 4).** (a)
   `--runs-klipper` with `--port`, plus `--klipper-baud` defaulting to
   the link's `baud=`. (b) Try the Klipper request on any `--port` that
   answers neither Kiseki nor Katapult, after confirmation. Recommend
   (a): the request resets a board, and on a UART nothing tells Kiseki
   what is on the other end.
7. **The read's end where the board file's flash may exceed the chip's
   (the H750 states 1024 KiB).** (a) Read to the board file's flash end
   everywhere, and document the power-cycle if it hangs. (b) Per board, a
   read end of its own (the H750's 128 KiB). (c) Read the chip's
   flash-size register through REQUEST_BLOCK first. Recommend (a) for S1,
   with the Sovol Zero marked untested: (c) reads outside flash, the
   hazard this avoids, and (b) can follow if a hwtest shows a hang.
8. **Whole-printer restore source.** (a) A directory of `<device>.bin`
   pairs, defaulting to the newest auto-backup per device, listed before
   one confirmation, with devices without a pair skipped. (b) A directory
   is required and must hold a pair for every device. Recommend (a): it
   makes "back to Klipper" one command after flashes that each left an
   auto-backup.
