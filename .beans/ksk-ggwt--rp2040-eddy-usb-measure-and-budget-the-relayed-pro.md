---
# ksk-ggwt
title: 'RP2040 Eddy USB: measure and budget the relayed probe stop; homing speed limit for a probe on another device'
status: todo
type: task
created_at: 2026-12-01T20:46:29Z
updated_at: 2026-12-01T20:46:29Z
---

docs/rp2040.md latency chain is an estimate (crossing to stop ~5-11 ms, relay part ~1.5-3.7 ms). After hardware tests #215/#216, record the measured relay latency, decide whether Z homing speed for a probe on another device needs its own limit (docs/eddy-probe.md 'Probe on another device'), and set the RP2040 motion tick / poll period if the numbers ask for it.
