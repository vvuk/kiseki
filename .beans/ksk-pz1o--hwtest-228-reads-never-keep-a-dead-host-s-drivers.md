---
# ksk-pz1o
title: "hwtest 228: Reads never keep a dead host's drivers; a session's lifeline does (ksk-ah7s) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 228 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 228" or "#228" mean this bean).

Implementation: ksk-ah7s

- **Energised:** every driver of the SKR (X, Y, Z and E, enabled by
  `kiseki-cli enable` against the daemon), holding, never moved, motor supply on; no
  heater. Needs the user present because drivers are enabled. **Z drops**
  when its driver releases (belted Z, "Z session rule" above), which part
  (a) makes happen on purpose: before `enable`, rest the carriage on the
  bed or on a block (nothing between nozzle and bed that it can hit), and
  keep it resting there for the whole test. As in #224, nothing in this
  test moves X, Y or Z: the carriage stays supported throughout (part (c)
  turns only the extruder gear, filament unloaded).

- [ ] **Closes:** the host liveness table (`docs/protocol.md` "Host
  liveness"): (a) a tool polling reads (clock, position, driver status,
  info) does not keep a dead host's drivers enabled; (b) an idle daemon
  session (formerly an idle `machine` prompt) keeps them enabled indefinitely through its
  lifeline (`kiseki/host/alive` every 100 ms), at the shortest timeout
  too, with NOTHING else sending counting traffic (the config of (b) has
  no heater, fan or LED: their periodic `heater/set` and `fan/set` count
  as host traffic on their own and would keep the board alive whether or
  not the lifeline works, so a config with them proves nothing about it);
  (c) `move ... --poll-driver` longer than the timeout is not cut off.
  Run on the simulator only so far (`crates/kiseki-host/tests/refused_board.rs`
  `a_debug_tool_polling_every_read_does_not_keep_outputs_on`: released at
  5.0 s; `crates/kiseki-machine/tests/liveness.rs`: 10 minutes held at 1 s
  on bare configs, with the longest gap between counting messages measured
  on the device: the send interval is at most 250 ms; the device-side gap
  measured on the simulator was up to 260 ms while Faulted and 296 ms on a
  device outside a homing move, so a 1 s timeout there tolerates one lost
  lifeline, not two).
  Rewritten for the daemon (ksk-s4w3), checked against the code: the
  idle session of (b) is now a `kiseki-printer` daemon after `kiseki-cli
  enable`; its lifeline is the same machine service thread's clock
  samples (`kiseki-machine` `machine.rs` `service_loop`, at most every
  `LIFELINE_MAX_PERIOD`, 250 ms) that kept the `machine` prompt alive, and
  on a bare config the daemon itself sends the board nothing else while
  idle (its state publisher reads the machine's host-side status only,
  `kiseki-printer` `core.rs` `refresh`), so (b) still tests the lifeline
  alone. `kiseki-cli` commands run against the daemon, never against the
  board, so reading `status` during the 4 minutes adds no board traffic.
  The dead host of (a) is the daemon killed with `kill -KILL` (its
  lifeline and its device lock go with it); the read-only polling tool is
  `kiseki-device`, unchanged.
- **Equipment:** the SKR on USB with the image of this change
  (`cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`; the
  schema hash changed, an older image is refused),
  a copy of `configs/printers/ender3-skr-mini-eddy.kdl`, never committed,
  `/tmp/ender3-bare-1s.kdl`, with `host-loss-timeout 1` added to the device
  block (the shortest timeout) and every `temperature-sensor` and `fan`
  node deleted (no heater, fan or LED is then commanded; `kiseki-printer
  --config /tmp/ender3-bare-1s.kdl --board-dir configs/boards check`
  shows "host-loss timeout 1 s" and no fans), a stopwatch; `$DEV` the
  board's `/dev/serial/by-id/...` path; the extruder's **filament fully
  unloaded** for (c) (the gear turns, nothing is pushed).
- **Do** (carriage resting on the bed or a block throughout; no X, Y or Z
  move anywhere in this test):

  ```sh
  # (b) idle session holds at the shortest timeout, bare config
  kiseki-printer --config /tmp/ender3-bare-1s.kdl --board-dir configs/boards &   # terminal 1: the daemon
  kiseki-cli enable      # X, Y, Z and E hold; then wait 4 minutes, sending nothing else
  kiseki-cli status; kiseki-cli log   # at the end: still `ready`/idle, no fault logged
  # (a) kill the daemon, then poll reads only
  kill -KILL <pid of the daemon>      # note the time
  while true; do kiseki-device --serial $DEV clock; kiseki-device --serial $DEV \
    driver status 0; kiseki-device --serial $DEV identify; done
  #   stop the loop after 30 s
  kiseki-device --serial $DEV clear-fault
  # (c) the extruder gear turns for 10 s with driver polling (motor 3 = E,
  # filament unloaded; X, Y and Z do not move)
  kiseki-device --serial $DEV move 3 800 10 --poll-driver 3
  ```

- **Pass:** (b) holding torque on every shaft for the whole 4 minutes
  (and no `HostLost` or other fault while the daemon runs: `kiseki-cli
  status` not faulted, nothing in `kiseki-cli log`; and no `HostLost` at a
  later bring-up after a normal daemon stop: the daemon's shutdown releases
  the drivers and turns the heaters off before it closes the link, so the
  board's timer expires on an idle board and latches nothing
  (`kiseki-printer/tests/shutdown_host_lost.rs`, simulator). (a) the X
  shaft turns freely (and Z settles onto its support) about 1 s after the
  kill (the timeout set in (b)) although the read loop keeps running;
  `clear-fault` reports `HostLost`. (c) the move completes ("motor 3
  moved; N driver status reads ... ok"), no `HostLost`. Fail: torque still
  there 5 s after the kill in (a), or a release during (b) or (c).
  If (b) is run with the unmodified `ender3-skr-mini-eddy.kdl` it does NOT test
  the lifeline (the fans' commands keep the board alive): only the bare
  copy counts.
- **Output to keep:** time of the kill and of the release (stopwatch), the
  loop's output, the `clear-fault` and `move` outputs.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
