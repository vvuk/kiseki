---
# ksk-4jsr
title: Driver configuration over a socket's dedicated UART line (Octopus uart-pin)
status: todo
type: feature
created_at: 2026-11-27T23:57:43Z
updated_at: 2026-11-27T23:57:43Z
parent: ksk-ppoi
---

Board files can now describe module sockets with a dedicated single-wire UART line (`driver "socket" { uart-pin "PC4" }`), and the printer config names the module (`driver "tmc2209" sense-ohm=0.11`). What is missing is configuring the module (run-current etc.), refused today by config validation.

Design (PROPOSED):
- Firmware: one half-duplex single-wire UART per socket line. On the Octopus the CS/UART pins (PC4, PD11, PC6, PC7, PF2, PE4, PE1, PD3) are not one USART's pins, so this is a software (bit-banged, timer-paced) UART at e.g. 40 kbaud, or USART half-duplex where the pin has an AF. One line at a time (driver jobs are already serialized in fw-core).
- Board -> firmware table: `DriverInfo { Tmc2209, address 0 }` per socket whose config says tmc2209; but the module kind is a printer-config fact, so the firmware must either be built with the config's module list (build hash covers it) or report `Socket` lines and accept the kind at bring-up (new `kiseki/driver/cfg` request; wire change -> SCHEMA_HASH).
- Address: 0 assumed (TMC2209 MS1/MS2 internal pull-downs with the socket's MS jumpers open) — verify on hardware.
- Host: DriverConfig built from the module's sense-ohm instead of the board's; machine bring-up check unchanged otherwise.
- Config: drop the 'not implemented' error in kiseki-config once the above exists.
