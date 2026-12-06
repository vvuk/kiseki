---
# ksk-2iew
title: 'hwtest 271: Manta M8P V2.0: first Kiseki boot (25 MHz crystal check, USB through the on-board hub, identify)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T03:42:49Z
updated_at: 2026-12-06T04:14:19Z
parent: ksk-ucrl
blocked_by:
    - ksk-eipv
    - ksk-quf1
---

Hardware test 271 (Trident printer). Implementation: ksk-jszm (board file); the image needs ksk-eipv (H723 thermistors on ADC1/ADC2) first.

The H723 first power-up tests (107 Katapult and first flash, 108 boot log and clocks, 109 USB enumerate and identify, 110 IWDG with Katapult) were written for the Octopus H723; their procedures apply to the Manta unchanged except for what is listed here. Run them on the Manta by reference, with these differences:

- [ ] **Closes:** the Manta's 25 MHz crystal through Kiseki's crystal checks and PLL (PLL1 M=4, N=128 from 6.25 MHz, kiseki_fw_support::clock::h7_pll1), USB through the board's FE1.1S hub to the CM5, identify with the Manta board hash, Katapult's 128 KiB offset (measured installed in hwtest 268).
- [ ] **Do:** build `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` (once ksk-eipv is done); flash it through Katapult from the CM5 (`--flash`, or `--flash --elf` with an image built elsewhere, docs/user/03-flashing.md). Read the boot log as in 108 (SWD header J24; the status LED is on PC3, not on an SWD pin, so no status-pin override is needed). Then 109's enumerate/identify steps from the CM5 (the MCU is a USB device behind the board's hub; DIP switch USB-OTG must be off), and 110's IWDG check.
- [ ] **Expected:** 108's lines with the 25 MHz numbers: crystal check before the PLL ~64000 HSI cycles per 25000 HSE cycles (57600..70400 window as 108), then the post-init check as 108; clock 400 MHz. 109: a full-speed 1209:0001 "Kiseki device" under the CM5's hub with the configured id; identify shows board btt-manta-m8p-v2.0, 0 motors before bring-up, 4 heaters, 4 PWM outputs, 4 ADC channels (the wire's four; HE3, FAN4..FAN6, IND-FAN and TH3 are held off, ksk-fqp8). The status LED (D22, active-low) shows the state patterns. No heater, fan or EN line changes level at boot (hwtest 270 measured them at reset).
- [ ] **Record:** the image size against Katapult's window (0x08020000..0x08080000, 384 KiB) and the reset cause after Katapult.
