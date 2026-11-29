---
# ksk-t9n3
title: 'Motion tick cost with motors moving: four motors do not fit the 20 kHz tick on the G0'
status: in-progress
type: bug
priority: critical
created_at: 2026-11-29T08:06:18Z
updated_at: 2026-11-29T08:06:55Z
---

Bench stream on the SKR Mini (2026-11-29, see ksk-9l68 for the table): one moving motor adds about 80 device ticks per tick (idle 53 -> 134-138 of 400); four motors replaying the test print cost 546 and fault (Late) within three ticks; each segment start costs 1400-1550 in one tick; enqueue handling holds the device lock up to 4517 ticks; entry lateness saturates its counter. The evaluator's per-tick step itself is three 64-bit additions and a shift, so most of the cost is around it.

- [ ] Profile the moving path with the bench image (per-phase and per-motor), find where the 640 cycles per motor per tick go.
- [ ] Segment start: no validation or wide arithmetic in the interrupt (validated at enqueue).
- [ ] Enqueue: validate outside the device lock.
- [ ] Target at 20 kHz on the G0: four motors typical under 50 % of the period, no tick over the period at a segment start.
- [ ] Each change measured on hardware with the bench image before the next.
