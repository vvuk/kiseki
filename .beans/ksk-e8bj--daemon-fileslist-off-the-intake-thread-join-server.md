---
# ksk-e8bj
title: 'Daemon: files.list off the intake thread, join server threads, CAN test for real_source'
status: in-progress
type: task
priority: normal
created_at: 2026-12-01T21:06:51Z
updated_at: 2026-12-02T04:04:30Z
---

Left from ksk-2j7t (deferred from slice 2): files.list reads the directory on the intake thread in front of an estop; server threads are not joined at shutdown; no automated CAN test for real_source (no SocketCAN in tests).

## Items

- [x] `files.list` (and `files.delete`) off the intake: a `daemon-files` thread; test `estop_is_served_while_a_file_request_hangs` (branch `daemon3a`)
- [x] Server threads joined at shutdown (`Server::shutdown`; test `shutdown_closes_connections_and_joins`)
- [ ] Automated CAN test for `real_source`: not possible without SocketCAN (`open_links_with` opens CAN through SocketCAN only; the test environment has no vcan), left open
