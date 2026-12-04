---
# ksk-3r07
title: "hwtest 232: Katapult flash: refusals and a board already in Katapult (ksk-ymwh) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 232 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 232" or "#232" mean this bean).

Implementation: ksk-ymwh

- **Energised:** as 231 (logic only; the X driver enabled in step 1, so the
  user is present and the carriage supported).
- [ ] **Closes:** on hardware, the refusals before the reset and the
  explicit `--port` path for a waiting Katapult (simulator and ptys only so
  far): an enabled driver refuses with nothing reset; a Katapult reached by
  double reset is written only when `--port` names it.
- **Do:**

  ```sh
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl &   # the daemon, idle
  kiseki-cli enable                                               # X (and every driver) holds
  kill -KILL %1      # no shutdown: X keeps holding until the host-loss timeout (the daemon's lock goes with it)
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash   # expect the refusal
  # power-cycle, then double-press reset within 0.5 s: Katapult waits
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash   # expect: not found, refused
  cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --port /dev/serial/by-path/<katapult node>
  ```

- **Expected:** step 1 `motor 0 is enabled and holding ... Nothing was
  touched`, exit 2, X still holds. Unverified: once no host talks to the
  board its host-loss timer may release the drivers before the flash runs
  (then the flash is not refused for X: check that X still holds right
  before the flash command, and report what happened either way; if X has
  been released and the tool then asks whether to flash, answer "n": the
  refusal is what this step tests, and the step is repeated with X
  enabled right before the command). With Katapult waiting and no `--port`:
  `no Kiseki USB device with id ...`, exit 2, nothing sent. With `--port`
  naming it: `... is a Katapult bootloader on USB 1-... It is written
  with main's image because --port names it. IDENTITY NOT CHECKED: which
  board this is can NOT be checked, only its chip family (STM32G0B1RE) and
  application start, after CONNECT`, then the identity question (answer
  y; with `--yes` added it is not asked: the shared rule, user decision
  2026-12-02), then as 231, exit 0.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
