---
# ksk-805c
title: Serial step for the load-sensitive real-time tests
status: completed
type: task
priority: normal
created_at: 2026-12-07T00:59:57Z
updated_at: 2026-12-07T01:12:50Z
---

Tests with absolute wall-clock latency bounds fail in full parallel test-quick/test-gate runs on a loaded machine (ksk-g92r, ksk-74xx). Move them out of both parallel profiles into their own serial nextest profile and cargo alias, run after cargo test-gate at the landing gate and by tasks touching the real-time area. Test infrastructure and docs only.

- [x] nextest profile + cargo alias, default and gate exclude the set
- [x] docs/development.md, AGENTS.md, config comments
- [x] partition check with nextest list (three profiles)
- [x] notes on ksk-g92r and ksk-74xx

Related: ksk-g92r, ksk-74xx (left open: the bounds themselves are still load-dependent).

## Summary of Changes

- `.config/nextest.toml`: new profile `realtime` (the serial step, `test-threads = 1`) selecting the six load-sensitive tests (triggered_links pty_to_pty_clean_trigger and pty_stalled_motor_link_does_not_delay_the_healthy_one, kiseki-host relay::tests::a_blocked_link_does_not_delay_the_stop_to_another, kiseki-machine realtime (2), kiseki-printer real_device); `default` and `gate` both exclude them.
- `.cargo/config.toml`: alias `cargo test-realtime`.
- Docs: development.md (Checks, Two levels, Slow tests, Deliberately real time), AGENTS.md (one workflow rule, one command line), dev/10, dev/02; the role files in both .claude/agents/ and .opencode/agents/ (integrator gate step, the shared Tests and harness lines).
- Fix round (review ksk-805c-review.md): .opencode/agents/ updated to match; AGENTS.md gate sentence names the serial step; dev/10 group statement and `--profile realtime` hint; comments at the three kiseki-host tests matched by exact name; development.md: what to do when the serial step fails, ignored tests excluded from the partition wording; the realtime test-group override no longer names the kiseki-machine `realtime` and kiseki-printer `real_device` binaries (they run only in the serial step, which runs one test at a time by its own test-threads).
- Partition checked with `cargo nextest list`: everyday 1988, gate-only 22, serial 6; gate + serial = 2016 = the former gate count, no overlap.
