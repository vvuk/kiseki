---
# blt-ftxm
title: Find a USB device by its serial number
status: todo
type: task
priority: low
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T03:32:42Z
---

Printer config names a serial device by path= (by-id path). The board-definition sketch had serial=<USB serial number>; implementing it needs port enumeration (serialport without libudev cannot) or a /dev/serial/by-id scan.
