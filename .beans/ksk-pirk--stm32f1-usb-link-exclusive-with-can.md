---
# ksk-pirk
title: 'STM32F1: USB link, exclusive with CAN'
status: in-progress
type: feature
priority: normal
created_at: 2026-12-08T22:22:12Z
updated_at: 2026-12-09T04:09:37Z
blocked_by:
    - ksk-ve3r
---

Follow-up to ksk-ve3r (user, 2026-12-08): the F1 image is CAN-only today; it must also support a USB link (the F103's USB FS device peripheral, CDC-ACM like the other STM32 images).

On the F103, USB and CAN share the packet RAM and cannot run together (RM0008), so an F1 image carries exactly one link: USB or CAN. Make them mutually exclusive at every layer: the board file / printer config validation rejects a device that declares both on an F1, the firmware build options and fwbuild refuse the combination, and the firmware itself does not compile with both (compile_error), with a clear message naming the shared packet RAM.

## Todo

- [ ] USB link backend for F1 (embassy usb driver, clocks: 48 MHz USB from the 72 MHz PLL /1.5)
- [ ] link selection (USB or CAN) for F1 in kiseki-board / kiseki-config / fwbuild, both together rejected with a clear error; tests for the rejection
- [ ] firmware compile-time exclusion
- [ ] flash plan for an F1 USB device (Katapult over USB)
- [ ] check block lines (F1 USB image build + clippy), docs, hwtest beans
