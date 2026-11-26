---
# blt-afx2
title: USB link and Identify from the real board
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T07:58:54Z
parent: blt-ekw6
blocked_by:
    - blt-s6xx
---

Implement the Link trait over USB (reliable ordered datagrams; decide CDC-ACM with framing vs. raw bulk endpoints) on both firmware and host. bullet-cli identify works against the board and the schema hash matches.

- [x] Firmware USB link
- [x] Host USB link
- [ ] bullet-cli identify + call-by-name work on hardware


## Summary of Changes (host and firmware; hardware verification pending)

- Decision: CDC-ACM serial + stream framing (COBS, zero delimiter on both sides, CRC-16/CCITT-FALSE) in `bullet_link::cobs` (no_std, property tests: round trip, resync after garbage, truncation, max size, never panics).
- Host: `bullet_link::serial::SerialLink` (feature `serial`, serialport crate without libudev), `SERIAL_MTU` 4096; `bullet-cli --serial PATH`; `bullet-sim --pty` and `bullet_sim::spawn_pty`; e2e test `crates/bullet-host/tests/serial_pty.rs` (identify, clock fit, dynamic call over a pty).
- Protocol 3: `DeviceInfo` gains `board_hash` and `link: LinkKind`.
- Firmware: embassy-usb CDC-ACM on the board file's usb pins (build.rs `usb_pins!`; non-USB links fail the build), HSI48+CRS(SOF) for 48 MHz, VID/PID 0x1209/0x0001 placeholder (blt-pq1s), strings 'Bullet'/'Bullet device', serial = MCU UID hex. fw-core Device wired: rx loop (decode -> handle, poll every 1 ms) and tx loop via an 8-slot channel; max_message 512. Device clock TIM2 32-bit at 8 MHz. Pins/steps/sensors stubbed as zero resources. Line-state hook `usb_link::on_line_state` for blt-0fv4.
- Size: text 35728, data 80, bss 4352.
- fw/README.md: flash, find device, identify/clock/call, expected output, troubleshooting.

- [ ] hardware check: see docs/hardware-test-queue.md #3, #4, #5, #6, #9
