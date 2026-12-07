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

## Second occurrence 2026-12-06 21:51 (coordinator, probe-rs logging)

During the 8th Y stall of a repeatability run (X 10 stalls and Y 7 before it fine): 8 s of `clear tt ... -71` (21:51:01-09) on EVERY full-speed device: 1032/9031 CAN adapter, 1051/9051/9052 Manta, **1042 the J-Link** (probe-rs: "USB transport error ... protocol violation" at the same instant), `gs_usb failed to xmit URB: -EPROTO`, then the hub reset at 21:51:09. The J-Link runs none of our protocol, so the failure is in the hub's TT / dwc2 for all full-speed devices; our traffic may still be the load. Both occurrences were during sensorless stall moves; 10 min idle daemon, 120 s of 10 ms polling and 20+ X stalls did not trigger it. The kernel logged `hwmon hwmon2: Undervoltage detected!` for the CM5 at boot (21:32:32): check the CM5/hub 5 V supply (the Manta's 5 V regulator) and noise at the stall (motor slamming into the end) before blaming traffic. probe-rs attach adds a third device's traffic on the TT. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 3).

## 2026-12-07: 5 V ruled out (user)

The user checked the CM5 supply under heavy load (hwmon): stable; the boot `Undervoltage detected` is a brief inrush dip. Not the cause. The CM5's USB 2.0 port is dwc2 only (no xhci mode on the CM5, unlike the CM4), so the fix has to come from the traffic pattern. The Manta no longer goes deaf after a hub reset (ksk-1kvk, hwtest 296), but a reset still faults the machine mid-motion.
