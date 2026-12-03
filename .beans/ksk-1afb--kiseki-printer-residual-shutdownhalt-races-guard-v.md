---
# ksk-1afb
title: 'kiseki-printer: residual shutdown/halt races (guard vs shutdown, panic inside halt, sim watcher wake)'
status: todo
type: bug
priority: low
created_at: 2026-12-03T21:04:40Z
updated_at: 2026-12-03T21:04:40Z
parent: ksk-jlr9
---

## From delta review 2 of the binaries branch (findings 3 and 4)

1. A daemon thread's own `FatalGuard` halt can still run concurrently with the main thread's `daemon.shutdown()` (`Shared::fatal` takes `live`, then the machine's `halt`). EXIT_STATE serialises only the `fatal-watch` watcher against the shutdown; the abort seen under load came from the watcher path, now excluded. The guard path was not shown to collide but was not tested under load. Worst case: process abort, no host halt, heaters on until the device host-loss timeout (unchanged from before). Fix direction: a test injecting a daemon-thread panic while `shutdown()` runs; serialise the guard halt with the shutdown if it collides.
2. A panic inside the halt (`fail_exit_now` -> `DaemonHandle::fatal` panics on the watcher): EXIT_STATE stays FAILING, the main thread parks in `begin_shutdown`/`fail_exit`, the already started 3 s exit timer exits 70; the halt may be partial. Same bound as a hung halt.
3. In `--sim` virtual time the watcher's 20 ms sleep needs the world to advance; a wedged non-daemon participant can keep it from waking, and the timer then exits without a halt (simulator only, nothing energised).

Evidence: reading of `crates/kiseki-printer/src/main.rs` (review of abae7234); no load or repeat runs. See `docs/binaries-proposal.md` section 23.
