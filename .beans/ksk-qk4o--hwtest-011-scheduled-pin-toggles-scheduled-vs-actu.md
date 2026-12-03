---
# ksk-qk4o
title: "hwtest 011: Scheduled pin toggles: scheduled vs actual edge times"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 11 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 11" or "#11" mean this bean).

Implementation: blt-8ygf

- [ ] **Closes:** blt-8ygf ("Logic analyser capture").
- **Equipment:** logic analyser on header IO pin 1 (PD5) and GND; firmware
  built with `--config-node 'firmware { spare-pins "IO.1" }'` (pin index 0; `identify` shows
  `pins: 1`). The status LED is not a host pin any more.
- **Do:** start a capture (>= 10 s, >= 24 MS/s), then schedule 8 toggles
  3 s ahead, spaced 80 123 device ticks (10.015 375 ms; deliberately not a
  multiple of the 400-tick motion tick, so the phase walks):

  ```sh
  T=$($DEVICE --serial $DEV call kiseki/clock | tr -dc 0-9)
  for k in 0 1 2 3 4 5 6 7; do
    $DEVICE --serial $DEV call kiseki/pin/toggle \
      "{\"pin\":0,\"tick\":$(( (T + 24000000 + k * 80123) % 4294967296 ))}"
  done
  $DEVICE --serial $DEV clock      # rate/ppm to convert ticks to seconds
  ```

  Each call must print `{"Ok":null}`; `InPast` means the calls took longer
  than 3 s (raise 24000000). A ninth call before they fire gives
  `ScheduleFull` (8 slots).
- **Observe:** the 8 edges; the 7 intervals between them.
- **Expected:** 8 edges, alternating. An edge fires at the first motion tick
  at or after its scheduled tick (toggles run from the 20 kHz motion
  interrupt, not a compare channel), so each edge is 0..one motion tick late (0..100 us on a G0 burst image, 50 us H723) plus
  interrupt latency, and each interval is 10.015 375 ms x (1 + ppm/1e6)
  within about +-55 us. That misses the 25 us placeholder target by design;
  the fix is bean blt-ek1u. Record the 7 intervals in blt-8ygf.
