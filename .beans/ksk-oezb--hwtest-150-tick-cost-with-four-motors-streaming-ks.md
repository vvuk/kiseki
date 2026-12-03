---
# ksk-oezb
title: "hwtest 150: Tick cost with four motors streaming (ksk-2823)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 150 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 150" or "#150" mean this bean).

Implementation: ksk-2823

- [ ] **Closes:** ksk-2823 (cost under motion), feeds #73.
- **Equipment:** as #13 and #73: all four drivers configured (VM on,
  `driver setup` per motor as in the common setup), motors or no motors.
- **Build:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`
  (opt-level 2, the default since 2026-11-28); figures from an `"s"` or
  level-3 build are not comparable.
- **Do:** stream all four motors at their step limit (#73's command) for
  30 s while the host polls (`$DEVICE --serial $DEV identify` in a loop, as
  in #73), so `Device::handle` holds the lock often and SysTick enters
  late.
- **Expected:** no `TickOverrun` (no triple-flash LED, no
  `motion tick over budget` log line, the stream completes); the 10 s log
  line shows `motion tick cost max` (data; #73's pass rule is the
  typical tick <= 350 with no fault, no lost tick and the guard not
  tripped) and `longest Device::handle`:
  record max, typical, max entry lateness, longest `Device::handle` and
  the per-phase profile in ksk-2823. If the guard trips here, the step
  limit or the tick rate must come down.
