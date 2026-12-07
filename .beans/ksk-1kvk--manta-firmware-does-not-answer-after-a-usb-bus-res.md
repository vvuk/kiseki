---
# ksk-1kvk
title: Manta firmware does not answer after a USB bus reset (re-enumerates, then silent; fault LED)
status: todo
type: bug
priority: high
created_at: 2026-12-07T05:43:51Z
updated_at: 2026-12-07T05:43:51Z
---

Trident 2026-12-06: after the dwc2 hub reset (ksk-g0ot) the Manta re-enumerated (by-id node back, descriptors served) but never answered identify for 3+ minutes; status LED fast flash (fault). Only a power cycle recovered it, so the motors could not be released from the host. A bus reset must bring the link back (or leave the board safe and answering). Capture the RTT log over the J-Link (SWD works now: probe-rs attach --chip STM32H723ZETx <elf>, no reset) during a reproduction. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).
