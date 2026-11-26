---
# blt-pq1s
title: Obtain a real USB VID/PID for Bullet firmware
status: todo
type: task
priority: normal
created_at: 2026-11-26T07:57:38Z
updated_at: 2026-11-26T07:57:41Z
parent: blt-ekw6
---

The STM32 firmware uses the pid.codes test VID/PID 0x1209/0x0001, which is for private testing only. Obtain a real id (e.g. apply to pid.codes for an open-source project, which needs a public repository and an OSI licence) and replace USB_VID/USB_PID in fw/bullet-fw-stm32/src/main.rs plus the docs (fw/README.md, docs/decisions.md).

- [ ] Choose a source for the id (pid.codes or other)
- [ ] Apply and record the id
- [ ] Replace the placeholder in firmware and docs
