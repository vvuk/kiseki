---
# ksk-j7ql
title: 'Bed mesh: save/load to a file with named profiles'
status: todo
type: feature
created_at: 2026-11-28T18:23:43Z
updated_at: 2026-11-28T18:23:43Z
---

Follow-up of ksk-lddy. The mesh lives in memory for the session and is discarded on Z homing (PROPOSED). Store it next to the printer config (like the probe calibration file, git-ignored, written atomically) with named profiles, and decide how a loaded mesh relates to the current Z reference (reload only after homing at the same xy-position; refuse a profile made with another mesh config or probe offset).
