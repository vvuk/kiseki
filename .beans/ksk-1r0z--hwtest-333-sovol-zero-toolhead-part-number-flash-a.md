---
# ksk-1r0z
title: 'hwtest 333: Sovol Zero toolhead part number, flash and RAM size: confirm the assumed STM32F103xE'
status: todo
type: task
created_at: 2026-12-08T21:15:15Z
updated_at: 2026-12-08T21:15:15Z
parent: ksk-klkn
---

Closes: the part of ksk-ve3r that was deferred: the exact STM32F103 part and its flash and RAM. The images are built assuming an STM32F103xE (512 KiB flash, 64 KiB RAM; user decision 2026-12-08, built as the STM32F103RE at opt-level 2 with the standard 85 % budget, RAM linked at 0x2000_5000..0x2001_0000 above Katapult's request slot). This test gates every other toolhead test: nothing is flashed before it confirms an xE (an image for 64 KiB of RAM does not run on a 20 KiB part). If the read shows a smaller part, the sizing is revisited (build row, RAM table, profile and budget) before any flashing.

Do NOT flash the F103xE image until this test (hwtest 333) has passed: on a 20 KiB part its stack starts outside the RAM and the core locks up silently, before the watchdog is started, with the outputs undriven. Nothing in the flash step checks the part.

Note: the stock setup's "stm32f103xe" with 64 KiB flash and 20 KiB RAM is Katapult's default name and sizing for every F103 (docs/katapult-interface.md "STM32F103"), not evidence of the part.

Equipment: the toolhead board (out of the printer or on the bench, powered), an SWD probe if its pads are reachable, a magnifier or camera.

Do (bench agent, with the user's OK; the board keeps its stock firmware):
1. Read the marking on the MCU package (part number, package, date code).
2. If SWD is reachable: probe-rs read (no write) of the flash size register F_SIZE at 0x1FFF_F7E0 (RM0008 Rev 21, section 30.1.1, p. 1076) and DBGMCU_IDCODE at 0xE004_2000 (DEV_ID: 0x410 medium density, 0x414 high density; section 31.6.1, p. 1087).
3. Record the facts in configs/boards/sovol-zero-toolhead.board.kdl (mcu, flash-kib; drop the UNVERIFIED note) and, if the part is not an xE, in kiseki_fw_support::chip::ram and kiseki-board's build table.

Expected: an STM32F103xE: F_SIZE 0x0200 (512) and DEV_ID 0x414 (high density). Anything else: stop and revisit the sizing with the user (a C8/CB: 64/128 KiB flash, 20 KiB RAM: the opt-level z / size plan comes back).

Implementation: ksk-ve3r
