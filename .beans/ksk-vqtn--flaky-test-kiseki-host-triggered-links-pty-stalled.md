---
# ksk-vqtn
title: 'Flaky test: kiseki-host triggered_links pty_stalled_motor_link_does_not_delay_the_healthy_one failed once in the bed-probing landing gate'
status: todo
type: bug
created_at: 2026-12-07T01:10:21Z
updated_at: 2026-12-07T01:10:21Z
---

Test: `kiseki-host::triggered_links pty_stalled_motor_link_does_not_delay_the_healthy_one`.

Failed once (2026-12-06) in the first landing gate of the bed-probing chain (bed-probing-design, bed-probe-a, bed-probe-b), a full parallel `cargo test-gate` run (2026 tests, 2025 passed). The chain touches nothing in kiseki-host, kiseki-link or kiseki-time. Passed alone, and passed in the second full `cargo test-gate` run on the re-rebased chain (1.5 s in the full run, 1.46 s alone). The failure output was not kept (only the test name and the 1.561 s duration were recorded). Same test as the sightings in ksk-g92r; find the real-time dependence and make it deterministic (iteration-capped wait, or virtual time).
