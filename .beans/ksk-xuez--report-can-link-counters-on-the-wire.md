---
# ksk-xuez
title: Report CAN link counters on the wire
status: todo
type: task
created_at: 2026-11-28T00:57:38Z
updated_at: 2026-11-28T00:57:38Z
---

kiseki_fw_core::can_port::CanCounters (rx lost, tx timeouts, bus-off, dropped while unassigned, READ_ID ignored) and the FDCAN TEC/REC are only in the defmt log every 10 s (fw/kiseki-fw-stm32/src/can_link.rs monitor). Report them to the host (e.g. in kiseki/system/info or a link-stats endpoint; schema change) and show them in kiseki-device identify.
