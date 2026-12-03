---
# ksk-ssun
title: "hwtest 230: Flash refused while a driver holds; a dead host's driver releases (ksk-nku4) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 230 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 230" or "#230" mean this bean).

Implementation: ksk-nku4

- **Energised:** motor X's driver (enabled and holding, carriage at rest
  mid-travel; X is belted and does not fall). Z and E stay off; no heater
  is configured. The user is present for the whole test: step 4 releases X
  on purpose and resets the board. **A held Z drops on reset**: Z is never
  enabled here, but rest the carriage on the bed or a block anyway and keep
  it supported throughout.
- [ ] **Closes:** the board-state check on hardware: `GetPosition.enabled`
  read through the tool, the refusal before anything is reset, the tool's
  reads not restarting the host-loss timer (X releases at the timeout
  although the tool is run again and again), and `--force-release`
  proceeding after the warning (simulator only:
  `energised_board_refused_then_forced` in `crates/kiseki-flash/tests/pty.rs`,
  `crates/kiseki-flash/tests/dead_host.rs`).
- **Equipment:** as 229, after it passed; a stopwatch.
- **Do:**

  ```sh
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main \
      --flash --flash-method probe-rs --print          # the plan; touches nothing
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine
  #   > enable x ; then kill -KILL the kiseki-cli process from another
  #   terminal (a dead host); start the stopwatch
  # at once, and again every 2 s until 10 s after the kill:
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --flash-method probe-rs
  # then, after a new `machine` session enabled X and quit normally (the
  # session's lifeline ends; X holds until the board's host-loss timeout):
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --flash-method probe-rs --force-release
  ```

- **Expected:** `--print` touches nothing. The repeated runs exit 2 with
  `main: motor 0 is enabled and holding; resetting releases it ... Release
  the drivers first ... this tool's reads do not count ... Nothing was
  touched` and `probe-rs` never runs, until X releases: the X shaft turns
  freely about 5 s after the kill (the default host-loss timeout) although
  the runs continue; afterwards a run proceeds to `probe-rs list` and the
  identity check (answer n at the question). Fail: X still holding 7 s
  after the kill. The `--force-release` run (if X still holds; otherwise
  repeat it within the timeout of a fresh `enable x`) prints `main: motor 0
  is enabled and holding`, the `WARNING: flashing resets main ... Z axis
  DROPS ...` text, the identity line, asks, flashes after y, X releases at
  the reset, and the run ends with `flashed main: ...`.
