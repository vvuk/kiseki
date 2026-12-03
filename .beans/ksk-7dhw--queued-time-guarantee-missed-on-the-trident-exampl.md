---
# ksk-7dhw
title: Queued-time guarantee missed on the Trident example at 32 microsteps
status: completed
type: bug
priority: normal
created_at: 2026-11-28T07:00:46Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

printers/trident-octopus-ebb36.kdl with belt-a/belt-b at microsteps 32 (Voron's usual setting, 160 usteps/mm) fails kiseki-gcode tests/print.rs heated_print: device 0 (Octopus H723 sim, 16 steps/tick limit) least queued ~0.076 s below min_queue_time 0.1 s. At 16 microsteps it passes. Find whether segment count / wire bandwidth / the step cap in queue.rs makes the streamer fall behind, and fix; then raise the example to 32. Found by ksk-ximf.

## Reviewer's hypothesis (UNVERIFIED, not investigated)

At 32 microsteps the A/B motors need 160 usteps/mm x 300 mm/s = 48k
steps/s each. The H723's worst-case step cap is 16 steps per tick
(docs/decisions.md, ksk-kv0j), so the step cap or planning budget, not a
streamer bug, may be the cause. Note that 32 microsteps is a common
real-world setting (Voron defaults), so this blocks real use at default
Voron settings, not only the example.

## Findings (2026-11-28)

Not the step cap (48k steps/s vs 320k), not the link, not two devices.
The Octopus A/B streams sat at 64/64 outstanding (device queue full) with
segments of about 45 samples plus 1-sample kinks: the test print's
0.19 mm arc moves (4.7 ms each) make 3 segments per move on A/B
(acceleration, deceleration, kink), about 640 segments/s, while the
segment-rate limit planned them with a learned density of 1.24..1.9
(EWMA, weight 0.05, learned at commit but applied up to 2 s earlier at
window entry). Kinks scale with microsteps per mm: 75 / 207 / 460 on
motor A at 8 / 16 / 32 microsteps; the corner velocity step of those
moves is about 0.075 µstep/sample at 16 (below the USB merge tolerance
0.1) and 0.15 at 32. Single-device Ender 3 at 64 microsteps (79 ms) and
the CoreXY example at 32 (80 ms) fail the same way.

Fix (impl): `Inner::link_limit` corner floor: density at least
`CORNER_SEGMENTS` (3) for a motor whose velocity step at the move's
speed exceeds the merge tolerance (at least `KINK_TOLERANCE`). Trident at
32 microsteps: least queued 150 ms on both devices, print time +0.25 %.
Trident example raised to 32 microsteps. Leaves a heuristic (see
handoff); a raised firmware QUEUE_DEPTH (127, the protocol maximum)
would add headroom (not done).

Fix round (review minors): floor raised to `CORNER_SEGMENTS` = 5 (4 =
worst-case shape kink+accel+cruise+decel; 4 missed the guarantee by 14 ms
on the CoreXY example, 5 holds on every example; the planned shape is not
known in `link_limit`). Trident print time 218.66 s -> 220.16 s (+0.7 %).
A miss now prints one `warning:` per device and both `gcode` and `print`
show least queued / below-guarantee lines. `last_dir` cleared by homing.
Tests: Trident print-time bound (227 s), Ender 3 at 64 and CoreXY at 32
microsteps. Open: principled bound (ksk-4h5c), relayed-homing jitter test
(ksk-cbsz). Stays in progress.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 136 (ksk-9bvx, todo)
