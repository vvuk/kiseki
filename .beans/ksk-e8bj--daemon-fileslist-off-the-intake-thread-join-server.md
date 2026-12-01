---
# ksk-e8bj
title: 'Daemon: files.list off the intake thread, join server threads, CAN test for real_source'
status: todo
type: task
created_at: 2026-12-01T21:06:51Z
updated_at: 2026-12-01T21:06:51Z
---

Left from ksk-2j7t (deferred from slice 2): files.list reads the directory on the intake thread in front of an estop; server threads are not joined at shutdown; no automated CAN test for real_source (no SocketCAN in tests).
