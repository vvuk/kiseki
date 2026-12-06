---
# ksk-npum
title: 'Shrink the EBB36 firmware image: compile out unserved endpoints, logging off by default'
status: in-progress
type: feature
priority: normal
created_at: 2026-12-06T01:24:41Z
updated_at: 2026-12-06T01:25:06Z
---

Shrink the EBB36 (128 KiB STM32G0B1CB, CAN) firmware image. Approved
2026-12-05.

Two parts:

- **Part 1** (every board, no wire change, SCHEMA_HASH unchanged): compile
  out endpoints an image cannot serve — the eddy probe config and stream
  endpoints (no probe bus), the sensor configuration endpoint and the
  sensor chore (no sensors), and the pin-toggle schedule (no host pins).
- **Part 2**: defmt logging off by default on boards with flash <= 128
  KiB; back on through `firmware { log }` / `KISEKI_LOG`. The EBB36
  returns to the common 85 % budget.

hwtest beans: ksk-nsy9 (265), ksk-ck9n (266). Idea beans: ksk-awie
(leaner codec), ksk-khi4 (classic-only CAN).

- [ ] Part 1: eddy probe config/stream endpoints gated on `EddyProbes::EDDY_PROBE`
- [ ] Part 1: `Sensors::SENSORS` const; sensor endpoint + chore gated
- [ ] Part 1: pin-toggle schedule gated on zero host pins (`PIN_SLOTS` 0)
- [ ] fw-core tests: no-probe / no-sensor / no-pin HAL answers as decided
- [ ] Part 2: `OptionKey::Log` (KISEKI_LOG), config `firmware { log }`, hash
- [ ] Part 2: DEFMT_LOG default by flash size; build.rs check; tool + direct path byte-identical
- [ ] Part 2: logger/panic/status compiled out as far as defmt allows
- [ ] EBB36 budget back to 85 %; measure probe image
- [ ] Docs (fw/README.md, config.md, user guide, status, decisions)
- [ ] Checks green
