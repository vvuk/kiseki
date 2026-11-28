---
# ksk-15u4
title: Per-board defmt level default (off on EBB36)
status: todo
type: task
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-11-28T08:14:50Z
parent: ksk-3nj3
---

DEFMT_LOG=off saves ~13.2K on EBB36. Status LED on PA13 (SWD) means RTT is unusable there anyway. Add a per-board default in build.rs (off or warn), overridable by env.
