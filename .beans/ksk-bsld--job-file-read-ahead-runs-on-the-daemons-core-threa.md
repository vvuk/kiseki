---
# ksk-bsld
title: 'Job file read-ahead runs on the daemon''s core thread: measure and trim its cost'
status: todo
type: task
priority: low
created_at: 2026-12-06T20:13:29Z
updated_at: 2026-12-06T20:13:29Z
---

Review note of ksk-213c: `Job::open` runs `parse_line` on every G/M line of the file inside `job.start` on the daemon's core thread (`crates/kiseki-printer/src/core.rs`). Measured on a desktop in a debug build: 2,000,000 realistic slicer lines take 1.8 s for the scan alone; release on the target host (CM5) not measured. No optimisation now. Do: measure on the CM5 in release; if it matters, add a cheap pre-filter (skip G0/G1 lines without an E word) or scan off the core thread.
