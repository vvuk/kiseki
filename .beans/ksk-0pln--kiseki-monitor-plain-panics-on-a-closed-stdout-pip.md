---
# ksk-0pln
title: kiseki-monitor --plain panics on a closed stdout pipe
status: todo
type: bug
created_at: 2026-12-03T21:41:43Z
updated_at: 2026-12-03T21:41:43Z
---

Found while updating docs/user (ksk-bs0s): `kiseki-monitor --replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 20 --plain | head -2` panics with 'failed printing to stdout: Broken pipe' (println! on a closed pipe). kiseki-printer already avoids this with its outln! macro; the monitor should end quietly instead.
