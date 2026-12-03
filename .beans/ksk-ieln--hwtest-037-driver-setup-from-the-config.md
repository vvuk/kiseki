---
# ksk-ieln
title: "hwtest 037: Driver setup from the config"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
blocked_by:
    - ksk-hbzd
---

Hardware test 37 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 37" or "#37" mean this bean).

Implementation: blt-a9bu

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** `enable` energises X, Y, Z, E together ("a bit of a noticeable clunk" as they energise), all hold; Y at hold current 0.276 A can be pushed by hand (bed mass), X cannot. Driver setup from the config confirmed via `driver setup` read-back (#30). PASSED.

- [ ] **Closes:** blt-a9bu (driver settings from config).
- **Needs:** test 36.
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "enable; sleep 1; disable"
  $CLI --serial $DEV driver status 0     # and 1, 2
  ```

  (Bring-up configures every driver before `enable`; the second command
  runs after the first has exited, so the drivers are still configured.)
- **Expected:** each motor energises with a holding torque that matches
  0.58 A (hard to turn by hand), and goes slack on `disable`. `driver
  status` shows no errors; `driver read 0 GCONF` has `en_SpreadCycle` 0
  (StealthChop, the default). Measured motor current (clamp meter, if
  available) close to the configured `run-current`.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
