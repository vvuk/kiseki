---
# ksk-2txv
title: Record confirmed decisions (2026-11-26) in docs/decisions.md
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:06:00Z
updated_at: 2026-11-27T08:06:18Z
---

User confirmed, change status PROPOSED -> DECIDED: hand-assigned 1-byte message keys; host-loss release as built (5 s default, 1 s min, 24 h max, off; disconnect stops motion at once, release at timeout); machine fault policy as built (halt all, Faulted, lose homing, recover; lost link needs restart); no build option to bypass the driver-configured gate; triggered-stop defaults 10 ms keepalive / 50 ms timeout / 250 us clock-uncertainty limit; USB devices by port path accepted. Also record the three change decisions tracked in their own beans (free stepper names + mapping, optional second approach, device identity by chip-derived id with CAN discovery).


## Further confirmations (same day)

Also DECIDED: firmware timing (20 kHz tick, 8 steps/tick) as first implementation with the limit to be raised soon (ksk-puy1); add IWDG watchdog (ksk-898b); 1200-baud Katapult trigger accepted plus a protocol reboot endpoint now (ksk-79bs); halt/faults/triggered stops keep drivers enabled, with host-side release after 10 min Faulted (ksk-5w78); 130 ms enable settle (to check on hardware); relay design accepted with RT priority requested by default (ksk-56x5); PS-ON is a generic output (blt-c07b); raw/header pins as trigger inputs and pull config from board file with printer-config override (blt-hrs4); firmware keeps the status LED (see its bean); stop-group limits accepted (two slots, whole move queued, stopped group blocks streams); TMC2209 bus at 115200 baud with current rounded down; planner base (rest-to-rest trapezoid per move, microstep-centre positioning, 100 ms lead) accepted with lookahead next; G-code subset accepted (G0 = G1 at F, unknown commands are errors). Input index order is an internal detail, not a decision. Decided earlier in this round: free stepper names + mapping (ksk-icy8), optional second homing approach (ksk-wvv1), device identity by chip-derived id with CAN discovery (ksk-v79r).


## Summary of Changes

docs/decisions.md: moved to "DECIDED 2026-11-26" (with "provisional, accepted for now" where the bean says so): hand-assigned 1-byte message keys; host-loss release as built (5 s / 1 s / 24 h / off); machine fault policy; configuration gate without a bypass build option; triggered-stop defaults (10 ms / 50 ms / 250 us); USB devices by port path; firmware timing 20 kHz / 8 steps per tick (provisional); 130 ms enable settle (to be measured); relay design and RT priority by default; stop-group limits (two slots, whole move queued, stopped group blocks streams); TMC2209 115200 baud and current rounded down; planner base and one stream per move (provisional, lookahead next); G-code subset. New rows: free stepper names + role mapping (ksk-icy8), header/raw-pin trigger inputs with pull (blt-hrs4, superseding two rows), optional second approach (in the homing row), faulted release (ksk-5w78), PS-ON generic output (blt-c07b). Left to the agents that own them: device identity / CAN discovery (ksk-v79r), IWDG watchdog (ksk-898b), reboot endpoint / Katapult (ksk-79bs), status LED kept by the firmware.
