---
# ksk-01vg
title: 'EBB36 with the eddy probe: under the 85 % flash budget'
status: scrapped
type: task
priority: normal
created_at: 2026-11-29T07:03:13Z
updated_at: 2026-12-03T07:08:03Z
---

The EBB36 image with the LDC1612 probe bus (KISEKI_EDDY_PROBE=I2C.3,I2C.4) is 107 628 of 122 880 bytes (87.6 %) at the size profile (ksk-184d, 2026-11-28) and runs under a listed budget exception of 90 % (fw/kiseki-fw-stm32/build.rs SIZE_BUDGET_EXCEPTIONS). Goal: 85 %, then about 75 %. Remove the exception when done.

Ideas measured or estimated in ksk-184d:
- [x] Source paths in panic locations: done 2026-11-30 (neopixel fix round) with a rustc wrapper (`fw/rustc-remap.sh`, set in `fw/.cargo/config.toml`) that remaps the tree and the cargo home; the image no longer depends on the checkout path (saved 256 bytes on the EBB36 default image here: most path strings were already shared).
- [ ] Remaining core::fmt (about 1.7 KiB): Display impls referenced by panic messages (usize, BorrowMutError) and from_utf8.
- [ ] The probe costs about 11.6 KiB (embassy async I2C with DMA about 2.3 KiB, probe.rs tasks about 5 KiB).
- [ ] postcard (de)serialisation inlined per message type (varint, flavors: about 8 KiB in all).

Update 2026-11-29 (ksk-t9n3 round 4): 111 932 bytes (91.1 %) after the transmit fix and the tick from SRAM; the exception was raised to 92 % (PROPOSED).

2026-11-29 (ksk-t9n3 review round 4): 112 848 bytes (91.8 %) after the
session-bounded transmit wait (+916 B); exception stays 92 %, 245 bytes
left.

2026-11-30 (neopixel fix round): the EBB36 default image (no probe, no neopixel, `release-small`) is 104 156 of 104 448 bytes under the 85 % budget: 292 bytes (0.24 %) of margin, independent of the checkout path now. The neopixel branch adds nothing to it (it was +36 B before the LED RAM and code were moved out of fw-core's `LinkCore`; now -4 B). `KISEKI_NEOPIXEL=board` on the EBB36 still fails the budget (+4.6 KiB).

2026-11-30 (user decision, DECIDED): the EBB36 small image stays at its 85 % budget for now (292 bytes of headroom; the neopixel code does not fit) and the size is sorted out when the EBB36 work is done. The budget is not changed.


## Reasons for Scrapping
Merged into ksk-k1u0 (stale-bean review 2026-12-02, user approved).
