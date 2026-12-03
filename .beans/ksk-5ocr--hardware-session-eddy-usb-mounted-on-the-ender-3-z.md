---
# ksk-5ocr
title: 'Hardware session: Eddy USB mounted on the Ender 3, Z homing through the relay (SKR + Eddy USB)'
status: in-progress
type: task
created_at: 2026-12-03T03:49:55Z
updated_at: 2026-12-03T03:49:55Z
---

Hardware session 2026-12-02 (third part): SKR Mini E3 V3.0 in the Ender 3 as main, BTT Eddy USB mounted on the toolhead on its own USB cable (offset x=-40 y=-10, user-stated). Z: rotation distance 40 with an 80:16 gear = 8 mm per motor revolution (user-stated). Driven through kiseki-daemon by the coordinator; the user watches.

- [ ] Config for the mounted probe with Z homing (ender3-eddy-usb-hwtest.kdl), runs on --sim
- [ ] Flash Eddy USB (rp2040-rom, test 234) and SKR (Katapult USB, test 231)
- [ ] Two-device bring-up through the daemon (214, 196), probe ids and readings (213, 245)
- [ ] Z direction and distance (191), readings vs height (190/94)
- [ ] Calibration through the daemon (193, 96, 239)
- [ ] Z homing through the relay (216), repeatability (97), latency numbers (215, ksk-ggwt)
- [ ] Results into docs/hardware-test-queue.md
