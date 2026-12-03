---
# ksk-b1jt
title: Status LED stays with the firmware; not exposed to the host
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:23:52Z
updated_at: 2026-12-02T12:00:00Z
---

User decision 2026-11-26: the firmware keeps the status LED and never exposes it to the host as an output pin. Use it for state (alive / host connected / fault patterns - propose patterns). Scheduled pin-toggle tests then use a spare header pin (KISEKI_SPARE_PINS or, once blt-hrs4 lands, a config-named pin); update fw, sim, hardware test queue entries 11/12 and docs.


## Progress (2026-11-27)

- [x] LED never a host pin: pins = KISEKI_SPARE_PINS only (0 by default), fw-support gen.rs + build.rs (status_led! macro); sim from_board gives 0 pins
- [x] Patterns (status.rs, fw/README): slow blink = no host, heartbeat = host connected, fast blink = fault latched, steady = panic, frozen = hang, off = rebooting
- [x] Hardware tests 11/12 rewritten for a spare pin and the patterns; docs updated
- [ ] hardware check: hwtest 11, #12



## Summary of Changes (stale-beans audit 2026-11-30)

Status LED is firmware-only (never a host pin); patterns implemented and documented. Hardware check owed: #11 and #12.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 012 (ksk-qpw4, todo)
