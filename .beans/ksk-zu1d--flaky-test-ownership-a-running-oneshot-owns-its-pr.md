---
# ksk-zu1d
title: 'Flaky test: ownership a_running_oneshot_owns_its_printer_until_it_ends ("the owner exited")'
status: completed
type: bug
created_at: 2026-12-04T02:20:24Z
updated_at: 2026-12-04T02:20:24Z
parent: ksk-jlr9
---

`crates/kiseki-printer/tests/ownership.rs` `a_running_oneshot_owns_its_printer_until_it_ends` (added by slice 6, ksk-s4w3) fails with "the owner exited" in about half of the full `cargo test-gate` runs on `main` (3 of 6) and passes alone; seen at the landing gate of ksk-5mvm, 2026-12-03 (`diag-gate-report.md`). Find whether the test or the one-shot is at fault (the owner one-shot ending early under load would be a product bug) and fix it; no retry loop as the fix.

## Summary of Changes

Cause: a test race, not a product fault. The test started the owner
one-shot and at once began probing with a second `kiseki-printer exec
M114` one-shot. Under parallel load the probe sometimes reached the
device lock before the owner did; the owner was then refused, as the
lock is meant to do, and exited 3 ("bring-up failed: ... in use by
another Kiseki process (pid N, kiseki-printer)", N being the probe's
pid; captured from the owner's stderr). Shared names, bring-up timeouts
and the slow list were ruled out by that stderr.

Fix (`crates/kiseki-printer/tests/ownership.rs`): no contender starts
until the owner holds its lock, observed by the lock file naming the
owner's pid (`pid N,`, written only after the flock is taken); then one
probe one-shot and the device tool must be refused. The owner's stderr
now goes to a file and is shown if it exits early. Sibling tests already
gate on observed events (daemon A idle before B, the test process
holding the lock itself); unchanged.

Evidence: `cargo nextest run --profile gate -p kiseki-printer -p
kiseki-cli` (the ownership binary under parallel load) failed 4 of 7
runs before the fix and passed 6 of 6 after.
