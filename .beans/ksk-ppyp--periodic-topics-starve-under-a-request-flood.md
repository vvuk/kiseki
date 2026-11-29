---
# ksk-ppyp
title: Periodic topics starve under a request flood
status: todo
type: task
created_at: 2026-11-29T21:32:25Z
updated_at: 2026-11-29T21:32:25Z
---

Review of ksk-t9n3 round 4, minor 4. Replies may fill the transmit slots that topics are refused from (free <= REPLY_RESERVE). With a steady stream of enqueues (the host keeps up to 128 in flight) thermal reports and sensor batches can be dropped for long stretches (counted in tx_dropped). Credits and faults are retried, so stream progress and safety are fine; the host keeps the last thermal reading and does not fault on a missing report (docs/protocol.md 'Transmit queue'). Options (not designed): cap the host's in-flight count well below TX_SLOTS x drain rate; give periodic topics a turn (e.g. one slot every N replies); measure on hardware how long reports go missing during profile b first.
