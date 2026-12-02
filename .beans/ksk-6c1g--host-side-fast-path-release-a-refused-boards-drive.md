---
# ksk-6c1g
title: 'Host-side fast path: release a refused board''s drivers before dropping it'
status: scrapped
type: feature
created_at: 2026-12-02T04:01:37Z
updated_at: 2026-12-02T04:01:37Z
---

From ksk-qung. A refused board now releases at its host-loss timeout (device side). A fast path would have the host release it at once where the schema matches (id, previous-id, build hash, link kind refusals): a halt alone keeps drivers enabled, so it needs motor-enable false per motor (motor count from describe) or a new 'release all' request (wire change). Must not be mistaken for a fault the board raised on its own at the next bring-up. Optional: the device-side bound already holds.

## Reasons for Scrapping

Re-scoped by the ksk-qung fix round. A board refused in pass 1 (id,
previous id, schema or build hash, link kind) stays untouched by design:
its schema may be unknown or its identity wrong, and the device-side rule
(identify and describe do not restart the timer) releases it at its
timeout. The case where a host-side release is possible and matters, a
bring-up failing after pass 1 with boards already started, is now handled:
every started board is halted, its heaters set off and its motors
released before the bring-up returns (`Machine::connect_with`,
`docs/protocol.md` "Host-loss watchdog"). Nothing is left for this bean.
