---
# ksk-t6c7
title: 'kiseki-time: Monitor::notify_all from a thread outside a virtual world (document as unsupported, or make it exact)'
status: todo
type: task
priority: low
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-11-30T22:18:01Z
---

Found while checking the daemon's bridge (ksk-7chf, crates/kiseki-daemon/tests/outside_wake.rs). A non-participant calling Monitor::notify_all on a virtual clock: the wake-up is delivered, but (1) at whatever virtual instant the world has reached (not deterministic), and (2) a wake that lands between the waiter's World::prepare and World::block leaves that wait's deadline event in the queue and State::timed one too high until the stale event fires (wake() clears wake_key before block() inserts the new one), which weakens the stall detector meanwhile. Nothing in the tree does this today (the daemon's server threads only push; the intake polls every 10 ms). Options: state in the kiseki-time docs that only participants may notify, and debug-assert it; or route outside wake-ups through World::schedule so they become ordinary events.
