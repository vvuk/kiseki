---
# ksk-tj5i
title: 'Manta (H723): a reset into Katapult sometimes never enumerates on USB'
status: todo
type: bug
priority: normal
created_at: 2026-12-07T22:35:09Z
updated_at: 2026-12-07T22:35:09Z
---

2026-12-07, twice: (1) one `probe-rs reset` left the core halted at 0x08000180 (Katapult) with no USB device; (2) kiseki-fwbuild --accept-unknown-state on the Manta: 'entering Katapult', then no 1d50:6177 on USB 1-1.4 within 10 s and no device at all; a power cycle recovered both times. Other entries into Katapult the same day worked (after a power cycle). Both failures followed a daemon session or earlier resets; possibly Katapult's double-reset window, or the request-to-bootloader path from a running image after a session. Needs SWD (J-Link) to see where Katapult sits. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/70-flash-k5sd-main.txt.
