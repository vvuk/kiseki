---
# ksk-hy0x
title: 'CAN bridge slice 1: gs_usb protocol core in kiseki-fw-support'
status: completed
type: task
priority: normal
created_at: 2026-12-08T19:33:55Z
updated_at: 2026-12-08T21:17:25Z
parent: ksk-pg52
---

docs/can-bridge-proposal.md, slice 1 (design decided 2026-12-08). kiseki_fw_support::gs_usb, host-testable, no unsafe: answers to HOST_FORMAT, DEVICE_CONFIG, BT_CONST (FDCAN kernel clock and limits that keep the bit time in RM0468 Rev 3's 4..81 tq, FDCAN_NBTP p. 2571: tseg1 2..64, tseg2 1..16, sjw 1..16, brp 1..512; not the wider field widths), BITTIMING (stored for MODE start; ranges checked, sjw > tseg2 refused, sjw <= tseg2 applied as given; refused while started, a unit test only since ip cannot produce it; no rate check: the OS wins), MODE (start refused without a timing or in lockout; reset), TIMESTAMP, GET_STATE; host-frame codec: 24 B to the host only when the MODE start carried GS_CAN_MODE_HW_TIMESTAMP, else 20 B, chosen by the MODE flags and never by the feature offered (kernels 5.15 to 6.0 post 20-byte buffers and a longer transfer kills one for good), both sizes tested; frames to the host carry channel 0; the echo rule (proposal 'Echo rule'): every host frame accepted while started is echoed exactly once and nothing else is echoed: frames that cannot be sent (channel != 0, can_dlc > 8, FD flag, error flag, short) echoed at once and counted, an echo id outside 0..9 or already outstanding dropped, OUT while in reset discarded, MODE reset drops all pending frames and stored echoes and no echo of the old session is emitted after the next MODE start, pending frames survive bus-off; each case a state-machine test; error-frame construction (CRTL warning/passive, BUSOFF, RESTARTED); RX overflow flag. Facts: docs/gs-usb-interface.md. Host tests with --target x86_64-unknown-linux-gnu. Not safety-critical. Blocks ksk-dkgu.

## Todo
- [x] module and tests
- [x] docs: as-built note in the proposal


## Summary of Changes

- `fw/kiseki-fw-support/src/gs_usb.rs` (+ `gs_usb_tests.rs`, 35 host tests): `GsUsb`, the gs_usb device side without hardware. EP0: `control_out`/`control_in` (HOST_FORMAT, DEVICE_CONFIG, BT_CONST, BITTIMING, MODE, TIMESTAMP, GET_STATE; NotMine/Refused/Accepted(Command::Start(BitTiming) | Reset)); bulk OUT: `host_frame(bytes, now, session)` -> Transmit{frame, marker} | Echoed | Dropped; controller: `tx_done`, `tx_unsent`, `tx_flushed`, `rx_overflow`, `bus_status`; bulk IN: `next_in` (echo, error frame, then a received frame from the caller's ring), `frame_len` 20/24 by the MODE start flags; `session`/`is_session` for the IN-arming fallback.
- Limits: `Limits::fdcan(fclk)` = tseg1 2..64, tseg2 1..16, sjw 1..16, brp 1..512; every timing also held to the FDCAN's fields and 4..81 tq; sjw > tseg2 refused. `can_timing::BitTiming::nbtp()` builds the NBTP word (tested against the RM's reset value).
- Echo rule as an invariant: one echo per frame accepted while started (sent, refused, dropped by the controller); MODE reset forgets all; the 4-bit session in the message marker's upper nibble makes TX events and OUT packets from an earlier session match nothing for the next 15 MODE starts (wraps at 16; the reset sequence keeps every event in its session); randomized kernel-model test over 200 seeds plus case tests.
- Error frames (CRTL warning/passive with TX/RX bits, BUSOFF, RESTARTED, CRTL active, counters), queue of 4; overflow flag on the next frame.
- docs: gs-usb-interface.md request numbers corrected (GET_STATE is 14, termination 12/13, DATA_BITTIMING 10, BT_CONST_EXT 11; kernel enum and candleLight gs_usb.h agree); as-built section in can-bridge-proposal.md.
- Hardware: nothing; slice 2 (ksk-dkgu) drives it and its hwtests cover it.
- Review fix round (ksk-hy0x-review.md): `host_frame` takes the session read with the OUT packet and drops a packet of an earlier session (`DropReason::OldSession`); `start_failed()` for a MODE start the controller could not perform; module doc states the execution contexts and the session bound; tests for the session wrap, an old-session packet, a failed start, every timing inside the advertised limits (exhaustive TSEG1/TSEG2/SJW at ten prescalers, NBTP fields checked) and arbitrary input (100 seeds x 2000 operations, no panic, invariants checked).
