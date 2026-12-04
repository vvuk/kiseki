---
# ksk-9xbc
title: "hwtest 050: CAN discovery with real adapters (when CAN firmware exists)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 50 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 50" or "#50" mean this bean).

Implementation: ksk-v79r, blt-1x5e, ksk-11xe

- [ ] **Closes:** ksk-v79r (hardware check, CAN part); needs the CAN
  firmware (blt-1x5e, ksk-11xe).
- **Needs:** two CAN boards (e.g. EBB36) on one bus with a USB-CAN adapter
  or a CAN bridge mainboard, `can0` up at 1 Mbit/s (`ip link set can0 type
  can bitrate 1000000`, firmware built with the default
  `bitrate=` of the `--config-node` link); `kiseki-device` and
  `kiseki-printer` built with CAN in one invocation (`cargo build -p
  kiseki-printer -p kiseki-device --features kiseki-device/socketcan`:
  `kiseki-printer` has no `socketcan` feature of its own and gets SocketCAN
  only through this shared build); `candump can0` in a second terminal.
- **Do:**

  ```sh
  $DEVICE devices --can can0                  # passive: nothing changes
  $DEVICE devices --can can0 --reset          # resets node ids, then lists
  kiseki-printer --config <printer with both by id> &    # the daemon: bring-up; kiseki-cli status
  # with that daemon session running, in another terminal:
  $DEVICE devices --can can0                  # passive, does not disturb it
  $DEVICE devices --can can0 --reset          # must refuse: devices answer busy
  # stop the daemon (Ctrl-C) and at once:
  $DEVICE devices --can can0 --reset          # waits ~5 s (host-loss timeout), then resets
  # power a third board while the session runs, then run devices again;
  # give two boards the same --config-node 'link "usb" id="and"' run devices once more.
  ```
- **Expected:** the passive scan lists every board with id, board hash,
  firmware, `compatible` and node `-` before bring-up, the assigned node
  after it; candump shows only frames on 0x7E0, 0x7D0..0x7DF, 0x700..0x740
  and 0x7E2 (no reset `7E0#01`, nothing on 0x100..0x17F) during a passive
  scan, and no error frames (`ip -details -statistics link show can0`: no
  bus errors, ERROR-ACTIVE). During the running session the passive scan
  leaves it undisturbed (candump: no `7E0#01`), the devices' host-loss
  timeout still runs (no session traffic means they release after 5 s even
  with repeated scans), and `--reset` refuses (busy answers `7E3#8100`);
  right after the session stops it waits, printing progress, until the
  devices time out, then resets;
  bring-up shows `7E0#01`, the search, `7E1` acknowledgements, then traffic
  on 0x100..0x103. The hot-plugged board sends nothing until queried and
  is listed unassigned. Duplicate ids are listed with a warning; bring-up
  of a config naming that id fails. A whole passive scan of two boards
  takes well under 1 s.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
