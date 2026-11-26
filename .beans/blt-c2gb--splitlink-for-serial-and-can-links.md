---
# blt-c2gb
title: SplitLink for serial and CAN links
status: todo
type: task
priority: normal
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-11-26T19:17:10Z
---

relay::Hub needs bullet_link::SplitLink (separate send/receive halves). Only MemLink implements it. Implement for SerialLink (serialport try_clone) and CanLink (SocketCAN socket clone or a shared framer) so the relayed stop path works on real links.
