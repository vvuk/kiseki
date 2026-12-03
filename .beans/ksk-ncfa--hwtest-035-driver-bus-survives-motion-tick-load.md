---
# ksk-ncfa
title: "hwtest 035: Driver bus survives motion-tick load"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 35 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 35" or "#35" mean this bean).

Implementation: blt-7gto

- [ ] **Closes:** blt-7gto (UART overrun margin).
- **Why:** the USART interrupt is masked while the motion interrupt holds
  the device lock; one byte at 115200 baud is 87 us, so a motion tick (or a
  USB `handle`) longer than that could overrun the RX register and fail a
  transaction with `Bus`.
- **Equipment:** motor supply on, X motor connected (or none), probe for
  the `motion tick max cost` log line.
- **Do:**

  ```sh
  $DEVICE --serial $DEV driver setup 0 --current 0.6
  $DEVICE --serial $DEV driver setup 1 --current 0.6
  $DEVICE --serial $DEV move 0 6400 10 --poll-driver 1   # 2 turns in 10 s, Y status read back to back
  $DEVICE --serial $DEV move 0 -6400 2 --poll-driver 1   # faster: more steps per tick
  $DEVICE --serial $DEV motor disable 0
  ```

- **Expected:** each `move` prints `motor 0 moved; N driver status reads of
  motor 1 ok, 0 failed` (N in the hundreds: one status = two reads, about
  3 ms each plus USB). `motion tick max cost` stays far below 696 device
  ticks (87 us). Any `Bus` error is an RX overrun: record the move speed and
  tick cost.
