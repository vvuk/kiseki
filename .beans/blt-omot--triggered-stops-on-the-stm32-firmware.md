---
# blt-omot
title: Triggered stops on the STM32 firmware
status: todo
type: task
priority: normal
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-11-26T19:17:10Z
parent: blt-ekw6
---

fw-core has stop groups, triggers and keepalive (docs/triggered-stops.md). The STM32 firmware must: implement Pins::input_count / Pins::read_input for the board's endstop/probe inputs (from the board file; cheap GPIO IDR read, active level handled by the host condition); ensure Device::poll (or the motion part of it) runs every motion tick so the trigger check in run_groups runs right after the motion samples (in the timer interrupt once blt-dram moves motion there); then measure local stop latency with the logic analyser (input edge -> last step pulse) and the relayed latency over USB with a CAN toolhead.
