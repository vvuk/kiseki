---
# ksk-s4w3
title: 'Binaries slice 6: remove the standalone kiseki-cli --config path'
status: in-progress
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-04T00:24:56Z
parent: ksk-jlr9
blocked_by:
    - ksk-mtl4
    - ksk-ljpg
---

docs/binaries-proposal.md slice 6. GATED: only after the daemon hwtests (epic ksk-esyi, hwtests 196 to 201) pass on hardware (user decision 2026-12-03), unless keeping it becomes harder than removing it.


**Gate narrowed (user decision 2026-12-03):** hwtests 196 to 201 are all completed (session 2026-12-03); the user asked to start this slice without waiting for the rest of epic ksk-esyi. Hwtests 224 and 228 are written against the standalone `machine` session and are rewritten for the daemon in this slice.
