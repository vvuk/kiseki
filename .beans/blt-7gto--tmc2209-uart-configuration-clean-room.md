---
# blt-7gto
title: TMC2209 UART configuration (clean-room)
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:09:17Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
---

The SKR Mini E3 V3.0 has four soldered TMC2209s on one single-wire UART (USART4, PC10/PC11, addresses 0-3, VREF not connected: current is set over UART only, see the board file). The drivers may therefore need UART setup (run/hold current, microstep resolution, StealthChop/SpreadCycle) before a motor moves properly; with no UART config they run on OTP/pin defaults, which with VREF unconnected may mean very low or undefined current.

Must be written clean-room from the Trinamic TMC2209 datasheet only (datagram format, CRC8, registers GCONF/IHOLD_IRUN/CHOPCONF). No Klipper/Marlin/TMCStepper code.

- [x] Datagram codec + CRC in a host-testable no_std crate
- [x] Single-wire half-duplex USART driver on the G0
- [x] Minimal config at boot or on host request (needs a protocol concept)
- [ ] Hardware check: see hwtest 27, #28, #29, #30

## Summary of Changes (2026-11-26, in progress until the hardware checks)

Datasheet: TMC2209 Rev. 1.08; facts with pages in docs/tmc2209.md.

- Split (PROPOSED): the device exposes a generic per-motor driver register
  bus (protocol 7: `kiseki/driver/info`, `kiseki/driver/reg`); the host
  (`kiseki_host::tmc2209`) computes and verifies the registers.
- `kiseki_fw_core::tmc_uart`: no_std datagram codec (write, read request,
  reply validation, CRC8 per datasheet 4.2, echo check, timeouts); tested
  against an independent serial-formula CRC.
- fw-core: one driver job at a time (`take_driver_job` / `finish_driver_job`),
  `StepOutput::driver` default method.
- Firmware: `driver_bus.rs`, USART4 full duplex 115200 8N1, own-byte echo
  check, 12 bit times recovery idle, run outside the device lock; board
  build generates driver addresses and the USART binding (`cfg(driver_bus)`).
- Sim: TMC2209 register files with faults (unpowered, no reply, bad CRC,
  wrong address, bad echo, dropped writes).
- Host: current/vsense/CS from the datasheet formula (worked examples),
  microsteps, interpolation, StealthChop/SpreadCycle; apply with IFCNT,
  read-back and GSTAT/DRV_STATUS checks; kiseki-cli `driver info|read|write|status|setup`.

Hardware check: see hwtest 27, #28, #29, #30, #31.

## Configuration gate (protocol 8, 2026-11-27)

User decision: the firmware enforces configuration before use. fw-core
gates enable / stream start / group join of motors with a driver bus until
`kiseki/driver/configured` (accepted only after a successful write; RAM
only); writes and the flag are refused on enabled or moving motors. Host
`tmc2209::setup` validates first, refuses active motors, checks GCONF bits,
marks configured; `check_status` unconfigures on GSTAT.reset. Firmware:
bounded RX flush, `Bus` replies if the UART fails, job cancelled on USB
session change. Hardware check also #35 (bus under motion load).



## Summary of Changes (stale-beans audit 2026-11-30)

TMC2209 UART configuration is built (fw driver bus, host kiseki-host tmc2209, simulator register files, docs/tmc2209.md). Hardware checks owed: #27, #28, #29, #30.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 027 (ksk-spdj, completed)
- hwtest 028 (ksk-g553, todo)
- hwtest 029 (ksk-c7lu, completed)
- hwtest 030 (ksk-lx7m, completed)
- hwtest 035 (ksk-ncfa, todo)
