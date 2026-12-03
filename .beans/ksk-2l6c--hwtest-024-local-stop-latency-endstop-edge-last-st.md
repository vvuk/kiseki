---
# ksk-2l6c
title: "hwtest 024: Local stop latency (endstop edge -> last step)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 24 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 24" or "#24" mean this bean).

Implementation: blt-omot

- [ ] **Closes:** blt-omot ("local stop latency measured").
- **Equipment:** logic analyser on X-STOP (PC0, the connector signal), X STEP
  PB13, X ENABLE PB14; firmware built with `--config-node 'firmware { spare-pins "IO.1" }'`; a wire
  from header IO pin 1 (PD5) to the X-STOP signal pin (the board's 10 k
  pull-up holds it high; PD5 drives it low on the first toggle). No motor.
- **Do:** set PD5 low-active trigger: join motor 0 to group 2, arm X-STOP at
  level low, start the demo stream in the background, and schedule the
  toggle 0.25 s later (the stream lasts about 0.5 s):

  ```sh
  $DEVICE --serial $DEV call kiseki/pin/toggle "{"pin":0,"tick":$(( ($($DEVICE --serial $DEV call kiseki/clock | tr -dc 0-9) + 8000000) % 4294967296 ))}"
  sleep 1.5                                  # PD5 now high: X-STOP reads high
  $DEVICE --serial $DEV call kiseki/group/join '{"group":{"group":2,"seq":0},"motors":1,"keepalive_ticks":0}'
  $DEVICE --serial $DEV call kiseki/trigger/arm     '{"group":{"group":2,"seq":0},"condition":{"Digital":{"input":0,"level":false,"min_ticks":0}},"alive_ticks":0}'
  $DEVICE --serial $DEV stream &
  sleep 0.3
  $DEVICE --serial $DEV call kiseki/pin/toggle "{"pin":0,"tick":$(( ($($DEVICE --serial $DEV call kiseki/clock | tr -dc 0-9) + 1600000) % 4294967296 ))}"
  wait; $DEVICE --serial $DEV call kiseki/group/disarm '{"group":2,"seq":0}'
  ```

  (The first toggle drives PD5 high from its inactive low, so X-STOP is high
  before arming; the second pulls it low during the stream. `stream` then
  fails with a `GroupStopped`-style error: expected.)
- **Observe:** time from the X-STOP falling edge to the last STEP rising
  edge; whether any STEP edge follows the trigger by more than one motion
  tick.
- **Expected:** the trigger is checked in the SysTick interrupt right after
  the motion samples (`Device::poll`: `run_motion` then `run_groups`), so
  the motor stops in the motion tick that first sees the low level: at most
  one more sample (<= one motion tick, 100 us on a G0 burst image, 50 us on the H723, + one burst) after the edge, plus interrupt
  latency. The disarm reply reports `triggered` with a tick within 400
  device ticks after the edge. Record the latency over 10 runs in blt-omot.
