---
# ksk-3uzb
title: "hwtest 171: Timed step output, interval mechanism (ksk-3kkc, user decision 2026-11-29) and segment staging (ksk-afus)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 171 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 171" or "#171" mean this bean).

Implementation: ksk-3kkc, ksk-afus

- [ ] **Closes:** the cost model `step_interval::G0_COST` (65 device
  ticks per step event with four motors active, 18 per further motor in
  the same write, fill 40 per sample, other 190), the advertised limits
  (SKR 1 step/tick, one motor 6), the timing rules on real pins, and the
  segment staging plus bounded catch-up (profile c no longer fails at
  once), `docs/motion.md` "Timed step output", `fw/README.md` "Timed step
  output".
- **Equipment:** SKR Mini E3 V3.0 over USB, VM off; logic analyser
  (>= 24 MHz) on EXP1 PB5/PB8/PB9 for the mirror images.
- **Build:** `fw/target/steptime-b/`: `skr-bench-timed.elf`,
  `skr-bench-timed-mirror.elf`, `skr-bench-burst-mirror.elf`,
  `skr-normal.elf`; host `cargo build --release -p kiseki-device`.
- **Do:** flash `skr-bench-timed.elf`; boot log `max 1 steps/tick`;
  `kiseki-device --serial DEV bench stream --profile all`, save the report;
  then `skr-bench-burst-mirror.elf` and `skr-bench-timed-mirror.elf` with
  the analyser (profile a, one motor at 1000 steps/s; profile b).
- **Expected (estimates):**
  * every profile: steps lost 0, no `InternalError`, no guard trip,
    positions bit-exact; profile c (segment starts on four motors in the
    same tick every 200 ticks) completes at the advertised rate on both
    outputs (staging: one pop per tick; catch-up at most 2 samples).
  * `event interrupt cost`: mean per entry <= run max + 6 (by
    construction); with four motors about 65 device ticks per entry
    (8 us), one motor about 57; record both and set `G0_COST.entry` and
    `.pulse` from them (and from `fill` the `G0_COST.fill`).
  * analyser, one motor at 1000 steps/s (profile a): interval median
    1000.0 us, std <= 1 us, extremes within about +-3 us (entry latency
    plus PRIMASK sections; the handler no longer passes frames); four
    motors (profile b): no overruns from segment starts; tick max below
    the 800-tick period.
  * PB5 toggles exactly every 100 us (one per motion tick entry) in both
    images; the timed image's handler entries no longer bunch with the
    marker.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
