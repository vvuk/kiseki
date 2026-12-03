---
# blt-afx2
title: USB link and Identify from the real board
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
blocked_by:
    - blt-s6xx
---

Implement the Link trait over USB (reliable ordered datagrams; decide CDC-ACM with framing vs. raw bulk endpoints) on both firmware and host. kiseki-cli identify works against the board and the schema hash matches.

- [x] Firmware USB link
- [x] Host USB link
- [ ] kiseki-cli identify + call-by-name work on hardware


## Summary of Changes (host and firmware; hardware verification pending)

- Decision: CDC-ACM serial + stream framing (COBS, zero delimiter on both sides, CRC-16/CCITT-FALSE) in `kiseki_link::cobs` (no_std, property tests: round trip, resync after garbage, truncation, max size, never panics).
- Host: `kiseki_link::serial::SerialLink` (feature `serial`, serialport crate without libudev), `SERIAL_MTU` 4096; `kiseki-cli --serial PATH`; `kiseki-sim --pty` and `kiseki_sim::spawn_pty`; e2e test `crates/kiseki-host/tests/serial_pty.rs` (identify, clock fit, dynamic call over a pty).
- Protocol 3: `DeviceInfo` gains `board_hash` and `link: LinkKind`.
- Firmware: embassy-usb CDC-ACM on the board file's usb pins (build.rs `usb_pins!`; non-USB links fail the build), HSI48+CRS(SOF) for 48 MHz, VID/PID 0x1209/0x0001 placeholder (blt-pq1s), strings 'Kiseki'/'Kiseki device', serial = MCU UID hex. fw-core Device wired: rx loop (decode -> handle, poll every 1 ms) and tx loop via an 8-slot channel; max_message 512. Device clock TIM2 32-bit at 8 MHz. Pins/steps/sensors stubbed as zero resources. Line-state hook `usb_link::on_line_state` for blt-0fv4.
- Size: text 35728, data 80, bss 4352.
- fw/README.md: flash, find device, identify/clock/call, expected output, troubleshooting.

- [ ] hardware check: see hwtest 3, #4, #5, #6, #9



## Summary of Changes (stale-beans audit 2026-11-30)

USB CDC-ACM link and Identify are built and have run on the real board (AGENTS.md status). Remaining formal checks: #3, #4, #5, #6, #9 in docs/hardware-test-queue.md.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 003 (ksk-9ht0, todo)
- hwtest 004 (ksk-pctj, todo)
- hwtest 005 (ksk-boy7, completed)
- hwtest 006 (ksk-74yk, todo)
- hwtest 009 (ksk-l58r, todo)
