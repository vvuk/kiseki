---
# ksk-zxbe
title: 'hwtest 325: Sovol Zero main board: USB enumeration (OTG_FS on PA11/PA12), identify, and back into Katapult'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:44:25Z
updated_at: 2026-12-08T19:44:25Z
parent: ksk-uxtd
blocked_by:
    - ksk-r02h
---

Hardware test 325 (Sovol Zero main board). Implementation: ksk-dobv. Blocked by hwtest 324.

Closes: the H750's OTG_FS core (not OTG_HS as on the H723) enumerates on the H616 host; the VDD33USB check (PWR_CR3.USB33RDY) passes; identify reports the board hash of `sovol-zero-main`; the 1200-baud request reaches Katapult. Also: HSI48 is trimmed by the CRS against OTG_FS's SOF (CRS_CFGR.SYNCSRC = 00, RM0433 Rev 9 Table 87, p. 507; embassy's default 10 is OTG HS1 on this part). The last one is the open question of the request slot: Kiseki writes it at both 0x2401_FFF8 (the end of the first 128 KiB of AXI SRAM, Katapult's H7 default) and 0x2001_FFF8 (the DTCM's end, where the stock firmware's RAM layout puts it); which one the installed Katapult reads is not known.

- [ ] **Do:** after 324, on the H616 host: `lsusb` (Kiseki's VID:PID), `kiseki-device` identify and system info (boot checks all passed, reset cause, device id from the UID at 0x1FF1_E800). Unplugging is not possible (the USB is on the PCB): reboot the host instead and check the device comes back (bus reset path, `usb_bus_reset` on OTG_FS).
- [ ] **Do (USB clock trim):** read CRS_ISR (0x4000_8408) and CRS_CR (0x4000_8400) while the host is connected, by a debug read if one is possible, else through a bench image or a system-info field (open a bean if none exists): SYNCOKF (CRS_ISR bit 0) set, no SYNCERR/SYNCMISS (bit 8/9), CRS_CR.TRIM (bits 13:8) moved from its reset value 0x20, CRS_CFGR (0x4000_8404) bits 29:28 = 00. Then warm the board (run the bed at 60 C under its own sensor, or let the enclosure warm up for 30 min) and check the device stays enumerated and answers (no USB errors in `dmesg`).
- [ ] **Do (Katapult entry):** request the bootloader from the running image (the flash step's 1200-baud touch). Katapult must enumerate. If it does not: neither slot is the one this Katapult reads; recover by 323's recorded path (the stock firmware's own request no longer exists once a Kiseki image runs), record it, open a bug bean.
- [ ] **Expected:** enumeration within a second of boot, identify with the expected build hash, the board back in Katapult on request. Record lsusb lines and identify output.
