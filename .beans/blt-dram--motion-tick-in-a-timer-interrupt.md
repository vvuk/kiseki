---
# blt-dram
title: Motion tick in a timer interrupt
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
blocked_by:
    - blt-s6xx
---

Device::poll currently runs an unbounded catch-up loop, left on purpose for the real firmware. Restructure so segment evaluation runs from a fixed-rate timer ISR with bounded work, and poll handles only messages.

- [x] Motion tick from a hardware interrupt (SysTick, 20 kHz), bounded step bursts
- [ ] fw-core: split poll so the ISR path has no catch-up loop and poll handles only messages (fw-core change, not done: see summary)
- [x] Sim and e2e test still pass (sim and fw-core untouched apart from two additive accessors)
- [ ] ISR time measured on the G0 — hardware check: see hwtest 10, #13, #14

## Summary of Changes (firmware; hardware verification pending)

- fw/kiseki-fw-stm32/src/motion.rs: the Device lives in a critical-section
  mutex (`embassy_sync::blocking_mutex::Mutex<CriticalSectionRawMutex, RefCell<Option<Device>>>`;
  M0+ has no CAS). SysTick at 20 kHz (reload 3199 at 64 MHz) runs
  `Device::poll`, then turns a step overrun into a `Late`/`StopMotion` fault
  (`Device::raise_fault`) and updates the enable pins (`Device::motor_busy`).
  The USB rx task calls `Device::handle` under the same lock; the old 1 ms
  poll in the rx loop is gone. TX channel is a static critical-section
  channel filled from both contexts.
- SysTick instead of a TIMx update interrupt: unmasking an NVIC line is
  `unsafe` and the crate forbids unsafe; SysTick's interrupt enable is safe
  and it runs from the same SYSCLK as TIM2.
- fw-core: added `Device::motor_busy` and `Device::raise_fault` (additive,
  committed alone). The catch-up loop in `run_motion` is still there; called
  every tick it normally does one sample per motor, and after a tick delayed
  by `handle` holding the lock it catches up. Bounding it is fw-core work.
- Cost estimate (NOT measured): SysTick handler is 2 KiB of code; idle
  ~40..80 device ticks (5..10 us), one motor moving 80..200 ticks; step bursts
  add up to 51 ticks per motor at the 8-step limit (26 us for four motors).
  The firmware logs the measured max every 10 s.
- Size: text 53036, data 6024, bss 10100.



## Summary of Changes (stale-beans audit 2026-11-30)

Motion tick runs from SysTick at 20 kHz with bounded step bursts. The open item 'split poll so the ISR path has no catch-up loop' was done later by the core split (MotionCore/HouseCore/LinkCore, MotionCtx owned by the SysTick interrupt; ksk-dhie steps 2-3, ksk-2v2n). Hardware checks owed: #10, #13, #14 (tick cost since measured: #148-#152, #158, #167).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 010 (ksk-sbxc, todo)
- hwtest 013 (ksk-7ig9, todo)
- hwtest 014 (ksk-d4q2, todo)
