---
# ksk-m1vw
title: Object model follow-ups from the ehyq/ibis review
status: completed
type: task
priority: normal
created_at: 2026-12-07T22:36:08Z
updated_at: 2026-12-07T22:57:23Z
parent: ksk-htax
---

Findings of ~/proj/kiseki-docs/reviews/ksk-ehyq-ibis-review.md (review of ksk-ehyq and ksk-ibis/25ga/i1pg, landed 2026-12-07 with these as follow-ups; none blocking, all minor).

- [x] M1: Resonance section shows store.error when ObjectStore is refused past its retries (as eddy.svelte.ts does), instead of only 'Waiting for the daemon's state.'; one view test
- [x] M2: kiseki-printer run (oneshot.rs): a refused objects.subscribe does not fall back to state.get as the comment and proposal claim; poll state.get on each POLL timeout (heaters, missed_final) or end the run with an error; fix the comment
- [x] M3: test that run follows object deltas (a heater temperature rises across progress lines of the heated job; ignoring deltas passes all 14 oneshot tests today); unit test of missed_final
- [x] M4: docs/handoff/ksk-ehyq.md: non-urgent fields are coalesced to STATE_INTERVAL (250 ms), not one delta per change; a short command can leave no delta
- [x] M5: stale 'state topic' sentences: docs/eddy-calibration-daemon-proposal.md:148-150, docs/binaries-proposal.md:118
- [x] N3: console replay budget comment in core.rs ignores the 500-event replay of the same subscribe; bound an event's message or count both
- [x] N1 (decided by the user 2026-12-07): resonance.apply of one axis is harmless to a passed check of the other axis (it no longer discards it); apply of the same axis, config.reload and every other command still discard it. Web test for both cases

## Summary of Changes

- M1: the Resonance section's blocked line shows the store's error ("The daemon refused the page's object subscription: ... If this stays, reload the page."), through a reactive copy. View test (Resonance.test.ts).
- M2: `run` after a refused `objects.subscribe` reads `state.get` on every turn of its loop (heaters, missed_final). `run_job_with` (doc hidden) lets a test refuse it.
- M3: the heated job's bed temperature must rise across progress lines (fails with deltas ignored, checked by mutation); the refused case; unit test of missed_final.
- M4, M5: handoff and the two proposals corrected.
- N3: event messages cut to 4 KiB (live and kept, ending "(truncated)"), kept event log capped at 256 KiB serialised; test subscribing event + console with both full.
- N1: resonance.apply discards the check of its own axis only, read from the daemon's apply event (any client) and from the page's own click. A refused apply of another client has no event and no visible axis, but changes no shaper, so nothing is discarded for it.

Simulator and in-process tests only; no hardware claim.

## Fix round

Review ksk-m1vw: F1 handoff sentence (the caller's delta is forced out before its answer), F2 test that only the state.get poll can end, F3 missed_final matches the job id, F4 the reload event says the outcome before the errors, F5 a reconnect clears the old refusal, F6 long comment line.
