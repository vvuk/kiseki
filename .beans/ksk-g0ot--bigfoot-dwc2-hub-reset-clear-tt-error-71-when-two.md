---
# ksk-g0ot
title: 'bigfoot: dwc2 hub reset (clear tt error -71) when two full-speed devices are polled every 10 ms'
status: todo
type: bug
created_at: 2026-12-06T18:23:00Z
updated_at: 2026-12-06T18:23:00Z
---

ksk-23tv diagnosis: sampling the Manta (cdc_acm) and the CAN adapter (gs_usb) at once every 10 ms gave 822 'clear tt ... error -71' kernel messages in 7 s, then the FE1.1S hub reset and all three full-speed devices re-enumerated. 100 ms with both, one device down to 2 ms, and the idle daemon were clean. Unknown whether streaming to both devices at print rates triggers it: measure under a realistic two-device stream (a print in air) before trusting long prints on the Trident. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-ksk-23tv.md
