---
# ksk-x0ra
title: "hwtest 183: Motion tick with continuous neopixel frames (ksk-qlgv part 2)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 183 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 183" or "#183" mean this bean).

Implementation: ksk-qlgv

DMA bus contention bound: a tick overlapping a frame should run at most
about 10 % longer (`docs/thermal.md` "Addressable LEDs"). Bench image
with the test chain, drivers held off as for #163:

```sh
CARGO_TARGET_DIR=target-bench cargo build-fw btt-skr-mini-e3-v3.0 --board --set test-neopixel=PB9:TIM17_CH1 --features bench-stream
kiseki-device --serial /dev/serial/by-id/<skr> bench stream --profile all --seconds 20
kiseki-device --serial /dev/serial/by-id/<skr> bench stream --profile all --seconds 20 --leds 5
```

- [ ] Both runs complete; record the tick statistics (mean, max, overruns) of each profile with and without `--leds 5` (a whole 256-byte frame, 2.56 ms on the wire, every 5 ms: the line is busy about half the time).
- [ ] Max tick time with LEDs within about 10 % of the run without; no overrun that the run without has not.
- [ ] Analyser on PB9 during the `--leds` run: frames whole, gaps at least 500 µs.
