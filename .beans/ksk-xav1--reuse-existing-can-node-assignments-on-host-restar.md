---
# ksk-xav1
title: Reuse existing CAN node assignments on host restart
status: scrapped
type: feature
priority: low
created_at: 2026-11-27T08:23:11Z
updated_at: 2026-11-28T08:10:44Z
---

Bring-up always resets every node id and assigns afresh (user decision 2026-11-27). A restarted host could instead read the current assignments with the passive scan (probe by key) and keep them, so devices not in the config and a session of another tool are not disturbed. Needs care: stale framing counters on kept nodes, devices that rebooted.
