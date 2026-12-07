---
# ksk-d512
title: Machine-wide lock for the serial test step
status: completed
type: task
priority: normal
created_at: 2026-12-07T01:55:19Z
updated_at: 2026-12-07T03:00:00Z
---

Make cargo test-realtime (nextest profile realtime) run its tests one at a time across the whole machine, not only inside one nextest invocation: a nextest wrapper script holding a per-user flock for each test. Test infrastructure and docs only.

Related: ksk-805c (built the serial step), ksk-g92r, ksk-74xx.

- [x] wrapper script + nextest config (realtime profile only)
- [x] proofs: tests run, failure seen, mutual exclusion, list counts, test-quick
- [x] docs (development.md, nextest.toml comments, dev/10)

## Summary of Changes

- scripts/realtime-lock.sh: nextest run-wrapper; holds an exclusive flock on /tmp/kiseki-realtime-<uid>.lock for one test (flock -o: the test runs with the lock fd closed, so leaked children do not hold it); prints a line when it has to wait and when it gets the lock; gives up after 240 s (exit 75, says so, names fuser/lsof); flock missing or lock file not creatable: message, exit 1; the test's exit status passes through.
- .config/nextest.toml: nextest-version required 0.9.123 (table form of experimental), [experimental] wrapper-scripts = true, [scripts.wrapper.realtime-lock] (relative-to workspace-root, target-runner within-wrapper so the aarch64 remote runner still runs), profile.realtime scripts filter all() run-wrapper only, explicit slow-timeout 60 s x 5. default and gate untouched.
- Docs: development.md 'The machine-wide lock' (path and why, what a wait looks like, timeout reasoning, stuck holder, wrapper failures, what the lock does not do); dev/10 one clause. AGENTS.md and the agent role files unchanged (their 'on its own' wording still holds: the lock does not shield the step from other load).
- Proofs: step 6/6 passed with real durations; a temporary failing assertion in relay::tests::a_blocked_link_does_not_delay_the_stop_to_another was seen as FAIL under the wrapper (reverted); two concurrent steps from this workspace both passed 6/6 with the tests strictly alternating (each 'got the lock' at the other run's PASS); nextest list counts 1989/2011/6 unchanged from main, also while the lock was held; cargo test-quick 1989 passed.
- Fix round after review (kiseki-docs/reviews/ksk-d512-review.md), docs only: the lock holder is the `flock` process running the test, with how to get from it to the test and workspace; flock waiters are not served in order, so with three or more steps a test can run out of the 240 s (exit 75, "gave up", never a pass; rerun with fewer steps queued); a test exiting 75 itself is also reported as "gave up"; nextest 0.9.123 or newer at the install lines (development.md, AGENTS.md "Checks") and the printer-host archive section, which also needs `scripts/` and `flock` for the serial step. Flake occurrence from the review recorded in ksk-g92r.
