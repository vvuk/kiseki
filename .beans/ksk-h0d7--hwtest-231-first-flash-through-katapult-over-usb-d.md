---
# ksk-h0d7
title: "hwtest 231: First flash through Katapult over USB, drivers off (ksk-ymwh) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 231 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 231" or "#231" mean this bean).

Implementation: ksk-ymwh
Open issue: ksk-pkgs (the recorded result failed part of this test).

- **Energised:** only the board's logic (USB); motor supply may be on but
  no driver is enabled and no heater is configured or on. The user is
  present for the whole test. The board resets twice (into Katapult, then
  into the new image): **a held Z drops on reset** (the belted Z of this
  Ender, "Z session rule" above), so before starting rest the carriage on
  the bed or on a block and keep it supported throughout. Before the test:
  no `kiseki-printer` (daemon or one-shot) or `kiseki-device` running,
  every driver off (freshly powered, or the last daemon stopped with
  Ctrl-C/SIGTERM, whose shutdown releases every driver).
  The J-Link stays attached as the way back (test 229's command) but is
  not used.
- [ ] **Closes:** `cargo build-fw ... --flash` with the `katapult` method
  (flash slice 2; run on the simulator and over ptys only:
  `crates/kiseki-flash/src/tests_katapult.rs`, `tests/katapult_pty.rs`) on
  the real SKR with its real Katapult, and with it every interface fact in
  `docs/katapult-interface.md` "What the flash client relies on": the CRC
  (any accepted frame confirms it), CONNECT's layout and MCU string, the
  block size, SEND_BLOCK/REQUEST_BLOCK reply layouts (the read-back
  compares every block), page-wise erase (the old image's tail beyond the
  new image is not wiped: not visible from the tool, see the optional step),
  the USB id Katapult enumerates with, the time it takes to appear on the
  same USB port path, the new image starting after COMPLETE.
- **Equipment:** the SKR on USB in the Ender 3 with Katapult at
  `0x0800_0000` (application at `0x0800_2000`), `configs/printers/ender3-skr-mini-eddy.kdl`,
  a Kiseki image of this schema on the board (else the run uses the
  1200-baud touch and asks about the unknown state: answer only after
  checking the drivers are off).
- **Do:**

  ```sh
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --print   # the plan; touches nothing
  ls -l /dev/serial/by-id/; lsusb                                                   # before
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash           # answer y
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl exec M114   # one-shot: brings the board up once, exit 0
  ```

- **Expected:** `--print` says `method katapult (bootloader katapult, USB
  link)`, the image `from 0x08002000`, the `match ... SAME USB port path`
  line, and touches nothing. The run prints `main: \`<id>\` on ... (USB
  1-...)`, `about to reset main ... into Katapult`, the question, `entering
  Katapult` (or `no reply to the bootloader request ... waiting`),
  `Katapult appeared on USB 1-...: /dev/ttyACM...` within a few seconds
  (record the time and `lsusb`'s id: expected `1d50:6177`), `Katapult on
  ...: MCU \`...\`, application at 0x08002000, block 64 bytes, version
  \`...\`` (record the MCU string and block size exactly: the MCU check is
  a guess until now), then `read-back check before writing: blocks at
  0x08002000 and 0x... read as assumed; the first holds a vector table
  (stack 0x200..., reset 0x0800...)` (record the line: a vector table of
  the old image shows that REQUEST_BLOCK reads the flash, open question 4;
  `neither erased nor a vector table` with an image on the board means it
  reads something else: report it; the flash still proceeds and the
  come-back check decides), `writing N bytes (...)`, `written and read
  back ... (0 resends, 0 NACKs)`, then `flashed main: <elf> build hash
  0x..., came back as <id>`, exit 0, in total about 5 to 15 s (record it).
  The come-back line (the new build hash reported by the board) is what
  proves the write; the read-back is an early diagnostic.
  The one-shot `exec M114` brings the board up (exit 0).
  Failures and what they mean (each message names the assumption that
  failed, `docs/katapult-interface.md` "Assumptions not yet confirmed"):
  - CONNECT refused (MCU string, application start, block size) or the
    read-back check refused (`refused before writing`, REQUEST_BLOCK's
    reply layout): COMPLETE was sent and nothing was written; the board
    should be back on its old image (if not, power-cycle). Record the
    message, change nothing, report.
  - `flash failed at the first block ... SEND_BLOCK ... does not hold`:
    SEND_BLOCK's reply layout is not the assumed one. The first page is
    erased: the board has **no runnable application** and waits in
    Katapult; the bootloader is intact. Rerunning with `--port` fails the
    same way. Recover with the J-Link: test 229's command (drivers off,
    i.e. `cargo build-fw ... --flash --flash-method probe-rs
    --dead-board`), then report the message.
  - Anything else after the first block: the message names the Katapult
    node: rerun with `--port <node>`; if that fails the same way, the
    J-Link as above.
  Optional, user's choice (risky only in that the image is partial until
  flashed again): press Ctrl-C during `writing ...`. Expected: `SIGINT:
  stopping after the current Katapult block`, exit 3, `flash interrupted
  at block K of N ... PARTIAL image ... --port <node>`; then rerun with
  `--port <node>` (the board still waits in Katapult) and expect success.
  Optional, only with the user's consent and by the bench agent (a J-Link
  read halts nothing but touches the target): after the flash, read the
  first and the last block of the application with `probe-rs read` and
  compare them with the image: equal confirms independently of
  REQUEST_BLOCK that the write took (open question 4).

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** not run as written, but the first Katapult flash of the SKR on hardware happened here: `cargo build-fw configs/printers/ender3-eddy-usb-hwtest.kdl --device main --flash`, the old image on another schema. Without a terminal: refused, state unknown, nothing touched (exit 2). With `--accept-unknown-state`: the 1200-baud touch was reported as FAILED (`Broken pipe`, `Nothing was reset`, exit 2) although the board had entered Katapult (1d50:6177 on the same port 7-1.4): bean ksk-pkgs. Then `--port <the Katapult node> --yes`: written, verified, came back as `jv4d97r6md1r` with build hash 792dbebae1725e3b, exit 0, 5.9 s (132312 bytes). Fixed since (ksk-pkgs, fake environment only): the error of a DTR request after the port is open is reported and the flash goes on to the wait for Katapult. Hardware re-check owed: this command against an SKR image on another schema, expecting one run, exit 0.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** the first run reset the SKR into Katapult and then failed: `/dev/ttyACM1: Permission denied` (the node was accessible a moment later: opened before udev had applied the access rule; as ksk-18st on the RP2040). The old image was intact. A second run with `--port /dev/ttyACM1 --yes` wrote and verified the image; the board came back as `jv4d97r6md1r` with build hash `f93ed334fd2d9727`. That run's output showed no result line after the identity warning (not investigated). Drivers off throughout. Not done: the refusals, an interrupted flash.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
