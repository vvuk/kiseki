---
# ksk-k1u0
title: EBB36 image with the eddy probe bus no longer fits the Katapult region
status: todo
type: task
priority: normal
created_at: 2026-12-03T01:19:37Z
updated_at: 2026-12-06T01:57:28Z
---

After ksk-i5di (run-time I2C bus mode) the EBB36 image with KISEKI_EDDY_PROBE=I2C.3,I2C.4 measures text 122668 + data 272 = 122940 bytes (main before: 121884), 60 bytes over the 120 KiB Katapult FLASH region; the link fails (AGENTS.md fw block line KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_EDDY_PROBE=I2C.3,I2C.4 cargo build-small). The user said to ignore the EBB36 budget for now (2026-12-02). Likely cost: embassy-stm32's I2C timing computed at run time for two clocks instead of one constant. Options: precompute both timings, trim elsewhere, or drop the probe bus from the EBB36 small image.

- [ ] measure where the 1 KiB went (cargo bloat / nm --size-sort)
- [ ] bring the EBB36 probe image back inside the budget, or decide with the user


## Merged from ksk-01vg
### EBB36 with the eddy probe: under the 85 % flash budget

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


2026-12-05 (ksk-npum: logging off by default at 128 KiB, unserved endpoints compiled out): the EBB36 CAN image with KISEKI_EDDY_PROBE=I2C.3,I2C.4 is 104 192 bytes of flash (vector table + ramtext + text + rodata + data) of the 122 880-byte region, 84.8 %: it links again and fits the common 85 % budget (104 448) by 256 bytes. With logging on (KISEKI_LOG=on, a debug image, not held to the budget) it is 121 700 bytes (99.0 %), 1 180 bytes left in the region. Its exception in SIZE_BUDGET_EXCEPTIONS (100 %) is kept; whether it can go (256 bytes margin) is for the user.
