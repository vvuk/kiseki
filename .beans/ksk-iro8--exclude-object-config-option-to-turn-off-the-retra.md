---
# ksk-iro8
title: 'Exclude object: config option to turn off the retraction replay'
status: completed
type: task
priority: normal
created_at: 2026-12-06T21:49:44Z
updated_at: 2026-12-06T21:53:49Z
parent: ksk-nqp5
---

Printer config exclude-object { retraction-correction #false }

## Summary of Changes

Config node `exclude-object { retraction-correction #false }` (default #true): kiseki-config `exclude_object.rs`; `Interpreter::rejoin` skips the E-only replay (`b = 0`) when off, G10/G11 reconciliation kept. Tests `off_*` (kiseki-gcode) and `exclude_object_node` (kiseki-config). Docs: config.md, user 05, 07, proposal section 14 item 11. No wire, evaluator or firmware change; no daemon change.

## Fix round

Review finding: with `#false` only the changes inside the excluded object's markers are dropped; retraction changes after END (absorbed lines) and between excluded objects still replay (`Stretch::kept`, `track_outside`). Tests `off_retraction_after_end_still_replays` and others.
