---
# ksk-g0ot
title: 'bigfoot: dwc2 hub reset (clear tt error -71) when two full-speed devices are polled every 10 ms'
status: todo
type: bug
priority: critical
created_at: 2026-12-06T18:23:00Z
updated_at: 2026-12-07T05:43:51Z
---

ksk-23tv diagnosis: sampling the Manta (cdc_acm) and the CAN adapter (gs_usb) at once every 10 ms gave 822 'clear tt ... error -71' kernel messages in 7 s, then the FE1.1S hub reset and all three full-speed devices re-enumerated. 100 ms with both, one device down to 2 ms, and the idle daemon were clean. Unknown whether streaming to both devices at print rates triggers it: measure under a realistic two-device stream (a print in air) before trusting long prints on the Trident. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-ksk-23tv.md

## Seen in normal use, 2026-12-06 (Trident session, main 81afe167)

At the start of a `home y` (daemon running, both links open, after 10 X stall/tune cycles with 10 ms SG reads): `clear tt 1 (1032) / (1051) / (9051) error -71` (bulk OUT CAN adapter ep 2; bulk OUT and IN Manta ep 1), `gs_usb: failed to xmit URB 0: -EPROTO`, hub reset, every device re-enumerated. The daemon faulted (tool stopped answering), the homing current restore failed (links gone), and the Manta never answered again until a power cycle (ksk-1kvk). The previous firmware stack ran this host and hub at high print speeds without it. A 120 s reproduction without the daemon (10 ms open/read/close loops on both devices) did not trigger it. Raised to critical: it would end a print the same way. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).
