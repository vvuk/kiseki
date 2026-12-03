---
# ksk-lb6k
title: Fan linked to motor enable (electronics-bay controller fan)
status: completed
type: task
priority: normal
created_at: 2026-11-28T07:00:46Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-q0p2
---

Voron-style controller fans run while any stepper driver is enabled (plus a delay after release). Fans today are plain (M106 P<n>) or heater-linked (heater + on-above). Add a fan link to driver enable state, host side (device enforcement optional). Found by ksk-ximf: printers/trident-octopus-ebb36.kdl uses a plain fan on Octopus FAN2.

## Summary of Changes

Host-side rule, no wire or firmware change. Config `fan { with-motors { steppers; duty; idle-duty; off-delay } }` (kiseki-config/src/thermal.rs: MotorFan, validation: stepper names, one rule per fan). Machine: Thermal::motor_on per stepper, set by enable / release_all / faulted release / recover; the fan loop of Thermal::process applies duty, off-delay (device time) and idle duty per thermal report; shutdown and drop send the idle duty after the release. Bound fans refuse set_fan/M106 and are skipped by M106 P<n>. Tests crates/kiseki-machine/tests/periph.rs. Docs: thermal.md "Bound fans", config.md, user guide, decisions "Printer peripherals", hardware test #179. Trident example uses it on FAN2 (exhaust is now M106 P1). Device-side enforcement not built (host-loss timeout bounds it).

## Periph review fix round (2026-11-30)

Motor fan: tracks the driver state (seeded from the device at connect, fail-safe on, cleared only by confirmed releases); off-delay restart, recover, faulted-release tests; fans resent every 5 s. See docs/thermal.md and the PROPOSED rows in docs/decisions.md.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 179 (ksk-brox, todo)
