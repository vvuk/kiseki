---
# ksk-gati
title: 'Step 3: stream start right after the first GroupAlive is refused before M took it in'
status: completed
type: bug
created_at: 2026-11-29T04:58:53Z
updated_at: 2026-11-29T04:58:53Z
---

Found by the step-2 adversarial schedule tests (ksk-dhie). L validates a stream start against M's published group state (armed bit). GroupAlive is a topic (no reply), forwarded to M as a MotionCmd; until M's next intake L does not see the group armed, so a StartStream sent right after the first GroupAlive is refused with GroupNotArmed in a preemptive build (step 3). The step-2 wrappers settle after every request, so step 2 is not affected. Options: L keeps an armed shadow for the groups it forwarded an alive for; or the host waits one motion tick. Test: tests_groups::ctx_keepalive_expires_in_m_without_h steps M in between.

Status 2026-11-28 (ksk-dhie step-2 review fix round): not resolved by the
stale-entry fix. That fix concerns old-epoch ring entries (M already drops
them on intake while idle; test
`stale_entry_pushed_across_a_stop_is_dropped_on_intake_while_idle`);
this bean is the group-armed state L reads from M, which a GroupAlive
topic changes only at M's intake. Still open for step 3.

## Status 2026-11-29 (ksk-dhie step 3 round 1)

Resolved in fw-core and the simulator by the split contexts' receive rule: L handles the next request only once M took in every forwarded command (`LinkCtx::ready`), so the alive is applied before the stream start is validated (test `tests_ctx::ctx_stream_start_right_after_the_first_alive_is_accepted`). Close when the firmware's receive loops use the rule (ksk-dhie next round).

## Summary of Changes

Closed 2026-11-29 (ksk-dhie step 3, firmware round 2). fw-core and the
simulator enforce the rule since round 1 (test
`tests_ctx::ctx_stream_start_right_after_the_first_alive_is_accepted`;
the simulator's receive path and every host end-to-end test go through
`LinkCtx::ready`). The firmware's USB and CAN receive loops now handle a
request only once `motion::link_ready` holds (the ring pumped, every
forwarded command taken in), the same rule, so a stream start sent right
after the first `GroupAlive` sees the group armed. The firmware loops
themselves are not host-testable; on hardware they are exercised by
every request of `docs/hardware-test-queue.md` #167.
