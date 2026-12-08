---
# ksk-ybkm
title: 'hwtest 331: TMC5160 current configuration verified on a motor'
status: todo
type: task
priority: normal
created_at: 2026-12-08T20:09:07Z
updated_at: 2026-12-08T23:00:00Z
parent: ksk-2l99
blocked_by:
    - ksk-zuok
---

Closes: the TMC5160 current rule (docs/tmc5160.md 'Current').
Equipment: a TMC5160 (Octopus or Manta socket module, or the Sovol Zero's X/Y) driving a motor; clamp meter or bench supply current reading.
Config: the stepper's bus declared and named (`spi-bus "drivers" from="main:<board bus>"`; the driver `bus="drivers"`), else the config is refused.
Do: bring up a printer config with run-current 1.0 and hold-fraction 0.5 on that stepper; kiseki-device driver status <m> (CS_ACTUAL) with the motor enabled at standstill and while moving; read GCONF/CHOPCONF.
Expected: CS_ACTUAL = IRUN 31 while running, IHOLD after TPOWERDOWN; GLOBALSCALER as docs/tmc5160.md computes for the module's sense resistor; the coil current within the datasheet's +-5 % (p. 123) of the requested RMS; the motor turns smoothly in StealthChop and SpreadCycle.
Implementation: ksk-fu66
