---
# ksk-zqxa
title: "hwtest 075: EBB36: flash over ROM DFU, boot on USB-C"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 75 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 75" or "#75" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** the flashing instructions in `fw/README.md`; board facts
  (crystal 8 MHz, LED on PA13).
- **Do:** heater and fans disconnected. Enter ROM DFU (BOOT held while
  plugging USB-C), flash the `--config-node 'link "usb"' --config-node 'bootloader "none"'`
  image with the `dfu-util` command from `fw/README.md`; then
  `kiseki-device devices --usb` and `identify`. Repeat with the CAN image.
  If BOOT is ignored (the application starts instead of DFU): read the
  option bytes with STM32CubeProgrammer over SWD; on the G0 the BOOT0 pin
  counts only with nBOOT_SEL = 0. Record the observed nBOOT_SEL / nBOOT0
  values as a board fact.
- **Expected:** `0483:df11` appears in DFU; after `:leave` the status LED
  shows 2 flashes; the USB image enumerates and identifies with board
  `btt-ebb36-v1.2`; with the CAN image the LED also shows 2 flashes (no node
  id) and nothing is sent on the bus (candump silent).
