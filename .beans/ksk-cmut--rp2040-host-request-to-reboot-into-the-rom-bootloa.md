---
# ksk-cmut
title: 'RP2040: host request to reboot into the ROM bootloader (BOOTSEL by software)'
status: completed
type: feature
priority: normal
created_at: 2026-12-01T20:46:29Z
updated_at: 2026-12-02T12:00:00Z
---

PROPOSED in docs/rp2040.md: on kiseki/bootloader/enter, call the RP2040
ROM's reset-to-USB-boot function so the Eddy USB can be re-flashed without
pressing BOOTSEL. Needs a BootloaderKind for the ROM. From ksk-aqh1 stage 1.
User decision 2026-12-01: build it now.

## Summary of Changes

- `BootloaderKind::RomUsb` (kiseki-proto; SCHEMA_HASH changes,
  PROTOCOL_VERSION not), `software_entry` true; fw-core's existing
  `kiseki/bootloader/enter` path unchanged (refused while a stream runs,
  outputs off before the flag); test `rom_usb_bootloader_is_entered_like_katapult`.
- kiseki-fw-rp reports `RomUsb`; the supervisor waits the reply delay and
  calls `embassy_rp::rom_data::reset_to_usb_boot(0, 0)` (a safe wrapper; no
  new `unsafe`).
- `kiseki-cli bootloader` prints the UF2 steps for `RomUsb`.
- docs/rp2040.md, fw/README.md, decisions row, hardware test #219. Not run
  on hardware.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 219 (ksk-iw08, todo)
