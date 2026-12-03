---
# ksk-gkco
title: machine.abort does not end an idle console dwell (G4)
status: completed
type: bug
priority: normal
created_at: 2026-12-03T19:01:26Z
updated_at: 2026-12-03T19:26:44Z
parent: ksk-jlr9
---

Found in binaries slice 1/2 (ksk-ifx4, ksk-ljpg). `Machine::abort` is only acted on by the queue engine while it is active (`eng.active() && abort`, crates/kiseki-machine/src/queue.rs, the abort check in the engine step); a G4 queued while the queue is idle becomes `idle_until` (no window, no run), so the abort flag is never looked at and `wait_idle` waits the dwell out. `docs/daemon-proposal.md` section 14 (table 'Abort, cancel and the emergency stop') documents this as intended: 'a dwell (G4): not ended: runs to its end'. Effect: the first SIGINT/SIGTERM of a one-shot `exec` (or `exec --file`) during a long idle G4 takes effect only when the dwell ends (the second signal estops at once). A G4 inside a run (moves around it in the window) is ended, because the engine is active and the abort faults the machine.

Possible fix (a design change, so not done in slice 2): in the engine step, an abort while `idle_until` is set ends the dwell without a fault (nothing moves), drops the pending items like a stop request and makes `wait_idle` return an 'aborted' error so the console line is answered cancelled; then update section 14's table and the slice-1/2 notes in docs/binaries-proposal.md. Needs a user decision whether an abort of an idle dwell should fault (as an aborted move does) or not.

- [x] decide fault vs no fault (user 2026-12-03: no fault)
- [x] engine change + virtual-time test (exec G4 S600 + first stop ends in < 1 s)
- [x] docs

## Summary of Changes

User decision 2026-12-03: no fault. `kiseki-machine` queue engine: an abort while an idle dwell (`idle_until`, nothing active) is waited out ends it, drops what is queued behind it as a stop request does (`queue_stop`, message "dwell ended: aborted; ..."), the machine stays Ready. `queue_dwell` now clears a stale abort flag when the queue is idle (as `queue_move`). Daemon: the wait of a console line or batch ended while the `aborted` mark is set (machine not faulted) is answered `cancelled`. Tests: `control.rs` `abort_ends_an_idle_console_dwell_without_a_fault`, `abort_of_a_batch_dwell_drops_what_follows`; `oneshot.rs` `a_first_stop_ends_an_exec_dwell_promptly` (exit 130 in < 7 s of a 600 s dwell). Docs: daemon-proposal section 14 table and `machine.abort` row, binaries-proposal slice 1/2 notes, user guide daemon page, decisions row. No hardware-dependent claim (host-only change): no hwtest bean.
