---
# ksk-03gf
title: 'CAN: own FDCAN RX interrupt without a global critical section'
status: todo
type: task
priority: normal
created_at: 2026-11-28T01:35:22Z
updated_at: 2026-11-28T01:35:22Z
---

embassy-stm32 0.6.0 runs the whole FDCAN interrupt body (TX hand-off and the drain of both RX FIFOs) inside a critical section, which masks SysTick: CAN traffic can delay the motion tick by up to one drain (estimated 20..90 us, unmeasured). Write our own FDCAN IT0 handler (or an upstream fix) that drains the FIFOs without a global critical section (short sections only around the channel push), so CAN traffic cannot delay the motion tick. Also measure the real drain time with the DWT cycle counter on a CAN build (the firmware already logs max tick entry lateness and longest Device::handle hold; see hardware test #83). Also related: a counter for frames dropped by the full software RX channel (embassy drops them silently; today only rx_gaps sees node fragments). Refs: blt-1x5e, ksk-11xe, ksk-6rtt.
