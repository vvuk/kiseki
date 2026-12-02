---
# ksk-z68b
title: Daemon latch race test and recover reason leftovers
status: todo
type: task
created_at: 2026-12-02T05:12:15Z
updated_at: 2026-12-02T05:12:15Z
parent: ksk-a7ay
---

Minor leftovers from the final delta review of the daemon slice 3a/3b chain (review file: daemon3-final-delta-review.md, findings 1, 2 and note 5). Nothing here is a safety defect; the latch itself is correct in every order checked.

- [ ] Finding 1: `crates/kiseki-daemon/tests/files.rs` `estop_is_not_blocked_by_a_recover_stuck_removing_the_latch_file` covers one order only. The stall sits before `remove_file`, so the estop's file write (E3) always precedes the recover's removal (R2). Add a second stall point after the removal (for example `stall_latch_remove` taking a before/after phase) so the test also covers "file removed first, then an estop before the recover's second look at `estop_seq` (R3)"; assert in both orders that the file exists and memory is latched.
- [ ] Finding 2: `core.rs` recover step R4 rewrites the latch file with `ESTOP_DURING_RECOVER` whenever `latch_reason` is None, which is always so for an API or signal estop. If R4 writes last, it replaces the estop's own reason text, and the next start reports the generic text. Cosmetic. Store the estop's reason in `latch_reason` at E1, or have R4 skip the rewrite when the file already exists with content.
- [ ] Note 5: the test hooks `hold_intake`, `hold_close` and `stall_latch_remove` are compiled into the release binary as hidden public functions (`pub`, `#[doc(hidden)]`). Reachable only through the in-process `DaemonHandle`, never from the socket or WebSocket API, and cheap (one Monitor lock with a predicate per intake batch, session close and latch removal). Consider gating them behind a `test-hooks` cargo feature enabled by the crate's dev-dependencies.
