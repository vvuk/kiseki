---
# ksk-wwyf
title: 'Resonance slice 5: firmware SPI (G0B1) and ADXL345 task'
status: completed
type: task
created_at: 2026-12-07T06:28:04Z
updated_at: 2026-12-07T06:28:04Z
parent: ksk-2xzs
---

Slice 5 of docs/resonance-measurement-proposal.md: STM32G0B1 async SPI, adxl345_task in kiseki-fw-support with mock tests, KISEKI_ACCELEROMETER build option derived by cargo build-fw from a config's accelerometer node, EBB36 image sizes, hwtests.

- [x] SPI and chip wiring (G0B1, EBB36 SPI2)
- [x] adxl345 task and mock tests
- [x] build option and derivation (kiseki-board, kiseki-config)
- [x] docs, hwtests, handoff

Hardware tests: hwtest 301 (ksk-fs4k), 302 (ksk-oaxx), 303 (ksk-m3eg), 304 (ksk-x4np), 305 (ksk-sm22), 306 (ksk-s2b5). Deferred: ksk-vbyg (Trident config node), ksk-h544 (current datasheet), ksk-thp5 (lateness site).

## Summary of Changes

- `fw/kiseki-fw-support`: `adxl345` (frames, register values, DEVID and FIFO_STATUS decoding; Rev. 0 citations) and `adxl345_task` (async over `SpiDevice`: boot standby, configuration with read-back, stream start (whole configuration again, read back)/poll/stop, overflow, bus/stall faults (under half rate in 4 polls: a reset chip is found within 8 polls), 1 ms transfer bound, 6 us FIFO pop gap), 18 mock-bus tests on embassy-time's mock driver (shared `MOCK_TIME` lock with the LDC1612 tests).
- `fw/kiseki-fw-stm32`: `spi_bus.rs` (SPI master mode 3, 4 MHz, DMA1 CH4/CH5, CS GPIO with drop guard), `adxl345.rs` (fw-core hand-off), `Accelerometers` for `BoardLink` under `cfg(accelerometer)` (CAN bit rate on CAN, 0 on USB), flush in `link_work`, build.rs option `KISEKI_ACCELEROMETER=<board resource>` (G0 only); `kiseki-fw-support::tables::accelerometer` and the G0B1 SPI pin table (DS13560 Rev 6); RP2040 build refuses the option.
- `kiseki-board` option key; `kiseki-config` firmware view reads `accelerometer`, `derive` sets the option for the carrying device only (H723/RP2040 refused); `kiseki-fwbuild` checks it and takes it in board mode.
- EBB36 images without the option byte-identical to the base; with it CAN +10 944 B, USB +11 648 B, beside the eddy probe 114 600 of 116 736 B (2 136 left), measured on `main` when slice 5 landed (114 420 before its rebase, at `9393620a`).
- Docs: proposal section 14, fw/README "Accelerometer", config.md, board-definition.md, user 04, status, AGENTS.md checks and index row; handoff docs/handoff/ksk-2xzs-slice5.md.
