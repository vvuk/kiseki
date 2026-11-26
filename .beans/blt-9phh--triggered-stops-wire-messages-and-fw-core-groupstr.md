---
# blt-9phh
title: 'Triggered stops: wire messages and fw-core groups/triggers/keepalive'
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:05:19Z
updated_at: 2026-11-26T19:18:57Z
parent: blt-fy93
---

Part of blt-fy93 (see docs/triggered-stops.md).


## Summary of Changes
Protocol 4: GroupRef, GroupJoin, TriggerArm/TriggerCondition::Digital, DisarmAck, Triggered, GroupStopped, StopCause; endpoints group/join, trigger/arm, group/disarm; topics trigger/fired, trigger/alive, group/ended (out) and group/stop, group/alive (in); Capabilities inputs/groups; EnqueueError::GroupStopped; FaultSource::Group; FaultCode::KeepaliveLost. Schema file gains topics_in. fw-core: groups.rs slots (MAX_GROUPS=2), Pins::input_count/read_input defaults, run_groups after motion samples, idempotent stops, keepalive expiry fault, halt disarms, reports retried. 13 unit tests in tests_groups.rs.
