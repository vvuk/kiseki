---
# blt-0fv4
title: Reboot into bootloader for Katapult flashing
status: completed
type: task
priority: normal
created_at: 2026-11-26T07:35:23Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
blocked_by:
    - blt-afx2
---

Decided 2026-11-25: assume the Katapult bootloader for now, so the user can switch printers between Klipper and Kiseki firmware quickly. This only affects flashing. We never speak Klipper's or Katapult's protocol; flashing is done with Katapult's own flashtool once the board is back in the bootloader. The bootloader may be replaced with our own later.

Firmware needs a low-level way to reboot into the bootloader:
- USB: opening the CDC serial port at 1200 baud triggers it (implies the USB link presents a CDC-ACM interface).
- CAN: a magic CAN frame caught early in the receive path, below the protocol, addressed so only the intended device reacts.
- Also a normal protocol endpoint for it.

Entering Katapult from the application relies on Katapult's documented bootloader-request convention (a signature left in RAM across a reset, or double reset). Take that from Katapult's documentation as an interface fact; do not copy its code (clean-room, MPL-2.0).

- [x] Confirm Katapult's entry convention and app offset for STM32G0B1 from its docs (docs/katapult-interface.md)
- [x] Device instance sets bootloader "katapult" offset=...; build inputs default to it (KISEKI_BOOTLOADER=katapult@0x2000; board file keeps the shipped sd-card)
- [x] Reboot-to-bootloader on 1200 baud open (USB)
- [ ] Reboot-to-bootloader on magic CAN frame
- [x] Protocol endpoint + kiseki-cli command (ksk-79bs; hardware check #46)
- [x] fw/README: flashing with Katapult flashtool over USB (CAN: Katapult has no CAN on G0; still owed for CAN boards)
- [ ] Tested on the SKR Mini E3 (user). hardware check: see hwtest 16-#19

## Progress (2026-11-26)

- Interface facts in `docs/katapult-interface.md` (request 0x5984E3FA6CA1589B
  in the last 8 bytes of RAM + system reset; app offset 0x2000 or 0x1000 on G0;
  USB 1d50:6177). AGENTS.md records the narrow user-granted exception.
- `fw/kiseki-fw-support/src/boot.rs`: touch detector (DTR falls at 1200 baud)
  and request constants, host-tested.
- `fw/kiseki-fw-stm32/src/boot.rs`: `reboot_to_bootloader()`; outputs off,
  request written, `SCB::sys_reset`, all in one critical section. No `unsafe`:
  `build.rs` places the static in a `BOOTREQ` region by symbol name, with
  linker ASSERTs. Only in `katapult` builds; other kinds ignore the touch.
- fw/README "Flash with Katapult"; decisions PROPOSED in docs/decisions.md.
- hardware check: see hwtest 16-#19.



## Summary of Changes

Completed 2026-11-30 (user decision). The item "Reboot-to-bootloader on magic CAN frame" was never built and is dropped: bootloader entry over CAN goes through the protocol endpoint (`kiseki-cli bootloader`, hardware test #88).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 016 (ksk-6euk, todo)
- hwtest 017 (ksk-qbrh, todo)
- hwtest 018 (ksk-jpwd, todo)
- hwtest 019 (ksk-0hm2, todo)
