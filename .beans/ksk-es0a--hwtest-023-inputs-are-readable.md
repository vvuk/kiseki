---
# ksk-es0a
title: "hwtest 023: Inputs are readable"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 23 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 23" or "#23" mean this bean).

Implementation: blt-omot

- [ ] **Closes:** blt-omot ("inputs on hardware").
- **Equipment:** an endstop switch on X-STOP (or a jumper wire to GND).
- **Do:** for input `I` in 0..5 (0 X-STOP, 1 Y-STOP, 2 Z-STOP, 3 E0-STOP,
  4 PWR-DET, 5 SD-DET), probe its level with an arm that is refused when the
  pin already reads low:

  ```sh
  $DEVICE --serial $DEV call kiseki/trigger/arm     '{"group":{"group":1,"seq":0},"condition":{"Digital":{"input":0,"level":false,"min_ticks":0}},"alive_ticks":0}'
  $DEVICE --serial $DEV call kiseki/group/disarm '{"group":1,"seq":0}'
  ```

  `{"Err":"AlreadyTriggered"}` = the pin reads low; `{"Ok":...}` = high (then
  disarm). Repeat with the switch pressed / released.
- **Expected:** X/Y/Z/E0-STOP read high open and low when shorted to GND
  (10 k pull-ups). Note which level a *pressed* Ender 3 switch gives: that is
  the `level` the host's homing condition must use. PWR-DET floats (board
  has no pull, MCU pull off): any reading is acceptable, record it. SD-DET:
  record the level with and without a card (board file UNVERIFIED).
