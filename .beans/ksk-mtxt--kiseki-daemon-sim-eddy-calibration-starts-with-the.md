---
# ksk-mtxt
title: 'kiseki-daemon --sim: eddy calibration starts with the nozzle mid-axis (about 120 mm above the bed)'
status: todo
type: task
created_at: 2026-12-02T22:14:45Z
updated_at: 2026-12-02T22:14:45Z
---

Found walking #/calibration (ksk-z7rn) against kiseki-daemon --sim on ender3-skr-mini-test-fixture: SimOptions::start defaults to mid-travel, so the probe reads FAR after start and reaching the bed needs about 120 mm of jogs and six jog-budget resets. Option: a --sim start height (or start Z near the bed when the config has an eddy probe) so the procedure can be tried as on a printer. Simulator only.
