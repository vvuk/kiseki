---
# ksk-99tw
title: 'hwtest 358: Sovol Zero Z line (soldered TMC2209 on PA6) gated from boot (ksk-bg41): enable refused before setup'
status: todo
type: task
created_at: 2026-12-09T18:04:24Z
updated_at: 2026-12-09T18:04:24Z
parent: ksk-uxtd
blocked_by:
    - ksk-ccvm
---

Closes: the claim of ksk-bg41 (driver table slice 3; what scrapped ksk-pukh was for) on the Sovol Zero main board: the Z driver, a soldered TMC2209 on its own line, is in the image's driver table with the board's address 3 and gated from boot, so it cannot be enabled at the driver's default current before it was configured (before slice 3 it was ungated until kiseki/driver/attach). Blocked by hwtest 340 (the Z driver answers and is configured at all).

Equipment: Sovol Zero main board, motor supply on, the Z motor connected; nothing moves (epic ksk-uxtd).

Setup: cargo build-fw sovol-zero-main --board --flash (a new image: SCHEMA_HASH changed in slice 3).

Do: (a) right after reset: kiseki-device driver info 2 (TMC2209 at address 3, configured no); motor enable 2: refused NotConfigured; the Z motor is not energised (turns by hand, or no supply current step). (b) driver setup 2 --current 0.4 --sense-ohm 0.150, then motor enable 2: accepted; motor disable 2. (c) driver unconfigure 2, then motor enable 2: refused NotConfigured again.

Expected: as above. Record: the replies, the motor state after each enable.

Implementation: ksk-bg41
