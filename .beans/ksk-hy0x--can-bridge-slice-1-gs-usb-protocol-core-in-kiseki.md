---
# ksk-hy0x
title: 'CAN bridge slice 1: gs_usb protocol core in kiseki-fw-support'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:55Z
updated_at: 2026-12-08T19:59:19Z
parent: ksk-pg52
---

docs/can-bridge-proposal.md, slice 1 (design decided 2026-12-08). kiseki_fw_support::gs_usb, host-testable, no unsafe: answers to HOST_FORMAT, DEVICE_CONFIG, BT_CONST (FDCAN kernel clock and limits that keep the bit time in RM0468 Rev 3's 4..81 tq, FDCAN_NBTP p. 2571: tseg1 2..64, tseg2 1..16, sjw 1..16, brp 1..512; not the wider field widths), BITTIMING (stored for MODE start; ranges checked, sjw > tseg2 refused, sjw <= tseg2 applied as given; refused while started, a unit test only since ip cannot produce it; no rate check: the OS wins), MODE (start refused without a timing or in lockout; reset), TIMESTAMP, GET_STATE; host-frame codec: 24 B to the host only when the MODE start carried GS_CAN_MODE_HW_TIMESTAMP, else 20 B, chosen by the MODE flags and never by the feature offered (kernels 5.15 to 6.0 post 20-byte buffers and a longer transfer kills one for good), both sizes tested; frames to the host carry channel 0; the echo rule (proposal 'Echo rule'): every host frame accepted while started is echoed exactly once and nothing else is echoed: frames that cannot be sent (channel != 0, can_dlc > 8, FD flag, error flag, short) echoed at once and counted, an echo id outside 0..9 or already outstanding dropped, OUT while in reset discarded, MODE reset drops all pending frames and stored echoes and no echo of the old session is emitted after the next MODE start, pending frames survive bus-off; each case a state-machine test; error-frame construction (CRTL warning/passive, BUSOFF, RESTARTED); RX overflow flag. Facts: docs/gs-usb-interface.md. Host tests with --target x86_64-unknown-linux-gnu. Not safety-critical. Blocks ksk-dkgu.

## Todo
- [ ] module and tests
- [ ] docs: as-built note in the proposal
