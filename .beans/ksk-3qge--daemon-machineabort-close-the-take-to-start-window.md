---
# ksk-3qge
title: 'Daemon machine.abort: close the take-to-start window and end a dwell'
status: todo
type: task
created_at: 2026-12-01T21:06:51Z
updated_at: 2026-12-01T21:06:51Z
---

machine.abort (ksk-2j7t) marks the running command; the mark is read just before the machine is called, but an abort in the microseconds between that read and the operation's begin_op is lost (begin_op clears the abort flag). Also a console dwell (G4, queued dwell + wait_idle) is not ended by Machine::abort. Both need a kiseki-machine change (an abort token per operation, a dwell that ends on the abort flag). docs/daemon-proposal.md section 14.
