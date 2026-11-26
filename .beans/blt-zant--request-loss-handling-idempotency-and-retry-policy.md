---
# blt-zant
title: 'Request loss handling: idempotency and retry policy'
status: todo
type: task
priority: low
created_at: 2026-11-26T08:06:55Z
updated_at: 2026-11-26T08:06:55Z
parent: blt-ekw6
---

No request retry exists. A lost frame (CAN loss, stream CRC drop) means the host waits for the 500 ms request timeout and then does not know whether the device executed the request. Design idempotency (which requests are safe to repeat, e.g. by seq) and a retry policy when a lossy link actually needs it; not before.
