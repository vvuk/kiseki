---
# ksk-f1hy
title: "hwtest 073: Burst step limit on the SKR: sweep, refit, CPU headroom"
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 73 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 73" or "#73" mean this bean).

Implementation: ksk-afus

**RUN 2026-11-30 at 20 kHz (bench agent; SKR Mini E3 V3.0, main
bb278356, drivers held off; raw data outside the repo in the bench
checkpoint `bench73/`).** Images: plain bench (A), sweep bench with
`--set burst-limit=25` (B), `tick-profile` (P). Every FAIL below was a
guard trip (`System/TickOverrun`, Shutdown); a trip ended the sweep, so
series 2-5 ran with a scratch copy of the CLI that ran one series each
(the per-series selector `--series` now exists), after a reset each; the
built-in retry never ran, so each failing count ran once.

| motors (steady, every tick) | highest clean pass | steps/s per motor | first failure | typ-max at the last pass (of 400) |
|---|---|---|---|---|
| 1 | 14 | 280 000 | 15 (guard, detail 351) | 344 |
| 2 | 7 | 140 000 | 8 (typ 339) | 327 |
| 3 | 2 | 40 000 | 3 (typ 330) | 333 |
| 4 | none | - | 1 (guard, last tick 367) | - |
| 4 reversing | none | - | 1 (guard, last tick 363) | - |

Image A `--profile all`: a, b (print mix, 4 motors, typical 289), d pass
bit-exact; c at 4 x 25 latched `Late` (detail 996). **Refit** (device
ticks): `slot` 8.0 (slope over N: one motor 8.08, two 7.71-8.04),
`motor + plan` 41.9 (slope over k), `other + emit` 190.1 (intercept);
with `plan` 9 kept and profile a's 143: `other` 110, `motor` 33, `emit`
80; `run` not separable, `dir` not measured. These are now the MEASURED
terms of `step::G0_BURST_COST`. **Idle tick (image P, nothing
streaming):** steady state max 255-257 of 400 in every 10 s window after
the first, from the thermal chore (186; fast path 59); the first 10 s
window after a reset peaks at 393-400 once (both boots), from the M-core
intake phase (`m-intake` 250-251 against 18 later; fast path 289-292,
host watch 118); not explained (bean ksk-t4b7). Not done: the reversing
and steady 4-motor series above N = 1, any retry, `dir`, the 30 s
thread-mode headroom loop, the catch-up capture. **Consequence:** the
user decided (2026-11-30) to run the G0 burst motion tick at 10 kHz;
the confirmation at 10 kHz is #186.

