---
# ksk-pukh
title: 'Soldered TMC2209 on its own line: gated from boot like a board driver'
status: scrapped
type: task
priority: normal
created_at: 2026-12-09T01:20:23Z
updated_at: 2026-12-09T04:40:24Z
---

Since ksk-on50 a soldered TMC2209 on a dedicated line (board driver "tmc2209" { comm-pin address= }, the Sovol Zero's Z) runs as a socket line: the firmware reports no driver for it until the host attaches it (kiseki/driver/attach), and until then the motor is not gated (fw-core LinkCore::gated needs a bus). A soldered driver on a uart-bus is gated from boot instead. Bring-up attaches before it enables any motor, so this matters only for a client that enables the motor without attaching (kiseki-device motor enable): the driver then runs at its power-on default current. Option: build-time per-motor line address (board facts) so StepOutput::driver reports DriverInfo { Tmc2209, address } for the line from boot and jobs carry the line flag (fw-core DriverJob::socket from comm_line instead of attach), no attach needed. Touches fw-core's driver bus rule; decide whether worth it.


## Reasons for Scrapping
User decision 2026-12-08 (driver table design, docs/driver-table-proposal.md decision 5): no run-time attach; every driver in the image's build-time table, soldered line TMC2209 included, is gated from boot. Slice 3 of ksk-upb1 covers this bean's goal; building a separate line-address gate first would build and review the gate path twice. Its workspace was removed unlanded.
