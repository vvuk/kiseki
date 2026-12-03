---
# ksk-z0tu
title: 'Logging delays the motion tick by up to 0.36 ms: logger without a critical section, or cut the periodic statistics lines'
status: completed
type: bug
priority: high
created_at: 2026-11-29T01:17:37Z
updated_at: 2026-12-02T12:00:00Z
---

Measured on the SKR Mini (2026-11-28): max SysTick entry lateness 2897 device ticks, attributed to site 'log' by the lateness instrumentation, every 10 s when the statistics lines are written. Delta review of ksk-2v2n, from the code: defmt-rtt masks interrupts (no BASEPRI on the G0) for the whole encode and copy of each line, so this happens with no probe attached too; non-blocking mode only removes the wait for buffer room.

- [x] Preferred: a custom defmt global logger that takes a thread-mode-only flag instead of a critical section (logging from interrupt context then needs its own answer: drop, or a separate small buffer). unsafe is allowed where necessary (user decision 2026-11-28).
- [x] Otherwise (not needed with the new logger; statistics lines kept, now cheap for SysTick): statistics lines short, only on change or on request, or compiled out by default; expose the counters to the host instead (ksk-7h4j).
- [x] Check every other log line that can be emitted while motors run.
- [ ] Hardware: max entry lateness with motors streaming stays under one motion tick.

## Progress (logger branch)

Own defmt global logger (`fw/kiseki-fw-stm32/src/logger.rs`, rules in
`fw/kiseki-fw-support/src/log_ring.rs`): busy gate instead of a critical
section per line, frame-atomic staging, drop count reported after the next
written line, panic takeover. Every log line checked: none inside the
device lock in thread mode; interrupt-context lines (tick overrun trip,
H723 ADC3 out of service, flood test) drop when busy. Hardware tests #153,
#154 owed.

Measured 2026-11-28 (first logger commit, SKR Mini, idle, probe attached):
max entry lateness 45-53 device ticks (was 2897), tick typical 62 max 199,
log lines dropped 0, probe-rs decodes normally. Still owed: #153 (b)
detached/reattached and (c) streaming, #154 flood.

Fix round (review): nested same-context lines dropped by a depth in the
gate; owner/panic decisions moved into `Gate` (`owned`, `finish`) and
tested through a Sim that mirrors the glue; panic message waits up to
200 x 1 ms for room, then discards the oldest unread lines; report is a
`println!` (every DEFMT_LOG level).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 153 (ksk-mdqk, todo)
- hwtest 154 (ksk-fmdb, todo)
