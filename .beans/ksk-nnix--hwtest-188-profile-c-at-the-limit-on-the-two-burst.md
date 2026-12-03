---
# ksk-nnix
title: "hwtest 188: Profile c at the limit on the two-burst firmware, repeated (ksk-dphk)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 188 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 188" or "#188" mean this bean).

Implementation: ksk-dphk

- [ ] **Closes:** that a tick with two samples per motor across a reversal
  is at most two bursts on hardware and loses no motion tick at the SKR's
  advertised limit (decisions rows "G0 burst limit at 10 kHz", "Due
  samples against the tick's scheduled time"; `StepBuffer` two banks;
  the SysTick grid of `tick_grid`, which the simulator cannot check: it
  models no entry jitter). On a timed image the same rule moves sample
  hand-over by up to one tick (decisions row); #172-style timed numbers
  were taken with the old rule.
  #186 lost 18 ticks here at 14 with the old buffer.
- **Equipment:** SKR Mini E3 V3.0 on USB, J-Link for resets, drivers held
  off by the bench image (no motor, heater or fan driven). Optional: the
  logic analyser on the step mirror pins.
- **Do** (in `fw/` of the commit under test; `$CLI` as in #186):

  ```sh
  CARGO_TARGET_DIR=target-burst cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  # flash it:
  $CLI --serial $DEV identify      # motion_tick_ticks 800, max_steps_per_tick 12, bench true
  $CLI --serial $DEV bench stream --profile c --seconds 20 --repeat 10 | tee rev-limit.txt
  # in parallel, the firmware log (10 s lines, includes the burst counters):
  probe-rs attach --chip STM32G0B1RE target-burst/thumbv6m-none-eabi/release/kiseki-fw-stm32 | tee rev-limit.log
  #   write 0 to DEMCR and reset after the attach (fw/README.md)
  # optional analyser image: --set step-mirror=PB5,PB8,PB9 ... --features bench-stream,
  #   at a reversal tick at most two step bursts with the DIR edges between them
  ```

- **Pass:** each of the ten runs (each a new start phase): no fault,
  bit-exact, `motion ticks lost` 0, guard not tripped, longest tick under
  1600 (two periods; model of the reversal tick 1192 at 12, which may
  already hold one chore: `segment` came from a measured tick that
  included its chore, so add none), and every 10 s log line `burst ticks: most emits in one tick`
  at most 2. Record per run the longest tick, `over`, the entry lateness
  from own overrun, and the log's count of ticks with a motor stepping
  twice (expected small and the same order across runs: the start phase
  no longer decides it).
- **Output to keep:** `rev-limit.txt`, `rev-limit.log`, the identify output.

  - Result 2026-12-01 (bench, `main` b882eb77, drivers off): PASSED. Profile c at
    12 (10 x 20 s) and at 14 (5 x 20 s, `--set burst-limit=14` image): no fault, bit-exact,
    0 motion ticks lost, guard not tripped, 0 ticks over two periods; longest tick 774-849
    at 12 and 790-841 at 14 (0-2 ticks over one period; #186 at 14: 18 lost, longest 1738,
    2101 over); typical 489-495 at 12, 506-515 at 14 (#186: 466); entry lateness from own
    overrun max 127. The firmware log (24 and 11 windows): most emits in one tick 1, ticks
    with a motor stepping twice 0. So the two-burst catch-up path was never exercised: the
    1192/1224 model ticks are untested. Typical tick is about 40 higher than #186 (not
    explained). Idle (tick-profile): steady max 265 (was 255), boot window 408, second
    window 265 (spike gone). Not done: analyser. Details:
    `~/.cache/kiseki-bench-checkpoint/RESULTS-bench188-2026-12-01.md`.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
