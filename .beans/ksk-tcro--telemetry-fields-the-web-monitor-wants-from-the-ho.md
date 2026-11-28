---
# ksk-tcro
title: 'Telemetry: fields the web monitor wants from the host'
status: todo
type: feature
created_at: 2026-11-28T17:20:14Z
updated_at: 2026-11-28T17:20:14Z
---

Host-side additions for the web monitor (ksk-5pdk part 2), not made there because other work owned the host crates:
- [ ] hello: axis limits (min/max X, Y, Z from the config) so the toolhead view draws the bed outline.
- [ ] hello: per-device segment rate limit that applies to the device total (segments_per_s is compared with seg_rate_link_per_s; seg_rate_queue_per_s is per moving motor and is not drawn).
- [ ] snap: wall-clock time of the snapshot (recordings carry no date).
- [ ] snap: extruder speed / flow (only extruder_mm now).
- [ ] snap: which limit bounded the current move (planner), if cheap.
