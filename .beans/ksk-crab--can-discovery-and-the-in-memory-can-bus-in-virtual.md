---
# ksk-crab
title: CAN discovery and the in-memory CAN bus in virtual time
status: completed
type: task
priority: low
created_at: 2026-11-27T07:57:37Z
updated_at: 2026-11-27T08:23:17Z
---

kiseki_link::membus and the discovery tests (kiseki-host/tests/can_discovery.rs, kiseki-machine/tests/identity.rs) run in real time; correctness does not depend on timing (only existing prefixes are queried; missed replies are found by the next round), but a virtual-time bus (kiseki_time World, like vlink) would make them deterministic and fast. Do after the virtual-time scheduler milestones (blt-7rlb).

## Summary of Changes

`kiseki_link::membus::MemCanBus` takes a clock: in a virtual world every
delivery is a world event (seeded latency and jitter, order kept per
receiver), devices are woken by a delivery hook
(`kiseki_sim::spawn_can_virtual`), and a fault hook decides per frame and
receiver whether it arrives (loss injection). All discovery tests
(kiseki-host `tests/can_discovery.rs`, kiseki-machine `tests/identity.rs`,
the CLI `devices --sim-bus`) run in virtual time; discovery waits go
through the bus clock.
