---
# ksk-pxki
title: 'STM32F103 USB: D+ pull-up switched by a GPIO (board file)'
status: scrapped
type: task
created_at: 2026-12-09T04:24:44Z
updated_at: 2026-12-09T04:24:44Z
---

Follow-up of ksk-pirk. The F103 has no internal D+ pull-up; boards fit either a fixed 1.5 kOhm resistor (supported: the firmware drives D+ low for 10 ms before the USB driver starts so the host re-enumerates) or a pull-up switched by a GPIO (a transistor), which is not supported yet. Needed: a board-file property on the usb link (e.g. a pull-up pin with its active level; absent = fixed resistor, not in the board hash when absent), the pin held inactive from the early safe levels, driven active once the USB driver is up and released on the way into the bootloader; refused on chips with an internal pull-up (G0, H7); pin conflict checks; tests. Only when an F103 board with such a pull-up is targeted.

## Reasons for Scrapping

User, 2026-12-08: a GPIO-switched D+ pull-up on an F103 board is not a realistic case; fixed pull-up only.
