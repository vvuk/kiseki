---
# ksk-spdj
title: "hwtest 027: Driver bus: echo, IOIN and VERSION of all four TMC2209s"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 27 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 27" or "#27" mean this bean).

Implementation: blt-7gto

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** motors 0..3 at addresses 0, 2, 1, 3; IOIN 0x21000041/49/45/4d (VERSION 0x21, ENN 1). No BadEcho/BadCrc/NoReply. PASSED (no analyser on the bus; the power-up IFCNT = 1 check not done).

- [ ] **Closes:** blt-7gto ("Hardware check: read back IFCNT/GSTAT").
- **Equipment:** 12/24 V motor supply on (the TMC2209 logic runs from it,
  see test 28). No motor needed. Optional: logic analyser on PC10 (TX4) and
  PC11 (RX4) to confirm the baud rate and back-to-back bytes.
- **Do:**

  ```sh
  for m in 0 1 2 3; do $CLI --serial $DEV driver info $m; $CLI --serial $DEV driver read $m ioin; done
  ```

- **Expected:** `driver info` prints `Tmc2209 at address 0, 2, 1, 3` for
  motors 0..3 (X, Y, Z, E; board file `uart-bus "TMC" address=`). Each
  `ioin` read prints a value whose top byte is `0x21` (VERSION, datasheet
  p. 25), bit 0 (ENN) = 1 while disabled. On the analyser: 115200 baud 8N1,
  the 4-byte request and the 8-byte reply on the same line, the reply
  starting 8 bit times (default SENDDELAY) after the request on the first
  read; after `driver setup` (test 30) 24 bit times. The first `driver
  setup` after power-up runs its SLAVECONF write under the default
  SENDDELAY, which the datasheet says not to use with several drivers on
  one bus (pp. 19, 24): check that it is counted (`driver read 0 ifcnt` =
  1 after a fresh power-up and one `driver write 0 slaveconf 0x200`); if
  not, record it (bean blt-7gto). Record any `BadEcho`,
  `BadCrc` or `NoReply` with the motor number.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
