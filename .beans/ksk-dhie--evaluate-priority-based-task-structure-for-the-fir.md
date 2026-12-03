---
# ksk-dhie
title: Evaluate priority-based task structure for the firmware (RTIC or Embassy interrupt executors)
status: todo
type: task
priority: normal
created_at: 2026-11-29T00:25:29Z
updated_at: 2026-12-02T12:00:00Z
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
- [x] Hardware #158 first run recorded (2026-11-28, idle +14 %, gate not met; see the queue entry); round-3 trims
- [x] Simulator drives the three cores directly, adversarial schedules
- [x] Remaining safety-table tests (see HANDOFF.md)
- [x] Review (no blocker; 2 should-fix for step 3, 4 minor) and its fix round: every finding addressed (proposal section 12 "Step 2 status")
- [x] Hardware #158 tick cost: GATE PASSED 2026-11-28 on the tip before the fix round (SKR Mini G0B1, idle, device ticks, period 400; main in brackets): tick typical/max host silent 52/204 (62/199); fast path max/typical 26-27/24-25 (35/33); thermal 164/13-16 (150/10); credits 12/11 (19/19); host-watch 18/17, 346 at host loss (16/16, 124); sensors 10/9 (6/5); eddy-probe-flush 14/14 (15/14); board 16/11 (15/10); tick max with host traffic 262-385 (491); lock holds with traffic usb-handle 656-684 (590-620), link-work 343-346; max entry lateness with traffic 1488-3033 (1544-4728)
- [ ] Coordinator re-measure of #158 on the fix-round commit before landing (gate: typical <= 71, fast path typical <= 36); hardware #159 (credits under traffic)

Note: the "stale Credit snapshot overwrites a newer acknowledgement" bug fixed in round 4 was introduced by this branch's deferred link sending; `main` never had it (review 2026-11-28).



## Step 2 landed (2026-11-28)

Final hardware measurement (SKR Mini, idle): tick typical 53, max 203; fast path 24-25; tick max with host traffic 260-389 (main before: 62 / 199 / 33 / 491). Delta review: land, 2 minors and a note, carried to step 3:
- a segment refused because a stop landed after its push sits in the ring until scan_starts pops it; a Credit meanwhile reports one free slot too few (step 3 only);
- tick_link relies on 'only a chore hands the link anything' (house.rs hand call sites); add an assert or a doc rule on HouseCore::absorb;
- keep the test-only asserts guarding the idle path ('!announced && !busy').
Also for step 3: EnqueueError::Busy (host must retry; QueueFull is used meanwhile and the host does not retry it), ksk-gati, a two-thread test of LinkCore against MotionCore, L stamping topic sequence numbers, heater pin writes from L on link loss, lock holds under host traffic still usb-handle about 660 and link-work about 345 device ticks.

## Step 3 progress (branch ctx3, round 1, 2026-11-29)

[x] Ports hold their ring ends (`Shared::split`), per-context announce flags
[x] `ctx::MotionCtx` / `ctx::LinkCtx` (no lock; M/H send into an 8-datagram ring, L pumps and numbers topics: one TopicSeq writer)
[x] Reply order + ksk-gati: next request only when `LinkCtx::ready()` (PROPOSED)
[x] Busy re-scoped (not needed on one core; two cores later), lock-out from L forwarded (`MotionCmd::LockOut`), tripped guard runs `intake_only` (PROPOSED)
[x] tests_ctx (incl. two-thread LinkCtx/MotionCtx stream, bit-exact vs Device); simulator runs the split contexts
[ ] Firmware conversion (HAL split, SysTick-owned MotionCtx, LinkCtx in thread mode, statistics without stopping M, check-tick-code.sh re-pointed): see HANDOFF.md on the branch
[ ] Hardware measurement of step 3

## Step 3 progress (branch ctx3, round 2, 2026-11-29): firmware

