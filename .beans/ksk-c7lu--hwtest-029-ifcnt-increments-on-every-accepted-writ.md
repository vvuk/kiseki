---
# ksk-c7lu
title: "hwtest 029: IFCNT increments on every accepted write"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 29 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 29" or "#29" mean this bean).

Implementation: blt-7gto

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** IFCNT 12 -> 13 -> 14 on motor 0, motor 1 unchanged at 12. PASSED.

- [ ] **Closes:** blt-7gto (IFCNT check).
- **Equipment:** motor supply on.
- **Do:**

  ```sh
  $CLI --serial $DEV driver read 0 ifcnt
  $CLI --serial $DEV driver write 0 gconf 0x1c0
  $CLI --serial $DEV driver write 0 gconf 0x1c0
  $CLI --serial $DEV driver read 0 ifcnt
  $CLI --serial $DEV driver read 1 ifcnt
  ```

- **Expected:** each `driver write` prints `IFCNT now N` with N one higher
  than the previous; the final read of motor 0 is the first value + 2
  (mod 256), motor 1's counter is unchanged by motor 0's writes. A write that
  fails with `write of register 0x00 not counted` is a lost datagram: record
  it.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
