---
# ksk-aqh1
title: 'BTT Eddy USB (RP2040 + LDC1612) as a second device: standalone RP2040 firmware build, probe on its own USB link'
status: completed
type: feature
priority: normal
created_at: 2026-12-01T20:29:54Z
updated_at: 2026-12-01T20:46:36Z
---

User decision 2026-12-01: after the I2C coil wired directly to the SKR works, move to a BTT Eddy USB, which has an RP2040 talking to the LDC1612 and its own USB connection to the host. Needs a standalone RP2040 firmware build (new chip family next to STM32: Embassy rp, USB CDC-ACM, clock sync, I2C LDC1612 driver reuse from fw-support, the chip supplies the LDC1612 reference clock: check the board's clocking), a board file, and the first real multi-device operation: the probe trigger on one device stopping Z motors on another (host relay of triggered stops, docs/triggered-stops.md, simulator only so far; latency and overshoot budget across two USB links to be worked out). Design pass first (designer), then build. Related: ksk-nutc (first eddy run on the SKR), docs/eddy-probe.md, docs/step-timing-proposal.md (RP2040 PIO is mentioned there for step output; not needed for a probe-only device).


## Summary of Changes (stage 1, 2026-12-01)

- New firmware crate `fw/kiseki-fw-rp` (RP2040, thumbv6m, `cargo build-rp`/`clippy-rp`): fw-core with zero motors (MotionCtx on a 10 kHz SysTick, LinkCtx in thread mode), device tick = system timer 1 MHz, USB CDC-ACM with the Kiseki stream framing, LDC1612 sampling on I2C0 with fw-support's chip logic, watchdog/LED supervisor; shares outbox.rs and logger.rs with the STM32 crate by #[path]. Image ~99 KB, budget 128 KiB.
- `boards/btt-eddy-usb.board.kdl` from user-stated facts (12 MHz crystal, generic 03h flash, LDC CLKIN own 12 MHz oscillator, ROM bootloader, I2C0 on GPIO20/21; 2 MiB flash and 0x2A assumed; internal pull-ups on, unverified).
- kiseki-board: GPIO/USB pin names, `placeholder`, `clock-out`, `i2c-bus { internal-pull-up }` (hash-neutral when absent).
- Simulator: 0-stepper boards, RP2040 devices at 1 MHz/10 kHz; test `probe_on_a_probe_only_usb_device` homes Z through the host relay (3.7 ms, 0.019 mm at 5 mm/s, 0.011 mm at 3 mm/s).
- Docs: docs/rp2040.md, fw/README.md, decisions rows, hardware tests #210-#216, AGENTS.md.
- Follow-ups: ksk-cmut (ROM reboot request), ksk-ggwt (latency measurement/budget), ksk-g2gx (motors/PIO), and the shared probe loop bean.
