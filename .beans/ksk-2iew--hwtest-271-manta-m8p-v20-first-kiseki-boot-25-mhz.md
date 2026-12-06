---
# ksk-2iew
title: 'hwtest 271: Manta M8P V2.0: first Kiseki boot (25 MHz crystal check, USB through the on-board hub, identify)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T03:42:49Z
updated_at: 2026-12-06T04:34:55Z
parent: ksk-ucrl
blocked_by:
    - ksk-eipv
---

Hardware test 271 (Trident printer). Implementation: ksk-jszm (board file); the image needs ksk-eipv (H723 thermistors on ADC1/ADC2) first.

The H723 first power-up tests (107 Katapult and first flash, 108 boot log and clocks, 109 USB enumerate and identify, 110 IWDG with Katapult) were written for the Octopus H723; their procedures apply to the Manta unchanged except for what is listed here. Run them on the Manta by reference, with these differences:

- [ ] **Closes:** the Manta's 25 MHz crystal through Kiseki's crystal checks and PLL (PLL1 M=4, N=128 from 6.25 MHz, kiseki_fw_support::clock::h7_pll1), USB through the board's FE1.1S hub to the CM5, identify with the Manta board hash, Katapult's 128 KiB offset (measured installed in hwtest 268).
- [ ] **Do:** build `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` (once ksk-eipv is done); flash it through Katapult from the CM5 (`--flash`, or `--flash --elf` with an image built elsewhere, docs/user/03-flashing.md). Read the boot log as in 108 (SWD header J24; the status LED is on PC3, not on an SWD pin, so no status-pin override is needed). Then 109's enumerate/identify steps from the CM5 (the MCU is a USB device behind the board's hub; DIP switch USB-OTG must be off), and 110's IWDG check.
- [ ] **Expected:** 108's lines with the 25 MHz numbers: crystal check before the PLL ~64000 HSI cycles per 25000 HSE cycles (57600..70400 window as 108), then the post-init check as 108; clock 400 MHz. 109: a full-speed 1209:0001 "Kiseki device" under the CM5's hub with the configured id; identify shows board btt-manta-m8p-v2.0, 0 motors before bring-up, 4 heaters, 4 PWM outputs, 4 ADC channels (the wire's four; HE3, FAN4..FAN6, IND-FAN and TH3 are held off, ksk-fqp8). The status LED (D22, active-low) shows the state patterns. No heater, fan or EN line changes level at boot (hwtest 270 measured them at reset).
- [ ] **Record:** the image size against Katapult's window (0x08020000..0x08080000, 384 KiB) and the reset cause after Katapult.

**Result 2026-12-05 (bench agent, h7-adc12 7fbd67e5, image trident-manta-ebb36-main.elf, build hash 0xa01fda16e08d4444, log on, 138,036 bytes = 35 % of Katapult's 384 KiB window 0x08020000..0x08080000): NOT RUN past the flash.**
The flash through Katapult over USB from bigfoot (`--flash --elf ... --port /dev/serial/by-path/platform-1000480000.usb-usb-0:1.4:1.0 --yes`) got through CONNECT (stm32h723xx, app 0x08020000, block 64, Katapult `v0.0.1-96-gbc1ecea`) and the read-back check. It then failed at block 1 of 2157 with `link: Operation timed out` after 1.8 s. Probable cause: the client's 500 ms reply timeout and its short write timeout, against the H723's 128 KiB sector erase of 1.1 to 4 s (bug ksk-n7vv). The Manta waits in Katapult with a partly erased application area; the bootloader is intact. Per the user's decision there was no retry. Not done: enumeration, identify, system info (reset cause, boot checks), IWDG, LED. Raw outputs: `~/proj/kiseki-docs/bench-results/RESULTS-hwtest-271.md`. Rerun the same flash command after ksk-n7vv is fixed.

**Result 2026-12-05 21:12, retry (bench agent, katapult-erase 5b1cd80a on h7-adc12 7fbd67e5, image trident-manta-ebb36-main.elf, build hash 0xa01fda16e08d4444, log on, 138,036 bytes = 35 % of 0x08020000..0x08080000): first boot PASS; ran only in part.**
- Flash from bigfoot through the waiting Katapult (`--flash --elf ... --port /dev/serial/by-path/platform-1000480000.usb-usb-0:1.4:1.0 --yes`): 2157 blocks of 64 written and read back, 2 resends, 1 NACK, 5.2 s in all, came back as trident-manta, exit 0. **ksk-n7vv is verified on hardware** (the same setup failed at block 1 before the fix).
- Enumerates as full-speed 1209:0001 "Kiseki device", serial trident-manta, under the board's FE1.1S hub (1a40:0101, port 4) on the CM5.
- identify: build hash a01fda16e08d4444, schema 89ea81567768662c, protocol 12, tick 8 MHz, motors 8 (the board's capability; the bean's "0 motors" was wrong), 4 heaters, 4 PWM outputs, 4 ADC channels (thermal/info).
- **No fault**, so no BootCheck (crystal checks, clocks, VDD33USB) and no InterruptPriority.
- System info: bootloader Katapult, reset cause power+software after Katapult, watchdog true.
- `clock`: 7,999,917 Hz, -10.3 ppm against the CM5. That fits the 25 MHz HSE behind PLL1.

**Not done:**
- The boot-log numbers (crystal-check counts, PLL lines) need SWD/RTT, which was not allowed.
- The LED was not observed.
- The IWDG check (110) was not run.

**Failed:** the second flash through the normal path. The bootloader request reset the board, but it came straight back as Kiseki, not Katapult: bug ksk-rjfh. Afterwards the board runs the new image with no fault.

Raw outputs: `~/proj/kiseki-docs/bench-results/RESULTS-hwtest-271.md` ("Retry"). This bean stays todo for the boot log, LED and IWDG checks, which need a probe or eyes on the board.
