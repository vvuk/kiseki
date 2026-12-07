---
# ksk-m1vw
title: Object model follow-ups from the ehyq/ibis review
status: todo
type: task
priority: normal
created_at: 2026-12-07T22:36:08Z
updated_at: 2026-12-07T22:57:23Z
parent: ksk-htax
---

Findings of ~/proj/kiseki-docs/reviews/ksk-ehyq-ibis-review.md (review of ksk-ehyq and ksk-ibis/25ga/i1pg, landed 2026-12-07 with these as follow-ups; none blocking, all minor).

- [ ] M1: Resonance section shows store.error when ObjectStore is refused past its retries (as eddy.svelte.ts does), instead of only 'Waiting for the daemon's state.'; one view test
- [ ] M2: kiseki-printer run (oneshot.rs): a refused objects.subscribe does not fall back to state.get as the comment and proposal claim; poll state.get on each POLL timeout (heaters, missed_final) or end the run with an error; fix the comment
- [ ] M3: test that run follows object deltas (a heater temperature rises across progress lines of the heated job; ignoring deltas passes all 14 oneshot tests today); unit test of missed_final
- [ ] M4: docs/handoff/ksk-ehyq.md: non-urgent fields are coalesced to STATE_INTERVAL (250 ms), not one delta per change; a short command can leave no delta
- [ ] M5: stale 'state topic' sentences: docs/eddy-calibration-daemon-proposal.md:148-150, docs/binaries-proposal.md:118
- [ ] N3: console replay budget comment in core.rs ignores the 500-event replay of the same subscribe; bound an event's message or count both
- [ ] N1 (decided by the user 2026-12-07): resonance.apply of one axis is harmless to a passed check of the other axis (it no longer discards it); apply of the same axis, config.reload and every other command still discard it. Web test for both cases
