---
# ksk-xp3e
title: "hwtest 081: Unplugged CAN cable: heater off within the deadline"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 81 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 81" or "#81" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** the CAN link-loss safety argument (`docs/protocol.md`
  "CAN firmware duties").
- **Equipment:** heater replaced by a resistor or measure the HE0 gate
  (PB13) on the analyser; #52 done first.
- **Do:** heat at low duty over CAN (`M104` via the machine), then pull the
  CAN cable (and separately: kill the host process; stop the adapter with
  `ip link set can0 down`; and stop the host process with `kill -STOP`:
  the adapter stays up and keeps acknowledging, so the device sees a live
  bus with no traffic, a different case from no ACK; `kill -CONT`
  afterwards).
- **Expected:** HE0 off within the heater deadline (at most 2 s) in every
  case, and the host-loss fault (default 5 s) releases the driver; the
  device keeps running (no reset); after reconnecting, a new bring-up
  works.