- [x] **Closes (run at 20 kHz, superseded by #186):** the OPEN burst G0 limit (decisions "Burst G0 limit: OPEN
  pending hardware test #73", ksk-afus). The advertised limit is 25 on
  every G0 board, KNOWN TOO HIGH for several motors stepping together (four
  at 25 latch `System/Late`, #164); the real limit is to be set from this
  test. `step::G0_BURST_COST` (labels and sources in `docs/motion.md`
  "Burst cost model") is an UNVALIDATED model whose terms are FITTED or
  ESTIMATED; this sweep measures them. **No bench run has ever stepped two
  or more motors in every tick** (profiles a, b, d step on a minority of
  ticks; profile c at 4 x 25 faulted at once), so every multi-motor
  prediction below is untested.
- **Equipment:** SKR Mini E3 V3.0 on USB, drivers held off by the bench
  image (no motor driven, no VM needed). Bench images only.
- **Pass (each sweep run, `bench stream` prints the verdict):** what the
  firmware itself treats as a failure: no fault (`Late` is three
  overrunning ticks in a row), final positions bit-exact, `motion ticks
  lost` 0, overrun guard not tripped, and the typical tick (highest
  running mean of the samples) <= 350 (7/8 of 400). The longest tick and
  the count of ticks over the period are DATA, not a failure: single long
  ticks (segment starts, the thermal chore at up to 194, USB) are expected
  and tolerated by the firmware.
- **Do** (in `fw/` of the commit under test; `$CLI` =
  `target/release/kiseki-cli` of the same commit,
  `cargo build --release -p kiseki-cli`, run from the repo root because
  profiles b and d read `configs/printers/...`):

  ```sh
  # (1) plain bench image (the build's own limit 25; normal build hash)
  CARGO_TARGET_DIR=target-burst cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  # (2) sweep bench image advertising 25 (own build hash: no printer config brings it up)
  CARGO_TARGET_DIR=target-burstsweep cargo build-fw btt-skr-mini-e3-v3.0 --board --set burst-limit=25 --features bench-stream
  # flash (2) first; this is the sweep:
  $CLI --serial $DEV identify                           # max_steps_per_tick 25, bench true
  $CLI --serial $DEV bench stream --profile s --seconds 10 | tee sweep.txt
  # while the sweep streams its last passing series (or profile c --steps <PASS>), in a second shell for 30 s:
  #   for i in $(seq 300); do $CLI --serial $DEV identify >/dev/null || echo FAIL; done
  #   (thread-mode headroom: every request answered, no FAIL; then the stream's verdict as above)
  # flash (1), the regression runs (profile c at 25 is expected to end in Late until the limit is set):
  $CLI --serial $DEV bench stream --profile all --seconds 20
  ```

  The sweep runs five series, each from 1 (or `--from N`) up to 25: steady
  stepping (exactly N steps every tick, one direction, a segment start
  every second) on 1, 2, 3 and 4 motors, then profile c (4 motors reversing
  together every 400 ticks). A failed count is run again once; a second
  failure ends its series only once two step counts have run (a slope
  needs two), the fault is cleared. A tripped guard (`TickOverrun`,
  Shutdown) ends the sweep: power-cycle the board (or reset it with the
  probe) and rerun with `--from` past the failed count only if a later
  series still matters. The end of the output: a table (`sweep table ...`,
  one row per run: kind, motors, N, PASS / FAIL / PASS-RETRY / FAIL-RETRY,
  typical highest and median, fast-path typical, longest tick, ticks over
  the period, longest entry lateness) and one `sweep result:` line per
  series: `highest clean pass N` (every run at N and below passed first
  time) and, separately, `passed on retry only (failed first,
  intermittent): ...`. A count that failed once and passed on retry is NOT
  a clean pass: report both numbers.
- **Predictions of the model** (an unvalidated estimate; wording is a
  prediction, not an acceptance figure; device ticks, single tick, budget
  350): steady 1 motor passes up to 6 (344), fails at 7 (357); steady 2
  motors passes at 1 (341) and fails at 2 (387); steady 3 motors at 1: 400,
  fail; steady 4 motors at 1: 459, fail (over the 400-tick period); the
  reversing 4-motor series like steady 4. The model leans pessimistic (the
  fitted `motor` already holds part of `emit`, margin on top: four motors at
  one step without both about 424), so a pass where it predicts a fail
  means it is too high, not that the board is safe at 25.
- **What the sweep must show to settle the model:** (a) **steady 4 motors
  at N = 1** (and steady 3 at N = 1, 2): a PASS means the model is
  pessimistic and a limit above 1 may exist (the series gives it); a FAIL
  means the SKR cannot step four motors in every tick at any per-motor
  limit, and the limit is no protection (remedies below). (b) At least two
  step counts per series, so each slope can be refit: `slot` from the N
  slope, `motor + plan` from the k slope over 1, 2, 3, 4, `other + emit`
  from the intercept. (c) The steady 1-motor series' first failing N,
  against the predicted 7. (d) Whether the typical tick of the steady
  series rises linearly in N (the model is linear in `n * slot`).
- **Refit** (device ticks; `T(k, N)` = `typ-max` of the steady row with k
  motors at N; every N run, passing or failing: a failed run still reports
  its tick figures):
  1. `slot` = slope of `T(k, N)` over N (least squares over the N of each
     k; they should agree across k).
  2. `motor + plan` = slope of `T(k, N) - N * slot` over k (k = 1, 2, 3, 4).
  3. `other + emit` = intercept of the same (k -> 0). Split with profile a
     of image (1) (one motor, an `emit` on 5 % of ticks): `other + motor`
     = profile a's highest typical (140 on 2026-11-30); keep `plan` 9
     unless the table says otherwise, so `motor` = (2.) - 9 and `emit` =
     (3.) - `other`.
  4. `dir`: `tick-max` of the reversing row minus `tick-max` of the
     steady 4-motor row at the same N (an upper bound: it also holds the
     reversal's segment starts).
  5. `run` stays ESTIMATE (all motors of a sweep run have the same
     count); catch-up stays modelled (the bench image cannot force a
     catch-up tick, bean ksk-e9cn; see "Catch-up burst" below).
  6. Enter the values in `G0_BURST_COST` with labels FITTED (slot,
     motor + plan, other + emit, dir), set `margin_pct` for what is still
     estimated, and compare `G0_BURST_COST.limit(4)` and `.limit(1)` with
     the highest clean pass of the reversing 4-motor and steady 1-motor
     series. The advertised limit is then a user-visible choice (PROPOSED,
     decisions row): the highest clean pass per motor count, or a remedy
     below.
- **If steady 4 motors fails at N = 1** the SKR cannot stream four motors
  that step every tick, whatever the per-motor limit; candidate remedies,
  none chosen: a lower burst tick rate on the G0; a cheaper `emit` (bean
  ksk-l9ro); a total per-tick step budget over the motors (needs a wire
  change, bean ksk-ga4u); keep a per-motor limit and accept the `Late`
  fault for sustained four-motor stepping.
- **Output to keep:** the whole of `sweep.txt` (every run's report, the
  verdict lines, the table, the result lines), the two `identify`
  outputs, any `fault:` line, and the exact image paths and
  the `burst-limit` used.
- **Earlier text of this test** (before ksk-afus): pass was "worst-case
  motion-interrupt time at 4 motors x 25 <= 40 us", which the bench of
  2026-11-30 showed cannot hold (#164); the headroom part is the second
  shell above.

### 73, catch-up burst (merged samples of a late tick; `step::StepBuffer`)

- [ ] **Closes:** the `impl` row "Burst `step` merges ..." (decisions): in
  a catch-up tick (an entry a whole period late or more) a motor's two
  samples in the same direction leave as ONE burst; not on hardware.
- **Equipment:** logic analyser on X STEP PB13, X DIR PB12 (and another
  motor's STEP/DIR), >= 24 MS/s. The sweep bench image (2) of #73.
- **Do:** a catch-up tick cannot be provoked deterministically on a bench
  image (no stall hook; bean ksk-e9cn). It occurs when one tick runs a
  whole period over: with the analyser armed on the first STEP edge, run
  `$CLI --serial $DEV bench stream --profile c --steps 25 --seconds 2`
  on image (2) (four motors at 25: the stream ends in `Late` after three
  overrunning ticks; a fault `detail` above 800 device ticks means a tick
  ran a whole period over, so the next one was a catch-up tick). Repeat
  until a capture holds one (it is chance); a run without one shows
  nothing and is not a result.
- **Expected:** in the late tick's burst each motor's pulse count equals
  the sum of its two samples (up to 50 at 25 per sample), in one run of
  slots after one DIR setup, not two bursts separated by a DIR/`emit`
  setup; every motor's total over the capture equals the stream's step
  count; STEP high and low times as in #69. A reversal between a motor's
  two samples shows two bursts (DIR change between them) as before.

## Reasons for Scrapping

Run at 20 kHz; superseded by hwtest 186 after the move to the 10 kHz burst tick (user decision 2026-11-30).
