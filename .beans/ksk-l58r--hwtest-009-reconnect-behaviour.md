---
# ksk-l58r
title: "hwtest 009: Reconnect behaviour"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 9 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 9" or "#9" mean this bean).

Implementation: blt-afx2

- [ ] **Closes:** blt-afx2 (session handling: `new_session` on DTR change and
  on USB disconnect).
- **Do:** (a) run `identify` twice in a row (port reopened); (b) unplug USB
  for 5 s, replug (board powered from 12/24 V so it keeps running), run
  `identify` and `clock`; (c) with USB power only, unplug/replug (reboot) and
  run `identify`.
- **Expected:** every command succeeds on the first try; no stale reply from
  a previous session. Log shows `USB disconnected` / `USB configured` for (b).
  For (b) the device clock keeps counting (no reset: `clock` tick keeps
  growing), for (c) it restarts near 0.
