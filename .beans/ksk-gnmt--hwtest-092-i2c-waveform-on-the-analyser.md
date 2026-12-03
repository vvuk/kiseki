---
# ksk-gnmt
title: "hwtest 092: I2C waveform on the analyser"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 92 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 92" or "#92" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

(Boards with external pull-ups at 400 kHz. The user's Ender 3 runs 195
instead.)

- [ ] **Closes:** 400 kHz timing and the pull-ups (`fw/README.md` wiring).
- **Do:** logic analyser (and a scope for edges) on SCL/SDA during
  configuration and sampling.
- **Expected:** SCL 400 kHz or a little below; rise time (30 to 70 %) at
  most 300 ns (fast mode); if slower, add 2.2 kOhm pull-ups to 3.3 V
  (VERIFY which pull-ups the SKR's PB8/PB9 and the coil board have);
  register reads as START, 0x54, reg, Sr, 0x55, 2 bytes, STOP; no early
  STOP; reset write 0x1C 0x80 0x00 after the two id reads.
