---
# blt-vivb
title: 'Triggered stops: review fixes (lost stop, error-path stop, arming rules, clock quality)'
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:41:30Z
updated_at: 2026-11-26T19:41:30Z
---

Review of blt-fy93 found: lost relayed stop not caught (F1), error exits leaving motors moving (F2), flaky clock assert (F3), stale same-(group,seq) slot (F4), unvalidated tick params (F5), clock quality unreported (F6), plus notes N1-N6.

## Summary of Changes
Protocol 5 (schema 0xc11df480b9691276). Device: fired sensor repeats Triggered instead of alive; disarm while moving stops; start gate GroupNotArmed until first keepalive / local trigger; keepalive deadline from first alive; trigger wins over expiry in the same tick; GroupBusy/MotorBusy/MotorInOtherGroup (incl. stopped) refusals; fresh join resets a leftover slot; BadParameter for tick params >= 2^31 and alive < 1 ms. Host: hub resends stop every 5 ms until group/ended, never forwards alive after the trigger, Arc<Route> prebuilt messages; run validates keepalive, re-syncs/refuses poor clocks (ClockPolicy), waits for first relayed alive, stops members before disarm on error with a drop guard, accepts GroupStopped only after seeing group/ended, BadStart is an error, StopUnconfirmed outcome, reference uncertainty in the report. MemLink delay precise. Tests: reviewer scratch tests ported (lost stops, error path, tick wrap, stale slot) plus poor-clock and parameter tests; e2e tests serialized and asserted against stated uncertainty. group/join renamed group/member (key collision). Bean blt-yumy for link asymmetry.
