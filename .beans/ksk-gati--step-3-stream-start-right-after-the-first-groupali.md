---
# ksk-gati
title: 'Step 3: stream start right after the first GroupAlive is refused before M took it in'
status: todo
type: bug
created_at: 2026-11-29T04:58:53Z
updated_at: 2026-11-29T04:58:53Z
---

Found by the step-2 adversarial schedule tests (ksk-dhie). L validates a stream start against M's published group state (armed bit). GroupAlive is a topic (no reply), forwarded to M as a MotionCmd; until M's next intake L does not see the group armed, so a StartStream sent right after the first GroupAlive is refused with GroupNotArmed in a preemptive build (step 3). The step-2 wrappers settle after every request, so step 2 is not affected. Options: L keeps an armed shadow for the groups it forwarded an alive for; or the host waits one motion tick. Test: tests_groups::ctx_keepalive_expires_in_m_without_h steps M in between.
