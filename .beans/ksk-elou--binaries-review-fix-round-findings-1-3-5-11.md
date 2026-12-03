---
# ksk-elou
title: Binaries review fix round (findings 1, 3, 5-11)
status: completed
type: task
created_at: 2026-12-03T20:05:17Z
updated_at: 2026-12-03T20:05:17Z
parent: ksk-jlr9
---

Fix round on the binaries review (5 should-fix, 6 minor). Findings 2 and 4 wait for user decisions.

## Summary of Changes

- 1: one-shot output never panics (outln!/out!/errln! in kiseki-printer main, note! in kiseki-machine diagnostics); a panic on the one-shot's thread goes through halt + exit 70. Test oneshot_bin a_closed_stdout_and_stderr_end_by_the_shutdown_path.
- 3: hwtest 241, 089, 172, 083, 167 procedures name current tools.
- 5: hwtest 254 (ksk-8o6y) for the run-dwell split.
- 6: daemon re-raises the abort flag after each console/batch line when its mark is set; motion thread ends an idle dwell whose abort predates it. Hook inject_abort_in_window; two control tests.
- 7: dwell_from cleared when the skip request is taken, set after commit.
- 8: kiseki-cli batch refuses over 1 MiB before sending (exit 1).
- 9, 10: calibrate asks stop outside the machine lock, restores fan duty, refuses heater-linked fans; periph and thermal tests.
- 11: ksk-i0jg completed, proposal header, gaps.rs dir guard; two impl rows to PROPOSED.
- docs: binaries-proposal section 20, user guide page 9, decisions rows.
