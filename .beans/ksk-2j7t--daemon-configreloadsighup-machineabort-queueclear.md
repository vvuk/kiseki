---
# ksk-2j7t
title: 'Daemon: config.reload/SIGHUP, machine.abort, queue.clear, log.get, files.list off the intake, join server threads'
status: in-progress
type: task
priority: normal
created_at: 2026-12-01T20:04:47Z
updated_at: 2026-12-01T20:58:19Z
parent: ksk-a7ay
---

(The decision-6 line for faults cleared at bring-up was settled in the slice 2 fix round: PROPOSED row in docs/decisions.md.)

Deferred from slice 2 (ksk-dbvq, docs/daemon-proposal.md section 13 'Known and left'): config.reload and SIGHUP (section 6), machine.abort, queue.clear, log.get (section 3), files.list off the intake thread, join server threads at shutdown, a CAN test for real_source.
