---
# ksk-2247
title: "hwtest 173: Timed step output at 5 kHz with the hand-shaped handler (ksk-3380, ksk-3kkc)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 173 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 173" or "#173" mean this bean).

Implementation: ksk-3380, ksk-3kkc

Equipment: SKR Mini E3 V3.0 on USB, logic analyser on EXP1 (pins 4, 5,
10, GND), no driven motors. Images in `fw/target/handshape/` (build
commands in `docs/motion.md` / `fw/README.md`; the handoff lists them).
Baseline: #172 and the coordinator's 2026-11-30 table at 10 kHz (lean:
a 79.0/step, c 49.0/step, tick median 657, TickOverrun on c).

- [ ] `skr-bench-timed-lean.elf`, `kiseki-device --serial DEV bench stream
  --profile all`: `motion_tick_ticks` 1600; handler busy per step on
  profile a (expected about 45-50 device ticks, was 79; `G0_COST.entry`
  was estimated at 50; measured 70, see the results below), per entry on c; tick median
  and the overrun count on c at the new limit (2 steps/tick, 10 000
  steps/s per motor): no TickOverrun; fill median per tick; profile b now
  replays the print at the recorded speed (recording at the device's tick
  rate).
- [ ] `skr-bench-timed.elf` (full statistics): the lateness histogram. The
  late-step statistics now run after the falling edge (before: between
  the set write and the reset, which widened the pulse and is what the
  full image's 3.1 us pulse was); expected: most steps within 1-2 us; if
  they are still late by a fixed amount, the 1 us `lead` is shorter than
  the path from the compare to the spin (about 14 device ticks estimated
  for the shaped handler, about 25 before): calibrate `PlayTiming::lead`.
- [ ] `skr-bench-timed-lean-mirror.elf` (lean statistics, mirrors
  PB5/PB8/PB9) on the analyser: STEP pulse width (expected 0.4-2.5 us:
  the motor's advance, and on an entry's last step the next entry's take,
  run during the high time) and interval uniformity on profile a (1000
  us apart, jitter only from interrupt-masked sections). Compare with
  `skr-bench-timed-mirror.elf` (full statistics): same pulse width now.
- [ ] `skr-normal.elf` (burst): unchanged, 20 kHz.
**Results 2026-11-30 (SKR, bench images, drivers held off, no motor driven;
ran on the handshape branch 3c0428e9):**

- [x] Lean timed image (`skr-bench-timed-lean.elf`), 20 s per profile,
  period 1600 device ticks, 0 overruns, bit-exact on every profile:

  | profile | tick min/med/typ-max (max) | handler per entry / per step | fill median (max) |
  |---|---|---|---|
  | a | 149/154/159 (406) | 69.9 / 69.9 | 48 (69) |
  | b | 225/292/349 (782) | 58.0 / 57.4 | 48 (205) |
  | c (4 motors x 2 steps/tick) | 538/543/595 (1233) | 112.8 / 28.2 | 168 (168) |
  | d | 140/146/153 (469) | 67.9 / 67.9 | 48 (107) |

  `G0_COST.entry` set to 70 (isolated step; the estimate of 50 was wrong
  and is replaced); advertised limits now SKR 2 steps/tick = 10 000 steps/s
  per motor, one motor 11. The 200-cycle handler target is not met
  (about 560 cycles isolated; 226 cycles per step when four share an entry).
  Profile b now replays at the same step rate on both devices.
- [x] Analyser (24 MHz, 3 s windows), mirror images:

  | image | profile | within 0.25 us / 1 us of median | extremes us | abs change of interval med / p90 / p99 us | pulse ns min/med/max |
  |---|---|---|---|---|---|
  | timed lean | a | 88.3 % / 90.6 % | -4.42 / +4.46 | 0.04 / 1.54 / 4.71 | 1333/1333/1375 |
  | timed full | a | 75.6 % / 76.1 % | -4.54 / +4.50 | 0.04 / 3.92 / 5.88 | 1417/1458/1458 |
  | burst | a | 89.6 % / 90.3 % | -7.08 / +7.08 | 0.04 / 2.33 / 6.92 | 417/500/542 |
  | timed lean | b m0 | - | - | 3.62 / 11.54 / 109 | 1250/2708/6208 |
  | timed lean | b m1 | - | - | 4.04 / 11.67 / 83 | 1292/2708/6208 |
  | timed full | b m0 | - | - | 2.46 / 10.21 / 107 | 1208/3708/6208 |
  | burst | b m0 | - | - | 45.50 / 52.29 / 98 | 417/500/542 |
  | burst | b m1 | - | - | 45.92 / 52.42 / 100 | 417/500/542 |

- [!] **Open finding.** On a single constant-rate motor (profile a) about
  10 % of step intervals deviate by more than 1 us from the median (up to
  +-4.5 us) in both timed and burst builds (burst +-7 us). Attributed, not
  yet proven, to interrupt-masked sections (Embassy's time queue, the USB
  driver, our own PRIMASK sections such as the fill's `arm_idle`). The
  1 us lead is not the cause (it explains about 0.75 us at most). In the
  four-motor print mix the timed build's interval-to-interval change is
  3.6 us median / 11.5 us p90 against 45.5 / 52.3 us for burst, so the
  timed output is clearly better there. The timed pulse is 1.3-1.5 us
  (needs the motors' STEP minimum, 100 ns on the TMC2209: met).
- [ ] Still owed: `lead` / `lead_kick` calibration (per chip, from the
  compare-to-spin latency plus margin; the full image's lateness histogram
  was not read for this), the masked-section measurement and bounding,
  driven-motor tests, `skr-normal.elf` unchanged check, the EBB36 and H723.
