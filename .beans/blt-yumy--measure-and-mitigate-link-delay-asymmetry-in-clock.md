---
# blt-yumy
title: Measure and mitigate link-delay asymmetry in clock sync (USB vs CAN adapter)
status: todo
type: task
priority: normal
created_at: 2026-11-26T19:38:38Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
---

Triggered-stop reference error includes half the difference between a link's two one-way delays, which round-trip clock sync cannot see (docs/triggered-stops.md, Key idea). Simulator: 1.5/1.0 ms link gave 250 us error. Measure on hardware: SKR Mini E3 over USB CDC-ACM and a toolhead over a USB-CAN adapter (also relevant to blt-njl3): toggle a pin at a host-scheduled tick on both devices and compare edges on the logic analyser. Mitigations to evaluate: calibrated per-link offset, hardware timestamps (USB SOF, CAN frame timestamps).


## Notes (2026-11-26)

Measurement procedure needing only a logic analyser: hwtest 34, with `kiseki-device sync-toggle` (toggles a pin on two devices at the same host instant through their clock models, re-syncing each round; the mean edge offset is the asymmetry bias difference).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 034 (ksk-wwy2, todo)
