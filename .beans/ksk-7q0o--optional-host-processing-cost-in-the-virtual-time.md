---
# ksk-7q0o
title: Optional host processing cost in the virtual-time model
status: todo
type: feature
created_at: 2026-11-27T08:08:33Z
updated_at: 2026-11-27T08:08:33Z
---

Virtual time makes the host infinitely fast (zero processing time), so 'host too slow to feed a stream', 'start lead too short because of real processing' and scheduling-dependent relay latency cannot occur in virtual tests (see docs/development.md, LIMITATION). Idea: an optional, off-by-default per-hop / per-request virtual cost (e.g. World::set_host_cost: each hand-off or each link send advances the sender's virtual time by a configurable or randomised amount), so tests can probe margins. Not a few lines: it needs a notion of per-participant local time or charging cost at block points, and a check that determinism holds. Real coverage today: the real-time pty tests and the ignored pty_relay_latency_distribution.
