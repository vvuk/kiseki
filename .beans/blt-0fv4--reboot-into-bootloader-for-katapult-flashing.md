---
# blt-0fv4
title: Reboot into bootloader for Katapult flashing
status: todo
type: task
created_at: 2026-11-26T07:35:23Z
updated_at: 2026-11-26T07:35:23Z
parent: blt-ekw6
blocked_by:
    - blt-afx2
---

Decided 2026-11-25: assume the Katapult bootloader for now, so the user can switch printers between Klipper and Bullet firmware quickly. This only affects flashing. We never speak Klipper's or Katapult's protocol; flashing is done with Katapult's own flashtool once the board is back in the bootloader. The bootloader may be replaced with our own later.

Firmware needs a low-level way to reboot into the bootloader:
- USB: opening the CDC serial port at 1200 baud triggers it (implies the USB link presents a CDC-ACM interface).
- CAN: a magic CAN frame caught early in the receive path, below the protocol, addressed so only the intended device reacts.
- Also a normal protocol endpoint for it.

Entering Katapult from the application relies on Katapult's documented bootloader-request convention (a signature left in RAM across a reset, or double reset). Take that from Katapult's documentation as an interface fact; do not copy its code (clean-room, MPL-2.0).

- [ ] Confirm Katapult's entry convention and app offset for STM32G0B1 from its docs
- [ ] Device instance sets bootloader "katapult" offset=...; build inputs default to it
- [ ] Reboot-to-bootloader on 1200 baud open (USB)
- [ ] Reboot-to-bootloader on magic CAN frame
- [ ] Protocol endpoint + bullet-cli command
- [ ] fw/README: flashing with Katapult flashtool over USB and CAN
- [ ] Tested on the SKR Mini E3 (user)
