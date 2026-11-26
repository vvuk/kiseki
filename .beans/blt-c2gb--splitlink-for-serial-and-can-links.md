---
# blt-c2gb
title: SplitLink for serial and CAN links
status: todo
type: task
priority: normal
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-11-26T20:09:07Z
---

relay::Hub needs bullet_link::SplitLink (separate send/receive halves). Only MemLink implements it. Implement for SerialLink (serialport try_clone) and CanLink (SocketCAN socket clone or a shared framer) so the relayed stop path works on real links.


Requirement from review (2026-11-26): the hub writes stops to targets one after another under each link's send lock; on real links a slow or blocked write (serial send can block up to its timeout) must not delay the stop to other links. Stop writes need to be bounded and non-blocking per link (e.g. a dedicated writer per link with a priority slot for stops).
