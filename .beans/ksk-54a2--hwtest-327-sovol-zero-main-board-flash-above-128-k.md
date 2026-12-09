---
# ksk-54a2
title: 'hwtest 327: Sovol Zero main board: flash above 128 KiB (an image larger than the datasheet''s flash)'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:44:25Z
updated_at: 2026-12-08T19:44:25Z
parent: ksk-uxtd
blocked_by:
    - ksk-zxbe
---

Hardware test 327 (Sovol Zero main board). Implementation: ksk-dobv. Blocked by hwtest 325.

Closes: the user decision of 2026-12-08 that this H750 has 1 MiB of flash (flash bank 1 of the H743 die; DS12556 gives 128 KiB): Katapult writes, verifies and starts an image that reaches past 0x0804_0000 (128 KiB after the 128 KiB offset; anything from 0x0802_0000 on is already past the datasheet's flash), and the image runs from there. Since ksk-on50 the normal image ends past 0x0804_0000 too, so hwtest 324's first boot writes this region first; this test still checks it on its own.

- [ ] **Firmware:** an image larger than 131 072 bytes from the same board, e.g. `cargo build-fw sovol-zero-main --board --features bench-stream` (137 784 bytes when this test was written, 2026-12-08; a bench image drives no ENABLE, heater or PWM pin), or the normal image with `--features tick-profile`. Check its size first (`arm-none-eabi-size`: text + rodata + data above 131 072).
- [ ] **Do:** flash it through Katapult with Kiseki's client (verify on). Boot it; identify (its build hash, `-bench` version suffix for a bench image); request Katapult again and flash the normal image back.
- [ ] **Expected:** write and verify pass, the image runs and answers. If the write fails past some address, record the address: the flash is smaller than assumed and the decision must be revisited (the board file's `flash-kib`).
