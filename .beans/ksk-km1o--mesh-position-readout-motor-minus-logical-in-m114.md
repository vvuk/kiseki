---
# ksk-km1o
title: Mesh position readout (motor minus logical) in M114 or kiseki-cli
status: scrapped
type: feature
priority: normal
created_at: 2026-12-04T00:46:30Z
updated_at: 2026-12-04T01:41:07Z
parent: ksk-jlr9
---

Lost with slice 6 (ksk-s4w3): the standalone position printed the bed mesh readout (bed mesh at X,Y: logical Z, motor Z, motor - logical = mesh x fade; kiseki_gcode::format_mesh_readout). Neither M114 nor kiseki-cli prints it.

Waiting on it: hwtest 145 (ksk-dbrm, Do 3 and Expected 3) and hwtest 146 (ksk-0ctp).

## Reasons for Scrapping

Merged into ksk-5mvm ("Printer diagnostics in the state document", user decision 2026-12-03: the five gaps are built as one slice).
