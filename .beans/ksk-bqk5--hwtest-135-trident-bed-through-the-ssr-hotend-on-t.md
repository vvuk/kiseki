---
# ksk-bqk5
title: "hwtest 135: Trident: bed through the SSR, hotend on the EBB36"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ucrl
---

Hardware test 135 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 135" or "#135" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the Manta HE0 -> SSR wiring, the 1 s PWM period on mains, and
  the hotend/thermistor VERIFY items.
- **Equipment:** heaters start DISCONNECTED (queue convention): first check
  the thermistor readings cold, then connect the heaters, with the bed
  pad's thermal fuse fitted and the SSR rated for it.
- **Do:** the daemon `kiseki-printer --config
  configs/printers/trident-manta-ebb36.kdl` running; from a second
  terminal `kiseki-cli temps` (cold readings), then `kiseki-cli gcode
  'M140 S60'`, `kiseki-cli gcode 'M104 S200'`; meter the SSR input; watch
  `kiseki-cli temps`; pull the CAN cable while the hotend heats.
- **Expected:** cold readings near room temperature; SSR input switches about
  once per second; bed reaches 60 °C and holds within ±2 °C; hotend holds
  its target; with CAN pulled the EBB36 shuts its heater off within the
  host-loss timeout (docs/thermal.md); no runaway or sensor fault is
  reported during normal heating (the runaway monitor limits in
  docs/thermal.md are the pass/fail numbers for a deliberately
  unplugged thermistor: heater off and fault).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
