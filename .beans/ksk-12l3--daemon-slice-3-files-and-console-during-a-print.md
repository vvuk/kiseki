---
# ksk-12l3
title: 'Daemon slice 3: files and console during a print'
status: todo
type: feature
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-11-30T22:18:01Z
parent: ksk-a7ay
---

docs/daemon-proposal.md section 9 slice 3. Upload (PUT /api/files/NAME, temporary name then rename, size cap) and files.delete; job journal (<data>/job.json) and the 'interrupted' last_job after a daemon restart (reported, never resumed: decision 6); Job line injection so console lines run between job lines and while paused (decision 7; kiseki-gcode job runner change); immediate heater and fan changes during a print; web: files and console during a print.
