---
# ksk-1ddv
title: "hwtest 189: Reversing four-motor series on the two-burst firmware, repeated (ksk-dphk)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 189 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 189" or "#189" mean this bean).

Implementation: ksk-dphk

- [ ] **Closes:** where four motors reversing together now lose ticks
  (the `segment` term of `G0_BURST_COST` and the SKR limit 12, PROPOSED);
  #186's `rev4` series failed intermittently from 8 and at 15 with the old
  buffer.
- **Equipment:** as #188, the sweep image advertising 25.
- **Do:**

  ```sh
  CARGO_TARGET_DIR=target-burstsweep cargo build-fw btt-skr-mini-e3-v3.0 --board --set burst-limit=25 --features bench-stream
  # flash it:
  $CLI --serial $DEV identify      # max_steps_per_tick 25
  $CLI --serial $DEV bench stream --profile s --seconds 10 --series rev4 --repeat 3 | tee rev4.txt
  # firmware log alongside as in #188 (rev4.log)
  ```

- **Pass:** in each of the three series, every N up to 12 a clean pass
  (no lost tick, longest tick under 1600) and the log's most emits per
  tick at most 2 throughout. Record the highest clean pass per repeat and
  the longest tick per N; the model predicts the reversal tick 1000 +
  16 N, up to one chore included (`segment` is a residual of a measured
  tick that held its chore; 13: 1208, over the 1200 budget; a lost tick is
  expected only past two periods, about N = 37 by the model, so passes
  above 12 are likely and do not raise the limit by themselves).
- **Then:** refit `segment` (longest tick of the reversal rows minus the
  model's two-burst tick, over four motors) and set the SKR limit from
  it (decisions row).
- **Output to keep:** `rev4.txt`, `rev4.log`.

  - Result 2026-12-01 (bench, `main` b882eb77, sweep image advertising 25, drivers off):
    PASSED for the entry's criterion, `segment` NOT refitted. Three series of rev4: every N
    from 1 to 25 a clean pass in all three (highest clean pass 25); no lost tick; longest
    tick 685-929 (N=12: 825/787/775; N=25: 929/878/875); log: most emits per tick 1, ticks
    with a motor stepping twice 0 throughout. Because no two-sample tick occurred, the
    reversal-tick term of the model was not measured and the limit 12 cannot be refit from
    this data. Steady 4 (regression): typical 491 at 12, 507 at 14 (#186 464), 594 at 25
    (#186 552), longest 684/716/789, all clean. Details:
    `~/.cache/kiseki-bench-checkpoint/RESULTS-bench188-2026-12-01.md`.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
