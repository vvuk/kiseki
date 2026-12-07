---
# ksk-74xx
title: 'Flaky under load: realtime::real_time_home_and_move_over_ptys'
status: todo
type: bug
priority: low
created_at: 2026-12-01T05:43:26Z
updated_at: 2026-12-07T06:05:01Z
---

kiseki-machine --features sim test realtime::real_time_home_and_move_over_ptys (real time over ptys) failed once in a full run while other agents' test runs loaded the machine (burstlimit review, 2026-11-30); alone it passed (14 s). Real-time, load-sensitive; not chased. If it recurs: find the wait or timeout that a loaded machine overruns and give it a margin or move the test to virtual time.

- [ ] reproduce under load (only when chasing this) and fix or widen the bound

2026-12-01: realtime::real_time_home_and_move_over_ptys (kiseki-machine --features sim) failed once inside a full-crate run during the daemon2b fix round and passed alone.

2026-12-02 (flash2 fix round, a specific-flake investigation under load):
- `kiseki-flash::pty ctrl_c_during_the_write_lets_it_finish_and_skips_the_reset`
  lost the tool's last line. Cause: the test's pty reader uses serialport's
  `read`, which polls first and treats `POLLIN|POLLHUP` (the tool wrote its
  last line and exited before the reader polled) as an error without
  reading; the reader then stopped with the tail still in the master's
  buffer. Not a tool bug (stdout is line-buffered and flushed). Fixed in
  the test: on that error the reader drains the master with plain reads
  (data, then EIO) and its bound is a 120 s deadline instead of 600 reads.
- `kiseki-host::triggered_links pty_clock_sample_timestamps_are_tighter_than_caller_side`
  compared the minima of two separate sets of exchanges, which scheduling
  noise can invert. Now paired: each exchange is stamped by the caller
  around `clock_sample`, and the reader-side stamps must lie inside that
  interval (a property of the code, independent of load).
- Five runs of both binaries under 16 busy loops on 16 cores: both tests
  passed 5/5; under that load `triggered_links`
  `pty_stalled_motor_link_does_not_delay_the_healthy_one` failed 4/5 and
  `pty_to_pty_clean_trigger` 3/5 (real-time latency bounds; not chased).
  Five runs under 8 busy loops: all 20 tests passed 5/5.
- Remaining todo: `realtime::real_time_home_and_move_over_ptys` and the two
  triggered_links latency tests above under heavy load.

2026-12-06 (exclude-object landing gate, load average 16-20 from other workspaces): kiseki-printer::real_device the_daemon_drives_a_device_over_a_serial_link_through_loss_and_return failed once in the full cargo test-gate run (failure output not captured); passed alone twice (22.5 s) and in a second full gate run (1948/1948) on the same commit.

2026-12-06 (job-identifier landing gate, load average about 55): kiseki-host relay::tests::a_blocked_link_does_not_delay_the_stop_to_another failed once in the full cargo test-gate run (relay.rs:1272, "healthy link waited 5.996673ms"), 1988 of 1989 otherwise passed; passed alone. Seen once before the same day in a review run at load 61-74. A real-time latency bound; the test is not in the nextest realtime group. Branch landed: it does not touch kiseki-host.

2026-12-06 (exclude-object web slice landing gate; the branch has no Rust change): two failures in the full cargo test-gate run, both passed alone. (1) kiseki-host relay::tests::a_blocked_link_does_not_delay_the_stop_to_another, relay.rs:1272, "healthy link waited 5.262524ms": third occurrence today, second in a landing gate; it is not in the nextest realtime group. (2) kiseki-printer oneshot_bin a_first_sigint_cancels_with_130_a_second_halts_with_131, oneshot_bin.rs:390: exit status 130 where 131 was expected (the job had already reached cancelled before the second SIGINT arrived).

2026-12-06 (ksk-805c): pty_to_pty_clean_trigger, pty_stalled_motor_link_does_not_delay_the_healthy_one, relay::tests::a_blocked_link_does_not_delay_the_stop_to_another, the kiseki-machine realtime binary and kiseki-printer real_device now run only in the serial step `cargo test-realtime` (nextest profile `realtime`, one test thread, run on its own after `cargo test-gate`), no longer in either parallel run. Still open: making the bounds themselves load-independent; until then a failure in the serial step on a quiet machine is a real failure. (oneshot_bin a_first_sigint_cancels_with_130_a_second_halts_with_131 is not moved: ksk-b3cn.)

2026-12-06 (ksk-dq4h landing gate): `relay::tests::a_blocked_link_does_not_delay_the_stop_to_another` failed in `cargo test-realtime` run alone after the gate (relay.rs:1273, "healthy link waited 5.822207ms", 5 of 6 passed; load average 51 before the run); passed when run once alone (load 35). The branch does not touch relay.rs.
