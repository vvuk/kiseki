---
# ksk-qgcu
title: 'Resonance slice 6: web section on the calibration page'
status: completed
type: task
priority: normal
created_at: 2026-12-07T19:46:06Z
updated_at: 2026-12-07T20:16:59Z
parent: ksk-2xzs
---

Slice 6 of docs/resonance-measurement-proposal.md (sections 3.6 'What the user sees', 3.8 web row): a 'Resonance' section on #/calibration over resonance.check/.measure/.last/.apply: check, measure X/Y (daemon-owned, survives reload), the plot (uPlot), the candidate table, copy config text, apply now. No daemon/API change.

- [x] section, view and plot (web/src/lib/calibration)
- [x] tests against recorded --sim exchanges
- [x] looked at against a --sim daemon
- [x] docs: user guide, proposal as built, status, web README, AGENTS.md row
- [x] slice 5 size figure tidy-up
- [x] handoff docs/handoff/ksk-2xzs-slice6.md

## Summary of Changes

- web/src/lib/calibration: ResonanceView (resonance.svelte.ts), Resonance.svelte, ResonancePlot.svelte + resonance-plot.ts; second procedure 'Resonance' on #/calibration. Check X/Y with a narrowing form (config cap shown and enforced), measure after a passing check of the same values, running measurement from queue.running with the daemon's progress lines and stops (machine.abort, estop), result per axis from resonance.last (modes, uPlot plot of the carried arrays with modes marked, candidate table with text pass marks, flagged/unresolved, latest-run-only, cleared), config text with copy, apply per candidate with the daemon's answer in full.
- Tests: resonance-view.test.ts (20), Resonance.test.ts (15, jsdom, uPlot mocked) against exchanges recorded from --sim daemons (web/scripts/record-resonance.mjs, resonance-recorded.json).
- Docs: proposal section 16 and status, user guide 06 'On the web page', dev 12 row, web/README, AGENTS.md row; slice 5 size figures corrected (114 600 of 116 736 on main); handoff docs/handoff/ksk-2xzs-slice6.md.
- Deferred: ksk-s1bm (fitted model curve: not in the API).

## Fix round 1

Review ksk-qgcu: a passed check is discarded when the machine changes or after 60 s and Measure sends its range and acceleration; cleared results are not shown as current; an earlier result is shown under a failed run without Apply; text number fields; connection-loss labels; plot gaps; copy message. Detail in docs/handoff/ksk-2xzs-slice6.md. Follow-up: ksk-ehyq.
