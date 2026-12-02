---
# ksk-2qdz
title: 'Homing: a halt of a sensor-only device mid-approach still reports ''did not trigger'' and stays Ready'
status: todo
type: bug
priority: low
created_at: 2026-12-02T20:51:18Z
updated_at: 2026-12-02T20:51:18Z
---

Found in the ksk-dxqj review. When the device that holds only the sensor (relayed trigger: Trident toolhead probe, Eddy USB RP2040) is halted from outside mid-approach, the motor device runs to its planned end, so ended_early is false and the old 'did not trigger' / Ready comes back. Wrong message only: no wrong result is accepted, the axis stays unhomed. A fix would check the sensor device's stopped state (a stop with a cause other than Disarm) in the disarm ack in kiseki-host trigger.rs. Detection deliberately not extended in ksk-dxqj; docs/host-architecture.md and the decisions row state the limit.
