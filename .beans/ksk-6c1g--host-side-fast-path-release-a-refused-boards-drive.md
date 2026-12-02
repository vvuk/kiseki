---
# ksk-6c1g
title: 'Host-side fast path: release a refused board''s drivers before dropping it'
status: todo
type: feature
created_at: 2026-12-02T04:01:37Z
updated_at: 2026-12-02T04:01:37Z
---

From ksk-qung. A refused board now releases at its host-loss timeout (device side). A fast path would have the host release it at once where the schema matches (id, previous-id, build hash, link kind refusals): a halt alone keeps drivers enabled, so it needs motor-enable false per motor (motor count from describe) or a new 'release all' request (wire change). Must not be mistaken for a fault the board raised on its own at the next bring-up. Optional: the device-side bound already holds.
