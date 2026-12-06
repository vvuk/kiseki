---
# ksk-ck9n
title: 'hwtest 266: opt-level z on the EBB36: tick cost, thermal slot max, host-loss action, SysTick entry lateness'
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:24:45Z
updated_at: 2026-12-06T01:57:19Z
parent: ksk-r7oy
blocked_by:
    - ksk-3jz7
    - ksk-ex52
---

Hardware test 266.

Implementation: none yet. Nothing of this test is built on the ksk-npum
branch: the EBB36 still builds at opt-level `s`, and `z` exists only as
the by-hand command below. This is a planned measurement (approved with
ksk-npum) whose result decides whether a later change adopts `z`.

Needs first: hwtest 160 (EBB36 at the size profile: boot, CAN link, tick
cost, ksk-3jz7) and 151 (split tick: per-item cost and entry lateness by
site, ksk-ex52), which give the `s` numbers to compare with.

- **Equipment / Setup:** an EBB36 V1.2 with a USB-CAN adapter and a debug
  probe; `status-pin` moved off PA13 so RTT works.
- **Do:** build the EBB36 CAN image at `z` and at `s` (`s` the default;
  `z` by hand from `fw/`: `KISEKI_LOG=on KISEKI_OPT_LEVEL=z
  CARGO_PROFILE_RELEASE_SMALL_OPT_LEVEL=z KISEKI_BOARD=btt-ebb36-v1.2
  cargo build-small`, logging on to read the 10 s statistics lines, and
  the `bench-stream` image the same way for the streaming numbers).
  Measure on each: motion tick cost (typical and max, idle and with four
  motors streaming), the thermal slot maximum (host silent and talking),
  the host-loss action time, and the SysTick entry lateness.
- **Expected:** record both columns. Adopt `z` for 128 KiB boards only if
  every tick stays inside its period with a host connected and the overrun
  guard never trips (on the SKR at `z` a tick exceeded the period with a
  host connected, `fw/README.md` "Optimisation level per board"). Trial
  size (logging off, Part 1 in, `z`): 84 052 bytes against 88 668 at `s`.
