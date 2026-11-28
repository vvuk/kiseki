---
# ksk-3nj3
title: Firmware size reduction
status: todo
type: epic
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-11-28T08:14:50Z
---

Baseline 2026-11-28, EBB36 (STM32G0B1CB, 128 KiB) release build: text 74,828 + rodata 8,024 + data 4,072 = ~87.1 KB flash. Largest: main task future 12.8K, CAN Join3 10.0K, SysTick 5.5K, motion::DEVICE in .data 3.8K, motion_eval validate/end_state 5.5K, per-type reply/decode monomorphs, ~3.5K panic path strings. Measured: opt-level z -6.3K, DEFMT_LOG=off -13.2K, both -18.6K. Optimisation work: do after capability, per AGENTS.md.
