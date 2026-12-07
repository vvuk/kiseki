---
# ksk-qgcu
title: 'Resonance slice 6: web section on the calibration page'
status: in-progress
type: task
priority: normal
created_at: 2026-12-07T19:46:06Z
updated_at: 2026-12-07T19:46:13Z
parent: ksk-2xzs
---

Slice 6 of docs/resonance-measurement-proposal.md (sections 3.6 'What the user sees', 3.8 web row): a 'Resonance' section on #/calibration over resonance.check/.measure/.last/.apply: check, measure X/Y (daemon-owned, survives reload), the plot (uPlot), the candidate table, copy config text, apply now. No daemon/API change.

- [x] section, view and plot (web/src/lib/calibration)
- [x] tests against recorded --sim exchanges
- [x] looked at against a --sim daemon
- [ ] docs: user guide, proposal as built, status, web README, AGENTS.md row
- [ ] slice 5 size figure tidy-up
- [ ] handoff docs/handoff/ksk-2xzs-slice6.md
