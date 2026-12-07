---
# ksk-b3cn
title: 'Flaky test: kiseki-printer oneshot_bin a_first_sigint_cancels_with_130_a_second_halts_with_131 under load'
status: completed
type: bug
priority: normal
created_at: 2026-12-06T22:15:07Z
updated_at: 2026-12-07T01:20:42Z
---

Failed in cargo test-quick on the tune-distance fix round (machine load average about 90) at crates/kiseki-printer/tests/oneshot_bin.rs:390 (exit code of the two-SIGINT run is not 131), failed once more alone, then passed alone. Likely the second SIGINT arriving after the cancel has already ended the run under heavy load. Unrelated to the branch (small-print.gcode uses neither FORCE_MOVE nor STALLGUARD_TUNE).

## Summary of Changes

Cause, reproduced under 32 busy loops on 16 cores (3 of 6 runs failed),
two failure modes seen in the captured stderr:

1. Test race: the two `kill -INT` ran back to back as separate processes.
   signal-hook's iterator merges a repeat of a signal it has not read yet,
   so under load the two SIGINTs counted as one stop: a clean cancel, 130
   (stderr showed only "stopping cleanly").
2. Product gap: a second stop that arrived after `run_job` had returned
   130 (during the daemon shutdown) sent the emergency stop ("signal:
   emergency stop" on stderr) but the process still exited 130, against
   the documented "a second: emergency stop, exit 131".

Changes:

- `oneshot::exit_code_after_shutdown`: once the daemon has shut down, 130
  with two or more stops becomes 131; every other code stands. `main.rs`
  returns it from the one-shot path. Unit test
  `a_second_stop_during_the_shutdown_turns_130_into_131`.
- `tests/oneshot_bin.rs`: the two-stop case freezes the process with
  SIGSTOP, sends SIGINT and SIGTERM (two pending SIGINTs would merge in the
  kernel; the one-shot counts SIGTERM as SIGINT) and resumes it with
  SIGCONT, so both stops are pending together and the second is counted
  right after the first (very likely 131, not guaranteed: the signal thread
  still handles them in turn; the doc comment says what a 130 would mean). It also asserts both stderr lines ("stopping cleanly",
  "emergency stop"); the one-stop case asserts no emergency stop.

After the fix: 12 of 12 runs passed under the same load.

Review fix round (~/proj/kiseki-docs/reviews/ksk-b3cn-review.md):

- Finding 1 (the two-stop test cannot catch a broken halt path): confirmed
  by mutation (the `estop()` call at the second stop removed, the test still
  passed), not fixed: on the two-stop path the one-shot exits from
  `health()` without printing anything the core produces (no job end line,
  no machine state; core events are not printed by the one-shot; no test
  hook counts `SignalEstop`). Making the halt observable needs new output
  or a hook; follow-up task ksk-zmla. The test's doc comment states the
  limit.
- Finding 2: the test's doc comment reworded (very likely, not certain).
- Finding 3: follow-up bug ksk-07js (two quick SIGINTs can merge in
  signal-hook; no end-to-end two-SIGINT test).
- Findings 4 and 5: `exit_code_after_shutdown` doc comment says 131 means
  two stops counted; one sentence in `docs/binaries-proposal.md` as built
  and a clause in the user guide exit-code table (06-running-a-print).
