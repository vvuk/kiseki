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
- [ ] **Setup:** stop the stock host software so nothing holds the device. Note how the stock firmware enters Katapult (its own request through the CAN bridge) and whether a double reset enters it.
- [ ] **Do:** enter Katapult from the stock firmware. Check what Katapult reports in CONNECT (application start 0x0802_0000, block size, the MCU string) with Kiseki's client (`--flash --print` plan first, then the dry run of the flash step if one exists). Flash the stock image back with Kiseki's Katapult client. Let it boot; check the printer works as before (toolhead reachable over the bridge).
- [ ] **Do (recovery without Katapult):** record whether the board offers another way in if Katapult cannot be entered: BOOT0/DFU (the H750 ROM bootloader), an SWD pad, the H616 driving NRST. Sovol's pin definition shows no SWD header.
- [ ] **Expected:** Kiseki's client writes and verifies the stock image through this Katapult and the stock firmware runs again. Record the MCU string, the block size and the recovery path found. Without a working way back, stop: do not flash a Kiseki image (324).
