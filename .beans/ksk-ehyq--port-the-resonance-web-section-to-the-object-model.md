---
# ksk-ehyq
title: Port the Resonance web section to the object model
status: completed
type: task
priority: normal
created_at: 2026-12-07T20:16:52Z
updated_at: 2026-12-07T20:42:45Z
parent: ksk-2xzs
---

The calibration page's Resonance section (web/src/lib/calibration/resonance.svelte.ts, Resonance.svelte) still reads the `state` topic and `state.get`; main's other web pages moved to the object model (ObjectStore, web/src/lib/api/objects.ts) before this section landed.

Bean ksk-ibis (retire the `state` topic, on main) must list this section as a remaining user until this port is done.

Fields of the state document it uses:

| field | used for |
|---|---|
| `session` | not `up`: drops a passed check, forgets cap, range, apply answers; a change re-reads `resonance.last` |
| `summary` | `printing`/`paused`: blocks check, measure, apply and drops a check; header chip; "No machine: the daemon is ..."; a change re-reads `resonance.last` |
| `machine` (present or null) | "No machine", dropping a check |
| `machine.state` | must start `ready` for check and measure; drops a check; header chip and blocked sentence; a change re-reads `resonance.last` |
| `machine.homed` | "X is not homed"; a change drops a check |
| `machine.position` | a change drops a check |
| `queue.running` | `resonance.measure`: the running card, blocking; any command but `resonance.check`/`eddy.status` drops a check, and its end re-reads `resonance.last` |

It also subscribes `event` (progress lines; reload and session-end events) and `console` (G-code drops a check), which the object model does not replace. Keep those and the queue.running trigger: a position that changes and returns between two updates is seen only by them.

- [x] Read the fields above through ObjectStore
- [x] Adapt resonance-kit.ts and the two test files to the current testkit
- [x] Take this section off ksk-ibis's list of users

## Summary of Changes

The section reads the objects daemon, machine and toolhead through ObjectStore; it no longer subscribes to the state topic or calls state.get (event and console topics kept). Every field had an exact equivalent. Test kit ported, three tests added, one request-list assertion renamed. Handoff: docs/handoff/ksk-ehyq.md.
