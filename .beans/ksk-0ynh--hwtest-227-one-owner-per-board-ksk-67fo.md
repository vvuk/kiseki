---
# ksk-0ynh
title: "hwtest 227: One owner per board (ksk-67fo)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 227 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 227" or "#227" mean this bean).

Implementation: ksk-67fo

- **Energised:** nothing: drivers off is enough (no `enable`, no heater);
  the test only checks who may talk to the board.
- [ ] **Closes:** device ownership on a real USB tty (run on the simulator
  over ptys only: `crates/kiseki-printer/tests/ownership.rs`): a second
  program is refused before it sends anything, the lock follows the
  by-id name and `/dev/ttyACM*` alike, and it is gone after `kill -9`;
  the tty's `TIOCEXCL` clears on the owner's last close (a pty held open
  by the simulator never clears it).
- **Equipment:** the SKR on USB with its normal image
  (`cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`),
  `configs/printers/ender3-skr-mini-eddy.kdl`.
- **Do:**

  ```sh
  target/release/kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl &   # idle
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl exec M114        # refused (one-shot, exit 3, owner hint)
  kiseki-device --serial /dev/ttyACM0 identify                                   # refused (other name)
  kiseki-device --serial /dev/serial/by-id/usb-Kiseki_* identify                 # refused
  target/release/kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl --socket /tmp/b.sock --no-listen &
  kiseki-cli --socket /tmp/b.sock status                                      # no-device, owner named
  kiseki-cli reconnect                                               # first daemon: idle again; b still no-device
  kill -KILL <pid of the first daemon>
  kiseki-cli --socket /tmp/b.sock status                                      # idle within ~2 s
  kill -TERM <pid of b>; kiseki-device --serial /dev/ttyACM0 identify            # answers
  ```

  Then, with one daemon owning the board again (`kiseki-printer --config
  ... &`, idle), the identity steps (drivers off throughout):

  ```sh
  # Unplug and replug while owned: the daemon goes no-device, then idle.
  # Between the replug and the daemon's next retry (up to 2 s), by path:
  kiseki-device --serial /dev/ttyACM0 identify      # refused, names the daemon
  # (also if the board came back as ttyACM1: try that name)
  # Absent board, then plug it in while a plain CLI polls the path:
  #   unplug; in a second shell:
  while ! kiseki-device --serial /dev/ttyACM0 identify; do sleep 0.2; done
  #   plug the board in: every attempt is refused (`USB device `<id>` ...
  #   is in use ... kiseki-printer`) until you stop the loop; the daemon
  #   comes up idle and its log shows no session error (identity locks
  #   are taken before node locks, so a refused poll never holds the
  #   node the daemon's retry needs; a poll that lands exactly while the
  #   board enumerates may instead say "changed while it was being
  #   opened": also a refusal, nothing sent).
  # A board reset by its button while a daemon session (with `kiseki-cli console` attached) owns it:
  kill -TERM <daemon>; kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl &   # then: kiseki-cli console
  #   in another shell, after pressing reset: kiseki-device --serial /dev/ttyACM0 identify -> refused (kiseki-printer)
  ```

- **Expected:** each refusal prints `... is in use by another Kiseki
  process (pid N, kiseki-printer); stop that process ...` and the first
  daemon's log shows no session error (both run as the same non-root
  user); `ls $XDG_RUNTIME_DIR/kiseki` lists
  `dev-166-*.lock` and `usb-*.lock`. While the board is unplugged or
  between replug and retry no other Kiseki program reaches it under any name (the
  firmware's link statistics, if read later, show no stray Identify), and
  `dev-166-*` of a node the board no longer has is not locked (`flock -n
  $XDG_RUNTIME_DIR/kiseki/dev-166-0.lock true` succeeds after the board moved to
  `ttyACM1`). In its bootloader (double reset) the board has no Kiseki
  identity: there only the port's node lock applies (not a failure).
  Not testable without hardware: the sysfs record of a real
  CDC-ACM tty at the instant it appears (the unit test reads this
  machine's sysfs for plugged boards; the ownership tests use ptys behind
  a fake by-id directory).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
