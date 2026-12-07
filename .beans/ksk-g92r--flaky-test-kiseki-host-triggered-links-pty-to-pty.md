---
# ksk-g92r
title: 'Flaky test: kiseki-host triggered_links pty_to_pty_clean_trigger fails now and then in a full run'
status: todo
type: bug
priority: normal
created_at: 2026-12-04T21:19:32Z
updated_at: 2026-12-07T03:00:00Z
---

Failed once in a reviewer's cargo test-quick (2026-12-04, right after a /tmp disk-quota error) and once in a fixer's cargo test-quick the same day; passed when rerun alone both times, and passed in three landing-gate runs. A pty timing test; neither branch touched kiseki-host. Find the real-time dependence and make it deterministic (iteration-capped wait, or virtual time).

Also seen (2026-12-04, landing gate of ksk-enc8, full parallel `cargo test-gate` run): `pty_stalled_motor_link_does_not_delay_the_healthy_one` in the same `triggered_links` binary failed once and passed when the binary was re-run on its own. That branch does not touch kiseki-host.

Again 2026-12-05 (landing gate of ksk-azro, fw/-only branch): `pty_stalled_motor_link_does_not_delay_the_healthy_one` failed at 1.5 s in the full `cargo test-gate`, passed alone in 1.45 s. Also 2026-12-05 (h723-window everyday run): `a_first_sigint_cancels_with_130_a_second_halts_with_131` failed once under load, passed twice after.

Again 2026-12-05 (landing gate of h723-window): `pty_stalled_motor_link_does_not_delay_the_healthy_one` failed in the full test-gate, passed alone.

Again 2026-12-06 (landing gate of ksk-w4zz, a branch that does not touch kiseki-host): `pty_to_pty_clean_trigger` failed at 0.805 s in the full `cargo test-gate` (1960 of 1961 passed), passed alone in 0.688 s; failure output not captured; machine load average at the time not recorded.

Again 2026-12-06 (third landing-gate run of ksk-w4zz, load average 54.5 before the run): `pty_to_pty_clean_trigger` failed at 0.775 s in the full `cargo test-gate` (1984 of 1985 passed) with `overshoot 7` panicking at crates/kiseki-host/tests/triggered_links.rs:477:9 (an overshoot assertion, so a timing bound exceeded under load); passed alone in 0.730 s. Output: kiseki-docs/reviews/ksk-w4zz-gate-failure.txt.


2026-12-06 (ksk-805c): pty_to_pty_clean_trigger, pty_stalled_motor_link_does_not_delay_the_healthy_one, relay::tests::a_blocked_link_does_not_delay_the_stop_to_another, the kiseki-machine realtime binary and kiseki-printer real_device now run only in the serial step `cargo test-realtime` (nextest profile `realtime`, one test thread, run on its own after `cargo test-gate`), no longer in either parallel run. Still open: making the bounds themselves load-independent; until then a failure in the serial step on a quiet machine is a real failure. (oneshot_bin a_first_sigint_cancels_with_130_a_second_halts_with_131 is not moved: ksk-b3cn.)

Again 2026-12-06 (review of ksk-d512, `cargo test-realtime` run alone, no lock wait, load average 27.9 before the run and 48.0 after): `pty_stalled_motor_link_does_not_delay_the_healthy_one` failed at 1.6 s (5 of 6 passed), passed when rerun alone at load 49.6 in 1.47 s; failure output not captured. This is the first failure seen inside the serial step: the step reduces the load sensitivity but does not remove it (the machine was loaded by other agents' gate runs, so by the rule in development.md this is not a quiet-machine failure).
