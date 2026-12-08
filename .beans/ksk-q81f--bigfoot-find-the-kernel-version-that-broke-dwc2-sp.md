---
# ksk-q81f
title: 'bigfoot: find the kernel version that broke dwc2 split transactions (hub storms) and report it upstream'
status: todo
type: task
priority: low
created_at: 2026-12-08T01:15:25Z
updated_at: 2026-12-08T01:15:25Z
---

ksk-g0ot: on the CM5 (dwc2, dr_mode=host, FE1.1S hub on the Manta M8P V2.0 with a full-speed CDC device and a gs_usb candleLight behind it), 6.12.119 and 6.18.65 give 'clear tt ... error -71' storms ending in a hub reset under two-device load; 6.12.25 is clean (10 min polling, 90 stalls with CAN load, 90 stalls full config). Bisect over Raspberry Pi kernel packages between 6.12.25 and 6.12.119 with the 10-minute two-device test (kiseki-device clock loops on both devices, no motion; it stormed at 340 s on 6.18.65: run 20-30 min per kernel to be sure), then report to the Raspberry Pi kernel tracker with the reproduction. Until fixed, bigfoot boots the pinned 6.12.25 (config.txt kernel=). Check before unpinning. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/95-100, g0ot-usb-2/.
