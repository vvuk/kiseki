---
# ksk-tc2u
title: "hwtest 042: Host-loss timeout off and other values"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 42 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 42" or "#42" mean this bean).

Implementation: blt-pqc3

- [ ] **Closes:** blt-pqc3 (hardware check: setting).
- **Do:**

  ```sh
  $DEVICE --serial $DEV host-timeout 0.5      # rejected (minimum 1 s)
  $DEVICE --serial $DEV host-timeout 2        # 2 s
  $DEVICE --serial $DEV motor enable 0        # releases ~2 s after exit
  $DEVICE --serial $DEV host-timeout off
  $DEVICE --serial $DEV motor enable 0        # stays energised
  ```

  Leave it for 10 minutes (more than one 537 s wrap of the device tick),
  then `$DEVICE --serial $DEV motor disable 0`. Reset the board (or replug a
  USB-powered one) and run `$DEVICE --serial $DEV host-timeout`.
- **Expected:** 0.5 is refused with the allowed range; with 2 s the
  release comes after about 2 s; with `off` the motor holds for the whole
  10 minutes; after a reset the timeout is 5 s again.
