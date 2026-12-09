---
# ksk-pawe
title: 'hwtest 338: Sovol Zero toolhead safe pins at boot and on faults'
status: todo
type: task
priority: normal
created_at: 2026-12-08T21:15:16Z
updated_at: 2026-12-08T21:15:17Z
parent: ksk-klkn
blocked_by:
    - ksk-1y6p
---

Closes: the F1 early safe levels of ksk-ve3r (CRL/CRH writes in chip/f1.rs pin_output before embassy init; BSRR in the panic and fault paths) and the JTAG pin release (AFIO_MAPR.SWJ_CFG = 010 before the safe levels, embassy's Config::swj = SwdOnly; PA15, PB3, PB4 are GPIO, SWD stays usable).

Equipment: the toolhead with a scope or logic analyser on the heater gate, the fan outputs and the extruder driver's enable; the heater disconnected (or a resistor load).

Blocked by: hwtest 334. The board file has the pins since ksk-fxtx (from the user's stock setup): heater PB7, part fan PB0 and hotend fan PA6 (all high = on), extruder enable PA11 (active low), the TMC2209's own line PA12. Until ksk-hyb4 the extruder is built unused (`unused-motors "E"`): its enable is held inactive (high) from boot and PA12 is never driven; check both. The board has no known status LED: step 2's LED check applies only with a status-pin that drives a visible LED.

Do:
1. Power up and reset 10 times while recording: the heater gate and fans never go active, the driver enable stays inactive from the first microseconds after reset until the host enables it.
2. Build with --features panic-test: after the panic the heater, fans and enable are inactive and the status LED is on.
3. Build with --features boot-crystal-test: the device runs locked out, outputs inactive, link up.
4. If the board file puts any output on PA15, PB3 or PB4 (none does as of ksk-fxtx) (JTAG pins at reset, PA15/PB4 internally pulled up): record it from reset: it reaches its inactive level within microseconds of reset (not after init), and follows the host's commands; and an SWD probe still attaches to the running image (probe-rs attach, no reset).

Expected: as described.

Implementation: ksk-ve3r, ksk-fxtx (the pins)
