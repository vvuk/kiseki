---
# ksk-xcim
title: 'Filament runout sensor: switch input that pauses the job'
status: todo
type: feature
created_at: 2026-12-06T17:35:04Z
updated_at: 2026-12-06T17:35:04Z
---

Feature-parity gap found 2026-12-06 (no bean existed). A switch on a board input reports filament present or absent; when it goes absent during a print job the job pauses (and can run configured commands); an insert can run commands too. State visible in the state document, the clients and the web control page; enable/disable at run time.

Depends on job pause with park and retract (ksk-qdwo) for a useful pause. A motion (encoder) sensor that detects a jam by comparing pulses with extruder travel is a later step.

- [ ] design: config node, device-side input report (existing input/endstop reporting or a new topic), debounce, behaviour outside a job
- [ ] simulator: sensor on the simulated printer, job pauses on runout
- [ ] API, CLI and web state
- [ ] docs/config.md, user guide
- [ ] hwtest bean
