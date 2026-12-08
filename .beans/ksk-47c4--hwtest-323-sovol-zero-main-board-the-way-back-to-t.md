---
# ksk-47c4
title: 'hwtest 323: Sovol Zero main board: the way back to the stock firmware, before any Kiseki image'
status: todo
type: task
created_at: 2026-12-08T19:44:24Z
updated_at: 2026-12-08T19:44:24Z
parent: ksk-uxtd
---

Hardware test 323 (Sovol Zero main board). Implementation: ksk-dobv.

Closes: that the stock firmware can be put back on the main board through its installed Katapult, with Kiseki's own Katapult client, before a Kiseki image is ever flashed. No Kiseki firmware is needed for this test.

- [ ] **Equipment:** the Zero, its H616 host (or another Linux host on the board's USB), the stock main-board firmware image (the user's copy of the Sovol build, the application only, linked for 0x0802_0000), `kiseki-cli`/`cargo build-fw` built for the host.
- [ ] **Setup:** stop the stock host software so nothing holds the device. Note how the stock firmware enters Katapult and whether a double reset enters it.
- [ ] **Do (Katapult's USB identity):** with the board waiting in Katapult, `lsusb` and `lsusb -v -d <id>`: record the VID:PID and the interface class. The user states it enumerates as plain USB serial (CDC-ACM), not a USB-to-CAN bridge; Kiseki's USB Katapult path expects `1d50:6177` CDC-ACM. If it is something else, stop and open a bean.
- [ ] **Do:** check what Katapult reports in CONNECT with Kiseki's client (`--flash --print` plan first, then the dry run of the flash step if one exists): application start 0x0802_0000, block size, and the MCU string. Kiseki's client accepts `stm32h750`, `stm32h743` or `stm32h753` for this board (user decision 2026-12-08: a Katapult built as the H743/H753 die) and refuses any other chip. Flash the stock image back with Kiseki's Katapult client. Let it boot; check the printer works as before (toolhead reachable over the bridge).
- [ ] **Do (recovery independent of the running image):** establish at the bench a way into a bootloader that does not depend on the image on the MCU (none is known for this board as of 2026-12-08; once a Kiseki image runs, the stock firmware's own request is gone, and Kiseki's request reaches Katapult only if its slot is the right one, hwtest 325). Candidates to try, from the stock firmware, in this order:
  1. double reset (two presses of the board's reset, or two NRST pulses, within about half a second) into Katapult: Katapult enumerates;
  2. a BOOT0 / boot button or pad held at power-up or reset into the STM32 ROM DFU: `lsusb` shows `0483:df11`;
  3. SWD pads on the PCB (none on Sovol's pin definition): a probe connects under reset (`probe-rs info`).
  Record the one that works and run it once more to be sure:
  - recovery path (user): ____
  - worked once on (date): ____
- [ ] **Expected:** Kiseki's client writes and verifies the stock image through this Katapult and the stock firmware runs again. Record the VID:PID and class, the MCU string, the block size and the recovery path above. **Gate for 324:** no Kiseki image is flashed until the recovery path above is filled in and has worked once.
