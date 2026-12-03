---
# ksk-gkco
title: machine.abort does not end an idle console dwell (G4)
status: todo
type: bug
created_at: 2026-12-03T19:01:26Z
updated_at: 2026-12-03T19:01:26Z
parent: ksk-jlr9
---

Found in binaries slice 1/2 (ksk-ifx4, ksk-ljpg). `Machine::abort` is only acted on by the queue engine while it is active (`eng.active() && abort`, crates/kiseki-machine/src/queue.rs, the abort check in the engine step); a G4 queued while the queue is idle becomes `idle_until` (no window, no run), so the abort flag is never looked at and `wait_idle` waits the dwell out. `docs/daemon-proposal.md` section 14 (table 'Abort, cancel and the emergency stop') documents this as intended: 'a dwell (G4): not ended: runs to its end'. Effect: the first SIGINT/SIGTERM of a one-shot `exec` (or `exec --file`) during a long idle G4 takes effect only when the dwell ends (the second signal estops at once). A G4 inside a run (moves around it in the window) is ended, because the engine is active and the abort faults the machine.

Possible fix (a design change, so not done in slice 2): in the engine step, an abort while `idle_until` is set ends the dwell without a fault (nothing moves), drops the pending items like a stop request and makes `wait_idle` return an 'aborted' error so the console line is answered cancelled; then update section 14's table and the slice-1/2 notes in docs/binaries-proposal.md. Needs a user decision whether an abort of an idle dwell should fault (as an aborted move does) or not.

- [ ] decide fault vs no fault
- [ ] engine change + virtual-time test (exec G4 S600 + first stop ends in < 1 s)
- [ ] docs
