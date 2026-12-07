---
# ksk-zmla
title: 'One-shot second stop: no test proves the emergency stop is carried out'
status: todo
type: task
created_at: 2026-12-07T01:29:56Z
updated_at: 2026-12-07T01:29:56Z
---

The two-stop test in crates/kiseki-printer/tests/oneshot_bin.rs (a_first_sigint_cancels_with_130_a_second_halts_with_131) passes with the estop() call at the second stop removed from crates/kiseki-printer/src/main.rs (oneshot_signal): shown by mutation on 2026-12-06, review finding 1 of ksk-b3cn (~/proj/kiseki-docs/reviews/ksk-b3cn-review.md). It asserts only the exit code 131 and the 'signal: emergency stop' line, both of which come from the stop count and are produced before the halt is sent.

On the 131 path the one-shot prints nothing from the core: health() returns before the job end line, the machine state is not printed, core events are not printed by the one-shot, and no test hook counts SignalEstop handled.

Options:
- print the job end line or the machine state on the 131 path, and assert the halted state / estop reason in the test;
- a test hook (feature test-hooks) counting SignalEstop handled by the core, and assert it.

Safety-relevant: this is the user's emergency stop in one-shot mode.

- [ ] make the halt observable (output or test hook)
- [ ] the two-stop test asserts it; verify by mutation that removing estop() fails it
