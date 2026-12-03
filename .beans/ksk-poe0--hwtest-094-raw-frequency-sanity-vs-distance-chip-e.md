---
# ksk-poe0
title: "hwtest 094: Raw frequency sanity vs distance; chip error flags"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 94 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 94" or "#94" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** register defaults (dividers, IDRIVE, deglitch).
- **Do:** with X/Y homed and the coil over the bed, read the probe at the
  top of Z and at a few hand-jogged heights down to paper contact.
- **Expected:** no flag other than AHE (FAR) far from the bed, none at
  all at 0 to 5 mm (UR/OR/WD/AE in DATA, ALE/ZC in STATUS); frequency rises
  monotonically towards the bed, a spread of at least 0.3 % over 0 to
  5 mm; f_IN below f_REF / 4 (otherwise raise `fin-divider`). Amplitude
  errors: adjust `drive-current` (IDRIVE) or the coil height.
- **Also (chip error flags, fix round):** log the raw readings (`machine
  "eddy-probe"` prints FAR counts) from the top of Z down to the bed at the
  configured `drive-current`. Expected: STATUS ERR_AHE (FAR) only far
  from the bed (above the calibrated range) and none at 0 to 5 mm; no
  ERR_ALE, UR, OR, WD, ZC anywhere; DATA bit 28 (ERR_AE) never set
  (ERROR_CONFIG 0xE0FC routes no amplitude flag into DATA); the AHE flag
  appears per conversion (cleared by the STATUS read). If AHE persists
  inside 0 to 5 mm, lower `drive-current`.
