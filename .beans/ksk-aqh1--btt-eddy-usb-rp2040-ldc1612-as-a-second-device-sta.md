---
# ksk-aqh1
title: 'BTT Eddy USB (RP2040 + LDC1612) as a second device: standalone RP2040 firmware build, probe on its own USB link'
status: in-progress
type: feature
priority: normal
created_at: 2026-12-01T20:29:54Z
updated_at: 2026-12-01T20:31:55Z
---

User decision 2026-12-01: after the I2C coil wired directly to the SKR works, move to a BTT Eddy USB, which has an RP2040 talking to the LDC1612 and its own USB connection to the host. Needs a standalone RP2040 firmware build (new chip family next to STM32: Embassy rp, USB CDC-ACM, clock sync, I2C LDC1612 driver reuse from fw-support, the chip supplies the LDC1612 reference clock: check the board's clocking), a board file, and the first real multi-device operation: the probe trigger on one device stopping Z motors on another (host relay of triggered stops, docs/triggered-stops.md, simulator only so far; latency and overshoot budget across two USB links to be worked out). Design pass first (designer), then build. Related: ksk-nutc (first eddy run on the SKR), docs/eddy-probe.md, docs/step-timing-proposal.md (RP2040 PIO is mentioned there for step output; not needed for a probe-only device).
