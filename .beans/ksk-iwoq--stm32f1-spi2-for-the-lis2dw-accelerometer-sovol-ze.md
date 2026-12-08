---
# ksk-iwoq
title: 'STM32F1: SPI2 for the LIS2DW accelerometer (Sovol Zero toolhead, PB12..PB15)'
status: todo
type: feature
priority: normal
created_at: 2026-12-08T21:16:16Z
updated_at: 2026-12-08T21:16:16Z
blocked_by:
    - ksk-1r0z
    - ksk-fxtx
---

The Sovol Zero toolhead has a LIS2DW accelerometer on SPI2 (PB12..PB15; fact from the user's stock setup, ksk-ve3r). Kiseki reads only the ADXL345 so far, on the G0 (docs/resonance-measurement-proposal.md). Needs a LIS2DW driver (datasheet first, into ~/proj/kiseki-docs/) and the F1 SPI bus; size as for the eddy probe bus (fits the assumed F103xE's 512 KiB; hwtest 333, ksk-1r0z, confirms the part).