- [x] Miri line: `ctx_ tests_schedule` passes at this tip (28 passed, 1 ignored, about 3 min); the round-1 hangs did not reproduce, the two-thread test already runs `n = 12` under Miri; no change needed
- [x] Firmware: `MotionCtx` owned by SysTick (`fw-support::irq_cell`, the one new `unsafe`, Miri-tested), `LinkCtx` under a `ThreadModeRawMutex` mutex; HAL split (`BoardHal` motion half, `BoardLink` link half); `Device` gone from every image
- [x] Receive loops (USB, CAN) wait for `motion::link_ready`; session end drops the old session's answers (`motion::end_session`); motion interrupt not started: thread mode runs `intake_only`
- [x] Statistics by snapshot (`fw-support::mailbox`); bench timing pages and the 10 s log unchanged in shape; site holds now link-lock holds
- [x] `RAMTEXT_FUNCTIONS` (fast_path_busy dropped: inlined into SysTick), `check-tick-code.sh` re-pointed (`run_chore`, SysTick 3249/3550, segment_done bound 165 -> 175)
- [x] ksk-gati closed
- [ ] Hardware measurement (#167, coordinator)
- [ ] EBB36 CAN + probe image over its 92 % budget: 115 688 of 122 880 B (2 639 B over; base was 907 over); not raised, for the user
- [ ] Optional: bench-image measurement of the longest masked stretch (custom critical-section impl with TIM2 stamps); not done
- [ ] Step 4 (H in its own interrupt) after #167

Checks (round 2): `cargo test --workspace`, workspace clippy, fmt, thumbv6m fw-core build: green (host crates unchanged this round). fw: fmt, SKR, SKR+probe, EBB36 CAN, EBB36 USB, H723 builds, all three clippy profiles, fw-support tests (138): green; EBB36 CAN + probe fails its 92 % budget (above). Miri: fw-support `log_ring spsc irq_cell mailbox` 26 passed; fw-core `ctx_ tests_schedule` 28 passed, 1 ignored. `check-tick-code.sh`: pass (counts in HANDOFF.md).

## Step 3 fix round (review-ctx3 + review-ctx3b, 2026-11-29)

- [x] Flash: install out of line, halves never dropped, `IrqCell::install_with`, end-session wait out of line: EBB36+probe 115 688 -> 114 560 (still 1 511 B over 92 %; not raised). `with_link_at` outlining measured worse (+2 to +3 kB), rejected
- [x] Lateness (bench): split at the previous body's end (`late_max` + site from max(expected, prev end); `late_own` apart); wire `TimingPage::Waits` + `late_own`, `stale`; normal image unchanged in the tick. Thread-caused lateness = longest masked stretch (SysTick highest priority), no separate critical-section instrument
- [x] `IrqCell`: refusals counted (`refusals`, supervisor error), refused tick forces safe levels, `all_off_masked` falls back to `force_safe_levels`; `Sync` only with fw-support feature `single-core`; `install_with`; tests + Miri
- [x] Minors: outbox docs; `Channel::clear` only when TX full in the end-session wait; `take_stats` stale flag; link-loss ordering comment; `run_chore` lmul 9 / uldivmod 10 verified: `thermal::Pwm::set_duty`/`advance`, out of line on main (2 lmul + 2 uldivmod / 1 uldivmod per copy), now inlined three times into `run_chore`; same arithmetic per call
- [x] Review b major 1: `LinkCtx::ready` waits only for M's replies (count of replies pushed vs taken), not queued topics; arrival tick read before the wait (USB, CAN); test `ctx_group_stop_is_not_held_behind_a_queued_topic`
- [x] Review b major 2: recorded in proposal section 13, bean ksk-pwpe (with minor 3); minors 4 (`tx_dropped` documented as refusals), 5 (#167 item), 6 (section 13 wording), 7 (comment) done
- [x] Miri hang (coordinator): `ctx_two_threads_stream_without_refusal_bit_exactly` failed (MotorDisabled: L saw the command ring empty before M published the motor's status) and then spun: the M thread waited on `done` that the panicked main thread never set. A real ordering hole in the two-thread model (on one core M runs whole, so the firmware was not affected), exposed by the new `ready`. Fix: M and H take a command off the ring only after applying it, M publishing its status words first (`publish_summary` per command); every wait in the threaded tests capped with a named failure; AGENTS.md Miri lines under `timeout 600`. fw-core Miri line: 29 passed in 2 min 26 s
- [ ] Hardware re-run of #167 on this build (late_own split, (5) trigger latency, (6) relayed stop)
- [ ] EBB36+probe 1 511 B over budget (user: raise the exception to 94 % PROPOSED, or deeper fw-core size work)

Overruns (#167 profile b, 647 of 1.18 M ticks, four motors): the fast path alone reaches 461 (> 400 period) in plain moving ticks (segment-start ticks max 437), typical 138; the chore adds up to 239 (thermal) / 171 (credits). So an overrun is a long fast path (likely ticks emitting step bursts on all four motors: `step::emit` busy-waits setup/pulse times per slot) plus a chore, or the fast path alone. Options: (1) skip/defer the chore when the fast path ran past a threshold (chores tolerate a tick's delay; cheap); (2) take the step pulse waits out of the tick (timer/DMA-driven pulses, `docs/step-timing-proposal.md`). Confirm which ticks with a `tick-profile` bench build first.



## Status note (stale-beans audit 2026-11-30)

Steps 1-3 are built (interrupt priorities, MotionCore/HouseCore/LinkCore split, MotionCtx owned by SysTick and LinkCtx in thread mode; hardware gates #155, #158, #159, #167 owed, #158 first gate passed). Not being worked on now. Remains: step 4 (housekeeping in its own interrupt, only after #167), the EBB36 CAN+probe image still over its flash budget (user decision: raise the exception to 94 percent, or deeper size work), the optional masked-stretch instrument, and the hardware re-run of #167.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 155 (ksk-510v, todo)
- hwtest 158 (ksk-0a8s, todo)
- hwtest 159 (ksk-86dy, todo)
- hwtest 167 (ksk-rn65, todo)
