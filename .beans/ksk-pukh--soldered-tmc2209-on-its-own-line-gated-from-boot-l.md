---
# ksk-pukh
title: 'Soldered TMC2209 on its own line: gated from boot like a board driver'
status: in-progress
type: task
priority: normal
created_at: 2026-12-09T01:20:23Z
updated_at: 2026-12-09T04:12:12Z
---

Since ksk-on50 a soldered TMC2209 on a dedicated line (board driver "tmc2209" { comm-pin address= }, the Sovol Zero's Z) runs as a socket line: the firmware reports no driver for it until the host attaches it (kiseki/driver/attach), and until then the motor is not gated (fw-core LinkCore::gated needs a bus). A soldered driver on a uart-bus is gated from boot instead. Bring-up attaches before it enables any motor, so this matters only for a client that enables the motor without attaching (kiseki-device motor enable): the driver then runs at its power-on default current. Option: build-time per-motor line address (board facts) so StepOutput::driver reports DriverInfo { Tmc2209, address } for the line from boot and jobs carry the line flag (fw-core DriverJob::socket from comm_line instead of attach), no attach needed. Touches fw-core's driver bus rule; decide whether worth it.
