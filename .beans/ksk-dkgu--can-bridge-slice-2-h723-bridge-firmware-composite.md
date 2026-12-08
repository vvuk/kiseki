---
# ksk-dkgu
title: 'CAN bridge slice 2: H723 bridge firmware (composite USB, own FDCAN bridge driver)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-08T19:34:14Z
updated_at: 2026-12-08T22:44:15Z
parent: ksk-pg52
blocked_by:
    - ksk-hy0x
---

docs/can-bridge-proposal.md, slice 2 (design decided 2026-12-08). Blocked by ksk-hy0x only (ksk-no9u is not a prerequisite).

- KISEKI_CAN_BRIDGE build option. Its value is the board file's CAN link name (`can`; `can-bridge "can"` in `cargo build-fw --print`), as slice 3 (ksk-pa3a) derives it, not the FDCAN instance: build.rs takes the peripheral, pins and transceiver from that link. build.rs refusals: with a CAN link, on G0, overlapping USB/CAN pins, no crystal. No build-time bit rate for a bridge image.
- What the bridge brings up itself (moved from ksk-no9u's list): FDCAN kernel clock mux rcc.mux.fdcansel = HSE (25 MHz on the Manta); FDCAN1_IT0/IT1 interrupt names for the H7 in build.rs; PD0/PD1 alternate function AF9 (DS13313 Rev 5 Table 8; embassy's pin traits confirm at compile time; first proven on hardware by hwtest 322); peripheral clock enable and reset; the FDCAN clock calibration unit bypassed explicitly (CCU CCFG.BCC = 1, CDIV = 0, written at boot with FDCAN1 in INIT+CCE: RM0468 Rev 3 p. 2628 calls bypass the default but its register map gives reset value 0 = calibration active, which needs fdcan_ker_ck > 80 MHz, p. 2533; hwtest 322 checks it).
- Composite USB: gs_usb vendor interface 0 (EP 0x81 IN / 0x02 OUT, 64 B), CDC-ACM behind it; bridge images present VID:PID 1d50:606f (non-bridge images keep 1209:0001), same manufacturer/product/serial strings.
- can_bridge.rs: own register-level FDCAN1 driver: 2 dedicated TX buffers reserved, 12-deep TX FIFO for forwarded frames, RX FIFO 0 32 + FIFO 1 4 reserved, TX event FIFO 16, TIM3 timestamps (TSS=10); controller in INIT from boot until MODE start, BITTIMING from the kernel applied at MODE start; MODE reset = INIT then CCE (RM0468 Rev 3 p. 2508: resets TXBRP, TXFQS, TXEFS and the RX FIFO status, so no frame of the closed session reaches the bus; no TXBCR), rings and stored echoes dropped, OUT packets discarded until MODE start, the gs_usb IN endpoint (EP 1 only) flushed so no stale echo is delivered after the next start (per-endpoint IN abort in the OTG driver; if embassy-usb-synopsys-otg has none, the smallest addition, or a session generation checked before arming); bus-off recovery clears INIT only, never CCE, and not while the channel is in reset; frames to the host 20 or 24 B by the MODE flags (slice 1); FDCAN1_IT0 at HAL level into SPSC rings, its only critical section the waker's (embassy-sync AtomicWaker/Signal, a few dozen cycles); gs_out/gs_in tasks; echo on TX event; error frames; HW_TIMESTAMP offered; unsafe register entry if message RAM needs it.
- Every image within budget (the Manta's 384 KiB window behind Katapult, 85 %); tick code guard; the bridge image added to the AGENTS.md firmware block and a cargo build-fw ... --print line.

Not safety-critical by the rule, but adds an interrupt beside the motion tick: strongest-model review, check the tick-lateness log. Hardware tests 322 (first), 316-321.

## Todo
- [ ] build option and refusals
- [ ] FDCAN1 clock, pins, interrupt names
- [ ] composite USB with the bridge VID:PID
- [ ] FDCAN bridge driver and interrupt
- [ ] forwarding tasks, bit timing at MODE start, errors, timestamps
- [ ] fw/README and proposal as-built
- [ ] lift slice 3's refusals: kiseki_config::firmware_options::CAN_BRIDGE_FIRMWARE = true (then refuse_unbuilt passes; cargo build-fw, the real bring-up and kiseki-printer check accept the node; the tests in kiseki-config tests/bridge.rs, kiseki-fwbuild tests/printer.rs and kiseki-printer tests/oneshot_bin.rs switch on that constant); replace the STM32 branch of kiseki_fw_support::chip::can_bridge_refusal with the bridge (the RP2040 branch stays: no CAN, it refuses until someone builds an RP2040 bridge) and update its test
- [ ] real-path bring-up test once the refusal is lifted: open_links_with with a pty as the bridging device's tty and a fake sysfs through an identity_roots override (absent, foreign, OK), so the tty opened before the gate and the socket opened after it are covered (the gate itself, kiseki_machine::bridge::gate_bridged, is shared with the simulator and tested over a fake sysfs since ksk-pa3a)

## Fix round (review ksk-dkgu-review.md)

- Tx FIFO: a frame is written at the put index only when its TXBRP bit is clear (fdcan_bridge::fifo_free_put_index, host-tested); otherwise back-pressure (the next host frame is not read), re-checked on the next Tx event or the status task's 10 ms tick.
- USB suspend (cable pull without VBUS sensing) and power removal stop the channel as interface down (Handler::suspended / enabled); resume restarts nothing. hwtest 319 covers pull and suspend.
- One chip rule for the bridge (kiseki_board::build_target::can_bridge_refusal: STM32H723 only) read by the build scripts and by refuse_unbuilt / the derivation; CAN_BRIDGE_FIRMWARE removed; a Sovol Zero bridge config fails in kiseki-printer check and cargo build-fw naming ksk-px0s.
- hwtest 317: timestamp correctness checks. Interrupt bound stated as about 1.5 us per element, about 70 us per full entry (UNMEASURED). FDCAN1_IT0 unmasked only when the priorities were set and read back. fdcan_bridge out of the Miri filter. usb_in_abort uses USB_REGS.
