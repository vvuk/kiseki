---
# ksk-pylt
title: Heater hold summary in exec --file --stats / batch --stats
status: scrapped
type: feature
priority: normal
created_at: 2026-12-04T00:46:30Z
updated_at: 2026-12-04T01:41:07Z
parent: ksk-jlr9
---

Lost with slice 6 (ksk-s4w3): the standalone gcode printed a heater hold line per heater after a run (heater hotend: held 205.0 °C within ...). The one-shot and batch statistics print only the motion and device lines.

Waiting on it: hwtest 065 (ksk-xe5h).

## Reasons for Scrapping

Merged into ksk-5mvm ("Printer diagnostics in the state document", user decision 2026-12-03: the five gaps are built as one slice).
