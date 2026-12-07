---
# ksk-uhx1
title: Upgrade embassy to a release with the synopsys-otg IN-endpoint reset fix; remove the otg_in_abort stopgap
status: todo
type: task
priority: normal
created_at: 2026-12-07T06:42:12Z
updated_at: 2026-12-07T06:42:12Z
---

The fix is in embassy-usb-synopsys-otg 0.5.0 (needs embassy-usb-driver 0.3), not usable until a released embassy-stm32 depends on it (0.6.0 stays on 0.3.x of the driver crate). When one is released, upgrade, drop `kiseki_fw_support::otg_in_abort` and the `usb_link::BusReset` / `chip::usb_bus_reset` hook if upstream covers EP0 and the FIFO flush too, and check ksk-vcxh (unread OUT packet kept across a reset) against the new driver; rerun hwtest 296 on the upgraded image.

Also check against the new driver the residual documented in docs/protocol.md (transmit queue section): a bus reset while the USB stack handles a control request mid-transfer on EP 0 is seen only after that transfer ends, so the reset callback cannot stop an EP 0 packet that request still waits on.

Related: ksk-1kvk, ksk-vcxh.
