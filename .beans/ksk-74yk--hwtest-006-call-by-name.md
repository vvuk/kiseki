---
# ksk-74yk
title: "hwtest 006: Call by name"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 6 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 6" or "#6" mean this bean).

Implementation: blt-afx2

- [ ] **Closes:** blt-afx2 ("call-by-name work on hardware").
- **Do:** `$DEVICE --serial $DEV call kiseki/clock` and
  `$DEVICE --serial $DEV call kiseki/motion/pos '{"motor":0}'` and
  `$DEVICE --serial $DEV call kiseki/motion/pos '{"motor":4}'`.
- **Expected:** `{"tick":<n>}`; an `Ok` position report for motor 0 with
  `position` 0 and `moving: false`; `{"Err":"NoSuchMotor"}` for motor 4.
