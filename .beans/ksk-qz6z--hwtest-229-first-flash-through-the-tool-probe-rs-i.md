---
# ksk-qz6z
title: "hwtest 229: First flash through the tool: probe-rs, identity check, drivers off (ksk-nku4) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 229 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 229" or "#229" mean this bean).

Implementation: ksk-nku4

- **Energised:** only the board's logic (USB) and, during the write, the
  probe; motor supply may be on but no driver is enabled and no heater is
  configured. The user is present for the whole test. The board resets
  during the test: **a held Z drops on reset** (the belted Z of this Ender,
  "Z session rule" above), so before starting rest the carriage on the bed
  or on a block and keep it supported throughout. Before the test: no
  `kiseki-printer` (daemon or one-shot) or `kiseki-device` running, every
  driver off (the board freshly powered, or the last daemon stopped with
  Ctrl-C/SIGTERM, whose shutdown releases every driver).
- [ ] **Closes:** `cargo build-fw ... --flash` (flash slice 1) on a real
  board and a real J-Link (run on the simulator over ptys with a fake
  `probe-rs` only: `crates/kiseki-flash/tests/pty.rs`): `probe-rs list`
  output parsed for the attached J-Link (probe-rs 0.31), the UID read
  through the probe (`probe-rs read ... b32 0x1fff7590 3`: does probe-rs
  read the G0B1's system memory, and does the core keep running through
  it) equal to the UID the board reports, the probe named in full on every
  call, `download --verify` keeps Katapult at `0x0800_0000`, `reset` starts
  the new image, the board re-enumerates under its id on the same USB path
  within 10 s and reports the build hash just built.
- **Equipment:** the SKR on USB in the Ender 3, the J-Link on its SWD
  header (the only probe attached), `configs/printers/ender3-skr-mini-eddy.kdl`,
  the image of this change on the board already (the schema changed: an
  older image is "another schema", whose identity cannot be checked; flash
  it once by hand per `fw/README.md`, or accept the IDENTITY NOT CHECKED
  question in step 2 and repeat step 2). Since ksk-z91r (2026-12-02)
  `uid_hash` is fasthash64 of the UID (schema semantic revision 1): an
  image from before that is "another schema" in the same way.
- **Do:**

  ```sh
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main \
      --flash --flash-method probe-rs --print          # the plan; touches nothing
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main \
      --flash --flash-method probe-rs                  # answer y to "Flash main through probe ...?"
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl exec M114   # one-shot: brings the board up once, exit 0
  # Then once more with no probe attached (unplug the J-Link):
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --flash-method probe-rs
  ```

- **Expected:** `--print` shows the plan with the `probe-rs read ... b32
  0x1fff7590 3` identity line and exits without touching anything (no
  `probe-rs` process runs). The flash run prints `main: \`<id>\` on
  /dev/serial/by-id/... (USB 1-...), build hash 0x...`, `running: probe-rs
  read --chip STM32G0B1RE --probe 1366:0101:<serial> --non-interactive b32
  0x1fff7590 3`, `about to write and reset through debug probe
  1366:0101:<serial> (...), chip STM32G0B1RE`, `board checked: main ...`,
  `identity: the chip behind the probe has the unique ID main reported`,
  the question, the two `running: probe-rs ...` lines (each with `--probe
  1366:0101:<serial> --non-interactive`) with probe-rs's own progress, then
  `flashed main: <elf> build hash 0x..., came back as <id>` (exit 0);
  the one-shot `exec M114` brings the board up (build hash accepted, exit 0). If the read
  is refused by probe-rs (its help says it reads RAM only), the run says
  `IDENTITY NOT CHECKED (`probe-rs read` of the UID failed ...)` and asks:
  record that and answer n (then the identity check needs another read
  method: bean). With the J-Link unplugged: `no debug probe found
  (`probe-rs list`) ... Nothing was touched`, exit 2, the board still
  answers. Record the run's duration, probe-rs's `list` line and the
  `read` output in ksk-nku4. Not testable without hardware: the real
  `probe-rs list` format, `read` of the UID and whether it halts the core,
  `--verify` against the G0B1, how long re-enumeration takes after
  `probe-rs reset`.
  Optional, and only if the user wants it (risky: it may leave the board
  with a partial image until it is flashed again; never a routine test):
  press Ctrl-C once during `probe-rs download`. Expected: `SIGINT:
  interrupt held until probe-rs download ends`, the write finishes, then
  `flash interrupted ... NOT reset`, exit 1; then run the flash again and
  expect a normal success. Pressing Ctrl-C twice cuts the write (partial
  image); recovery is the same rerun. The interrupt handling itself is
  tested on ptys with a fake probe-rs (`crates/kiseki-flash/tests/pty.rs`).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
