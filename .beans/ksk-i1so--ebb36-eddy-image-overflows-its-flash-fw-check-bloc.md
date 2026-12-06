---
# ksk-i1so
title: EBB36 eddy image overflows its flash (fw check block red)
status: todo
type: bug
priority: normal
created_at: 2026-12-03T23:50:54Z
updated_at: 2026-12-06T01:57:28Z
---

KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_EDDY_PROBE=I2C.3,I2C.4 cargo build-small (AGENTS.md fw check block) fails to link: .data overflows FLASH by 64 bytes on main 060646fc (watchdog off, the old default) and by 224 bytes with the watchdog on (default since ksk-6yzp, 2026-12-03). ksk-01vg (the earlier size bean) was scrapped. Either shrink the image or drop/replace the check line.


2026-12-05 (ksk-npum): the AGENTS.md fw-block line, now `DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_EDDY_PROBE=I2C.3,I2C.4 cargo build-small` (logging off is the default at 128 KiB), links: 104 192 bytes (84.8 % of the region). Not closed here (no other eddy-image work in ksk-npum).
