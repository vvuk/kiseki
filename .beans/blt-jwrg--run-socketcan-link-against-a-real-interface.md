---
# blt-jwrg
title: Run SocketCAN link against a real interface
status: todo
type: task
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:39:01Z
parent: blt-njl3
---

SocketCanIo has only been exercised when vcan0 exists (the test skips otherwise) and never on a physical bus.

- [ ] vcan test actually run
- [ ] Sim over a physical CAN adapter at 1 Mbit/s
- [ ] Loss/duplicate behaviour observed on a real bus
