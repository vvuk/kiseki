---
# blt-ftxm
title: Find a USB device by its serial number
status: completed
type: task
priority: low
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T07:58:10Z
---

Printer config names a serial device by path= (by-id path). The board-definition sketch had serial=<USB serial number>; implementing it needs port enumeration (serialport without libudev cannot) or a /dev/serial/by-id scan.

## Summary of Changes

Done in ksk-v79r: the USB serial number is the device id; `link "usb"
id="<id>"` is resolved by scanning `/dev/serial/by-id` for
`usb-Kiseki_Kiseki_device_<id>-if00` (`kiseki_machine::devices`), and
`kiseki-cli devices` lists them.
