---
# ksk-qpw4
title: "hwtest 012: Status LED patterns; the LED is not a host pin"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 12 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 12" or "#12" mean this bean).

Implementation: ksk-b1jt

- [ ] **Closes:** ksk-b1jt (user decision "status LED stays with the
  firmware"; PROPOSED patterns, docs/decisions.md and `fw/README.md`).
- **Equipment:** eyes, or a logic analyser on the LED's resistor (PD8) and
  on PD5; image built with `--config-node 'firmware { spare-pins "IO.1" }'`.
- **Do and expected:**
  1. Board powered, port closed: **2 flashes** (100 ms on, 100 ms apart),
     then 1 s dark.
  2. `$DEVICE --serial $DEV host-timeout 30` then, within 30 s, keep the port
     open with traffic (`$DEVICE --serial $DEV clock` in a loop, or a
     running `kiseki-printer` daemon): **slow blink**, 1 s on / 1 s off. With
     the port closed again: back to 2 flashes.
  3. Latch a fault (e.g. test 14's step-burst limit, or enable a motor and
     let the host-loss timeout expire): **fast blink** 100/100 ms until
     `clear-fault`.
  4. `$DEVICE --serial $DEV call kiseki/pin/toggle '{"pin":0,"tick":<3 s ahead>}'`
     toggles PD5 (analyser), the LED pattern is unaffected; `"pin":1` gives
     `{"Err":"NoSuchPin"}`. A default image (no spare pins) reports
     `pins: 0` and `pin_schedule_depth: 0` and answers the toggle with a
     wire error `UnknownKey` (the endpoint is compiled out since ksk-npum).
  5. Panic (`panic-test`, test 22): LED **steady on** for ~0.5 s, then the
     watchdog reset restarts the 2 flashes.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

Patterns changed 2026-12-06 (ksk-cw3q, user request): steps 1, 2 and 5 rewritten; not run. The 3, 4 and 5 flash patterns (hwtests 149, 155, 156) share the flash timing and the 1 s pause.
