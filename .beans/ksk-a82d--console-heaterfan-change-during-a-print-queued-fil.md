---
# ksk-a82d
title: 'Console heater/fan change during a print: queued file targets still override it'
status: todo
type: feature
created_at: 2026-12-02T04:27:50Z
updated_at: 2026-12-02T04:27:50Z
---

Daemon slice 3b (docs/daemon-proposal.md section 16): a console M104/M106 during a print acts at once, but a target the job file queued before the console line (up to ~2 s of motion ahead) still applies when print time reaches it. Option: drop or skip queued thermal actions for that heater/fan older than the console change. Also consider: SET_PRESSURE_ADVANCE/M900 from the console during a print, parking and filament moves while paused (both refused today).
