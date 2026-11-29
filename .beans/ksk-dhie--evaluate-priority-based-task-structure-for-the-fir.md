---
# ksk-dhie
title: Evaluate priority-based task structure for the firmware (RTIC or Embassy interrupt executors)
status: in-progress
type: task
priority: normal
created_at: 2026-11-29T00:25:29Z
updated_at: 2026-11-29T02:47:18Z
---

User question 2026-11-28: should the firmware be built on a lightweight Rust RTOS instead of managing tasks by hand?

Today: Embassy async executor in thread mode (USB, supervisor, ADC, driver bus), plus one hand-written SysTick interrupt that runs all of Device::poll under a single critical-section lock. ksk-2v2n spreads housekeeping over ticks by rotation (cooperative, same priority).

Option to evaluate after ksk-2v2n is measured on hardware: real preemption. Motion, triggers and pins at the highest priority; housekeeping (thermal, host watch, reports) in a lower-priority interrupt or executor that the motion tick preempts; thread mode below that. Candidates: RTIC 2 (static priorities, compile-time checked shared resources) or Embassy's InterruptExecutor (keeps the current HAL and async code).

Prerequisite either way: split the Device state so the motion part is not behind the same lock as housekeeping; that is the real work, the framework is secondary.

Constraints to check: no unsafe in device crates (both candidates need some at the interrupt boundary or generate it), Cortex-M0+ has four priority levels and no BASEPRI (locks mask interrupts), fw-core must stay HAL-independent and run identically on the simulator.

Do only if hardware numbers after ksk-2v2n show rotation is not enough or the lock hold times are the limiting factor.



Update 2026-11-28 (user): unsafe is allowed where necessary, so that constraint is gone. User also wants this to enable dual-core chips (RP2040: motion on one core, USB and housekeeping on the other). Design direction: motion state owned by the high-priority context alone; segments in and credits/events out through single-producer single-consumer queues and atomics; a stop flag read every tick for faults raised elsewhere. Same shape serves a lower-priority interrupt on one core and a second core. ksk-2v2n is asked to leave fast path and housekeeping as separate entry points and to list the shared fields.

## Step 1 (priorities) done, 2026-11-28

Every NVIC line at level 2, SysTick at 0, set in `chip::set_interrupt_priorities`
right after `embassy_stm32::init`, read back and logged at boot (refuse on a
mismatch); scheme in `kiseki_fw_support::irq_prio`; `fw/README.md`
"Interrupt priorities"; hardware gate #155 owed.
Fix round: a failed check (boot, or the re-check 2 s after start) latches
`InterruptPriority` through `Device::lock_out` with the link up instead of
refusing; the older boot refusals are bean ksk-naox.

## Step 2 progress (branch ctx2)

- [x] SPSC ring in fw-support (Miri), shared words, stop words, seqlock cell
- [x] MotionCore / HouseCore / LinkCore; Device as wrapper; all tests green
- [x] H hands thermal reports, credits, sensor batches to L as data
- [x] Tick-cost rework after the failed hardware gate (news words, out-of-line intake, link work in thread mode)
- [x] Topic sequence numbers one device-wide counter again; discarding outboxes send nothing
- [x] Hardware #156 first run recorded (2026-11-28, idle +14 %, gate not met; see the queue entry); round-3 trims
- [x] Simulator drives the three cores directly, adversarial schedules
- [x] Remaining safety-table tests (see HANDOFF.md)
- [ ] Review, delta review; hardware #156 (tick cost), #157 (credits under traffic)
