---
# blt-7gto
title: TMC2209 UART configuration (clean-room)
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T19:09:17Z
updated_at: 2026-11-26T23:54:59Z
parent: blt-ekw6
---

The SKR Mini E3 V3.0 has four soldered TMC2209s on one single-wire UART (USART4, PC10/PC11, addresses 0-3, VREF not connected: current is set over UART only, see the board file). The drivers may therefore need UART setup (run/hold current, microstep resolution, StealthChop/SpreadCycle) before a motor moves properly; with no UART config they run on OTP/pin defaults, which with VREF unconnected may mean very low or undefined current.

Must be written clean-room from the Trinamic TMC2209 datasheet only (datagram format, CRC8, registers GCONF/IHOLD_IRUN/CHOPCONF). No Klipper/Marlin/TMCStepper code.

- [ ] Datagram codec + CRC in a host-testable no_std crate
- [ ] Single-wire half-duplex USART driver on the G0
- [ ] Minimal config at boot or on host request (needs a protocol concept)
- [ ] Hardware check: read back IFCNT/GSTAT on the board
