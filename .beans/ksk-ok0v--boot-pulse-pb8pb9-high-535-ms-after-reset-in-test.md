---
# ksk-ok0v
title: 'Boot pulse: PB8/PB9 high ~535 ms after reset in test-fan images (hw #174b)'
status: todo
type: bug
created_at: 2026-11-30T19:30:25Z
updated_at: 2026-12-02T12:00:00Z
---

Measured 2026-11-30 (hardware test #174): skr-testfans-100hz.elf, on every probe-rs reset PB8 and PB9 high for 534-536 ms, then low; skr.elf (pins never driven) low. Code: the firmware's first statement drives both low (SAFE_LEVELS, safe_outputs_early); nothing drives them high; 535 ms matches Katapult's double-reset wait, during which every pin (heaters and fans too) is hi-Z. Undecided from code whether the level is driven (Katapult start-up pins?) or a hi-Z read.

- [ ] measure #174b (boot-marker image skr-testfans-marker.elf, 10k pull-down on PB8, NRST channel)
- [ ] if driven before the firmware: identify the source (Katapult build options) and document per board
- [ ] if hi-Z: record that power outputs rely on board pull-downs for Katapult's ~0.5 s wait; check SKR heater/fan gate pull-downs (schematic)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 174 (ksk-hon5, todo)
