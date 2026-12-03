---
# blt-omot
title: Triggered stops on the STM32 firmware
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
---

fw-core has stop groups, triggers and keepalive (docs/triggered-stops.md). The STM32 firmware must: implement Pins::input_count / Pins::read_input for the board's endstop/probe inputs (from the board file; cheap GPIO IDR read, active level handled by the host condition); ensure Device::poll (or the motion part of it) runs every motion tick so the trigger check in run_groups runs right after the motion samples (in the timer interrupt once blt-dram moves motion there); then measure local stop latency with the logic analyser (input edge -> last step pulse) and the relayed latency over USB with a CAN toolhead.

- [x] Pins::input_count / read_input for the board's `input`s (index = board order, MCU pull off)
- [x] Trigger check every motion tick in SysTick (Device::poll: run_motion then run_groups; no fw change needed)
- [ ] Inputs readable on hardware — hardware check: see hwtest 23
- [ ] Local stop latency on the logic analyser — hardware check: see hwtest 24
- [ ] Relayed latency — blocked on blt-c2gb; hwtest 25

## Summary of Changes (firmware; hardware verification pending)

- kiseki-fw-support gen: `inputs` from board `input` resources in order (SKR:
  X-STOP, Y-STOP, Z-STOP, E0-STOP, PWR-DET, SD-DET), rendered as
  `inputs!`/INPUT_COUNT/INPUT_NAMES; tested against the SKR file.
- hal.rs: `InPin` (embassy `Input`, Pull::None), `Pins::input_count` /
  `read_input` = one IDR read of the electrical level. Identify reports
  `inputs: 6`.
- The Z-PROBE header's PC14 is not an `input` resource in the board file, so
  it is not an input; adding it is a board-file change.
- No crates/ change needed.



## Summary of Changes (stale-beans audit 2026-11-30)

Triggered stops on the STM32 firmware are built. Hardware checks owed: #23 (inputs), #24 (local stop latency); #25 (relayed) was superseded by #32 once blt-c2gb landed.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 023 (ksk-es0a, todo)
- hwtest 024 (ksk-2l6c, todo)
- hwtest 032 (ksk-w2qu, todo)
