---
# ksk-7ig9
title: "hwtest 013: STEP/DIR/ENABLE signals without a motor"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 13 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 13" or "#13" mean this bean).

Implementation: blt-2twi, blt-dram

- [ ] **Closes:** blt-2twi ("Step timing captured on logic analyser"),
  blt-dram (tick cost under motion).
- **Equipment:** logic analyser (>= 24 MS/s) on X STEP PB13, X DIR PB12,
  X ENABLE PB14 (probe the 100 R resistor-network pads on the MCU side, or the
  TMC2209 pins), GND. USB power only; no motor, no 12/24 V.
- **Do:** 12/24 V on (needed for `driver setup`, see common setup; still no
  motor). `$DEVICE --serial $DEV driver setup 0 --current 0.6`, start a
  capture (>= 5 s), then `$DEVICE --serial $DEV stream` (streams 200 segments
  on motor 0 = X and checks the position bit-exactly), then
  `$DEVICE --serial $DEV motor disable 0`.
- **Observe:** pulse widths, DIR-to-STEP setup, ENABLE level over time, total
  pulse count; with the probe, the `motion tick max cost` log line during the
  stream.
- **Expected:**
  - `stream` prints `streamed 201 segments, N checks, final position P (bit-exact)`.
  - ENABLE (active low) goes low when `stream` enables motor 0
    (`kiseki/motor/enable`, protocol 7), about 130 ms (`ENABLE_SETTLE`)
    before the first STEP, and **stays low** after the stream ends (explicit
    enable; release it with `$DEVICE --serial $DEV motor disable 0`, then it
    goes high).
  - Rising STEP edges = whole-step change of the position (P / 2^55 rounded
    towards the start, about 3 750 for this demo).
  - STEP high >= 250 ns and low >= 250 ns (expect about 0.5 and 0.6 us
    with the parallel step slots, #69); no more than 25 pulses per 50 us
    motion tick; DIR set >= 250 ns before the first
    STEP edge after a change (this demo only moves forward, so DIR changes
    once at most).
  - Tick cost during the stream: unmeasured (the old estimate 80..200
    ticks was wrong: the idle tick alone measured 443 max before ksk-2823);
    must stay below 400.
