---
# ksk-ryp0
title: "hwtest 157: EBB36: CAN on the crystal-free fallback clock (ksk-naox)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 157 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 157" or "#157" mean this bean).

Implementation: ksk-naox

- [ ] **Closes:** ksk-naox CAN fallback check (a G0 CAN board whose
  crystal does not start still brings FDCAN up, locked out; and whether
  1 Mbit/s holds at HSI16 accuracy, which is ASSUMED, not read).
- **Equipment:** EBB36 CAN V1.2 on a USB-CAN adapter as `can0` at
  1 Mbit/s (set up as in test 50), `candump can0` in a second terminal;
  VM off, nothing configured.
- **Build:** `cargo build-fw btt-ebb36-v1.2 --board --config-node
  'firmware { watchdog #true }' --features boot-crystal-test`; flash through
  Katapult over CAN as usual.
- **Do:** wait 10 s, then `$DEVICE devices --can can0 --reset`, `$DEVICE --can
  can0 --id <toolhead id> identify`, `$DEVICE --can can0 --id <toolhead id>
  bootloader`; `ip -details -statistics link show can0` before and after.
  Repeat the identify 20 times; if possible once with the board warmed
  (heat gun on the MCU, about 60 C) and once cold.
- **Expected:** the node is discovered and identifies with `fault
  reported: ... BootCheck ...` (first identify) and `locked out until
  reset: ...`; `bootloader` reaches Katapult; LED five flashes then 1 s dark.
  Record the error counters: none or a few error frames = HSI16 holds
  1 Mbit/s on this board; no discovery = it does not (record the
  temperature; bean for a slower fallback bit rate). Either way no reset
  loop (the LED pattern never restarts).
