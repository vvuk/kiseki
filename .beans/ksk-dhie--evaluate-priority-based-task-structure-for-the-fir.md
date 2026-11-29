---
# ksk-dhie
title: Evaluate priority-based task structure for the firmware (RTIC or Embassy interrupt executors)
status: draft
type: task
priority: normal
created_at: 2026-11-29T00:25:29Z
updated_at: 2026-11-29T00:25:29Z
---

User question 2026-11-28: should the firmware be built on a lightweight Rust RTOS instead of managing tasks by hand?

Today: Embassy async executor in thread mode (USB, supervisor, ADC, driver bus), plus one hand-written SysTick interrupt that runs all of Device::poll under a single critical-section lock. ksk-2v2n spreads housekeeping over ticks by rotation (cooperative, same priority).

Option to evaluate after ksk-2v2n is measured on hardware: real preemption. Motion, triggers and pins at the highest priority; housekeeping (thermal, host watch, reports) in a lower-priority interrupt or executor that the motion tick preempts; thread mode below that. Candidates: RTIC 2 (static priorities, compile-time checked shared resources) or Embassy's InterruptExecutor (keeps the current HAL and async code).

Prerequisite either way: split the Device state so the motion part is not behind the same lock as housekeeping; that is the real work, the framework is secondary.

Constraints to check: no unsafe in device crates (both candidates need some at the interrupt boundary or generate it), Cortex-M0+ has four priority levels and no BASEPRI (locks mask interrupts), fw-core must stay HAL-independent and run identically on the simulator.

Do only if hardware numbers after ksk-2v2n show rotation is not enough or the lock hold times are the limiting factor.
