---
# ksk-pirk
title: 'STM32F1: USB link, exclusive with CAN'
status: completed
type: feature
priority: normal
created_at: 2026-12-08T22:22:12Z
updated_at: 2026-12-09T04:25:19Z
blocked_by:
    - ksk-ve3r
---

Follow-up to ksk-ve3r (user, 2026-12-08): the F1 image is CAN-only today; it must also support a USB link (the F103's USB FS device peripheral, CDC-ACM like the other STM32 images).

On the F103, USB and CAN share the packet RAM and cannot run together (RM0008), so an F1 image carries exactly one link: USB or CAN. Make them mutually exclusive at every layer: the board file / printer config validation rejects a device that declares both on an F1, the firmware build options and fwbuild refuse the combination, and the firmware itself does not compile with both (compile_error), with a clear message naming the shared packet RAM.

## Todo

- [x] USB link backend for F1 (embassy usb driver, clocks: 48 MHz USB from the 72 MHz PLL /1.5)
- [x] link selection (USB or CAN) for F1 in kiseki-board / kiseki-config / fwbuild, both together rejected with a clear error; tests for the rejection
- [x] firmware compile-time exclusion
- [x] flash plan for an F1 USB device (Katapult over USB)
- [x] check block lines (F1 USB image build + clippy), docs, hwtest beans

## Summary of Changes

Built (host tests and firmware builds only; nothing run on hardware, and there is no F103 board with USB wired to run it on):

- kiseki-board: `build_target::usb_can_refusal(chip, usb, can)`, the one rule (F103 only; names the shared 512-byte packet SRAM, RM0008 Rev 21 section 23.2 p. 622); `can_bridge_refusal` on the F1 returns it (a bridge is USB and CAN at once).
- Layers, each with a test: printer config (`refuse_unbuilt`/`derive` through `can_bridge_refusal`; kiseki-config test on the fixture board), build options (`kiseki_fw_support::chip::can_bridge_refusal`, build.rs for `KISEKI_LINK=usb` + `KISEKI_CAN_BRIDGE`; fw-support test and a check line), cargo build-fw (fwbuild test, check line), firmware `compile_error!` in main.rs (check line forcing both cfgs with cargo rustc).
- Firmware: chip/f1.rs `UsbIrqs` (USB_LP_CAN1_RX0), `UsbPeriph`, `UsbDriver`, `usb_driver` (D+ driven low 10 ms first for re-enumeration with a fixed pull-up), `usb_bus_reset`, `usb_clock_ok` (48 MHz only from a 72 or 48 MHz PLL: `kiseki_fw_support::clock::f1_usb_prescaler_1_5`, host-tested); main.rs starts the USB link only when `usb_clock_ok` (the 64 MHz fallback tree: link down, device locked out, LED only; D+ stays floating, so with the fixed pull-up the hub sees an attach and the host logs enumeration errors with no device or tty: the clue for a device stuck on the fallback clock). build.rs no longer refuses the F1 USB link.
- Flash plan: Katapult over USB, as on the G0 (check line on the fixture); kiseki-flash test that `stm32f103xe` matches an STM32F103RE.
- Fixture board `fw/check-boards/stm32f103-usb-check.board.kdl` (no real board; USB on the chip's PA12/PA11, CAN alternative); the toolhead stays CAN.
- Size (2026-12-09): F1 USB image 94 876 B with logging (18.4 % of 504 KiB), 79 260 B without.
- Docs: fw/README ("USB link (ksk-pirk)"), docs/dev/11, 12-status, katapult-interface; AGENTS.md check lines and repo map (fw/check-boards).
- hwtests 343 (ksk-uwvy) and 344 (ksk-udk1) under ksk-klkn. Only a fixed D+ pull-up is supported (user, 2026-12-08; the GPIO-switched case, ksk-pxki, is scrapped).

## Hardware tests

hwtest 343 (ksk-uwvy): USB link, Katapult over USB, re-enumeration. hwtest 344 (ksk-udk1): exclusion and fallback-clock behaviour. Both need an F103 board with USB, which the project does not have.
