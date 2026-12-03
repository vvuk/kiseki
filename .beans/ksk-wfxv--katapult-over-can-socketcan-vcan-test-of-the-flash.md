---
# ksk-wfxv
title: 'Katapult over CAN: SocketCAN (vcan) test of the flash path and an another-schema CAN case'
status: todo
type: task
priority: normal
created_at: 2026-12-02T19:29:29Z
updated_at: 2026-12-03T07:08:03Z
parent: ksk-qec4
---

Deferred from ksk-z91r (flash slice 4). The CAN flash flow is tested on an in-memory bus only: SystemEnv::can_port (SocketCanIo behind the CanPort trait, interface lock shared with the run's) has no vcan test, and the 'image on another schema' refusal on CAN has no simulator test (kiseki-sim has no knob for the schema hash it reports). Add an optional vcan test like the existing SocketCAN ones and a sim knob or a fake for the other-schema case.


- [ ] (from ksk-e8bj) daemon real-device path test over a virtual CAN interface
