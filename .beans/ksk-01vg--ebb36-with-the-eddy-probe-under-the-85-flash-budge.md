---
# ksk-01vg
title: 'EBB36 with the eddy probe: under the 85 % flash budget'
status: todo
type: task
priority: normal
created_at: 2026-11-29T07:03:13Z
updated_at: 2026-11-29T07:03:13Z
---

The EBB36 image with the LDC1612 probe bus (KISEKI_PROBE=I2C.3,I2C.4) is 107 628 of 122 880 bytes (87.6 %) at the size profile (ksk-184d, 2026-11-28) and runs under a listed budget exception of 90 % (fw/kiseki-fw-stm32/build.rs SIZE_BUDGET_EXCEPTIONS). Goal: 85 %, then about 75 %. Remove the exception when done.

Ideas measured or estimated in ksk-184d:
- [ ] Source paths in panic locations: about 3 KiB of rodata, mostly cargo registry paths; --remap-path-prefix needs an absolute prefix (no portable config), trim-paths is unstable.
- [ ] Remaining core::fmt (about 1.7 KiB): Display impls referenced by panic messages (usize, BorrowMutError) and from_utf8.
- [ ] The probe costs about 11.6 KiB (embassy async I2C with DMA about 2.3 KiB, probe.rs tasks about 5 KiB).
- [ ] postcard (de)serialisation inlined per message type (varint, flavors: about 8 KiB in all).

Update 2026-11-29 (ksk-t9n3 round 4): 111 932 bytes (91.1 %) after the transmit fix and the tick from SRAM; the exception was raised to 92 % (PROPOSED).

2026-11-29 (ksk-t9n3 review round 4): 112 848 bytes (91.8 %) after the
session-bounded transmit wait (+916 B); exception stays 92 %, 245 bytes
left.
