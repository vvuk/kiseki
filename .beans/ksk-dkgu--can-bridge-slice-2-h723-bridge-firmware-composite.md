---
# ksk-dkgu
title: 'CAN bridge slice 2: H723 bridge firmware (composite USB, own FDCAN bridge driver)'
status: completed
type: task
priority: normal
created_at: 2026-12-08T19:34:14Z
updated_at: 2026-12-08T22:12:57Z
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
- [x] build option and refusals
- [x] FDCAN1 clock, pins, interrupt names
- [x] composite USB with the bridge VID:PID
- [x] FDCAN bridge driver and interrupt
- [x] forwarding tasks, bit timing at MODE start, errors, timestamps
- [x] fw/README and proposal as-built
- [x] lift slice 3's refusals: kiseki_config::firmware_options::CAN_BRIDGE_FIRMWARE = true (then refuse_unbuilt passes; cargo build-fw, the real bring-up and kiseki-printer check accept the node; the tests in kiseki-config tests/bridge.rs, kiseki-fwbuild tests/printer.rs and kiseki-printer tests/oneshot_bin.rs switch on that constant); replace the STM32 branch of kiseki_fw_support::chip::can_bridge_refusal with the bridge (the RP2040 branch stays: no CAN, it refuses until someone builds an RP2040 bridge) and update its test
- [x] real-path bring-up test once the refusal is lifted: open_links_with with a pty as the bridging device's tty and a fake sysfs through an identity_roots override (absent, foreign, OK), so the tty opened before the gate and the socket opened after it are covered (the gate itself, kiseki_machine::bridge::gate_bridged, is shared with the simulator and tested over a fake sysfs since ksk-pa3a)

## Summary of Changes

Built 2026-12-08 on bookmark `bridge-fw`; nothing ran on hardware (hwtests 322, 316 to 321, amended to the as-built firmware). Details: docs/can-bridge-proposal.md "As built: slice 2", fw/README.md "CAN bridge".

- `kiseki-fw-support`: `fdcan_bridge` (FDCAN1 message RAM layout, 234 words; Rx/Tx/Tx-event element encode and decode; timestamp extension from TIM3's 16 bits; bus state from PSR/ECR; Tx FIFO put index that never names a reserved dedicated buffer; CCU bypass value; INIT/CCE sequences over a register trait with bounded waits), host-tested; `otg_in_abort::abort_one` (the IN-endpoint disable for one endpoint; `abort_armed` now loops over it); `chip::can_bridge_refusal` (STM32H723 only; G0, other H7 parts, RP2040 refused) and `chip::can_bridge_link` (CAN host link, unknown or non-CAN link, FDCAN other than FDCAN1, pins shared with USB, no `hse-hz` refused).
- `kiseki-fw-stm32`: `cfg(can_bridge)` from `KISEKI_CAN_BRIDGE` with `bridge_parts!`; `can_bridge.rs`: FDCAN1 bring-up (HSE kernel clock, clock and reset, INIT+CCE, CCU bypass, message RAM, global filter, TSS = TIM3, interrupts on line 0, PD0/PD1 by embassy's typed AF), `FDCAN1_IT0` at the HAL level into SPSC rings through an `IrqCell`, bus-off recovery by INIT only while started, `Ep0` handler (MODE start writes NBTP and leaves INIT, `start_failed` + STALL on failure; MODE reset INIT then CCE, rings emptied, EP 1 IN aborted; USB reset and deconfiguration as MODE reset), `gs_out` (room, read, session in the same poll, `host_frame`, TXBAR), `gs_in` (events to echoes, overflow flag, `next_in`, session checked before arming), `status` (PSR/ECR every 10 ms and on EP/EW/BO, counters every 10 s); `usb_link.rs` puts the gs_usb function first (interface 0, 0x81/0x02) with 1d50:606f under `cfg(can_bridge)`; `chip/h7.rs` `fdcansel = HSE`, `usb_in_abort`. Two `unsafe` items (CCU CCFG register by address, NVIC unmask), in the register.
- Host: `CAN_BRIDGE_FIRMWARE = true`; new test `kiseki-machine::bridge the_real_bring_up_opens_the_tty_then_gates_then_opens_the_socket` (pty + fake sysfs through the identity roots); `serialport` as a kiseki-machine dev-dependency.
- Checks: the bridge image in the AGENTS.md firmware block (build and clippy) and a `cargo build-fw ... --print` resolve line (`fdcan_bridge` was added to the Miri filter and taken out again in the fix round: it has no `unsafe`).
- Sizes: Manta with the bridge 154 072 / 364 / 50 712 at landing review (after the fix round, on the SPI-bus and H750 base: 154 808 / 364 / 50 712, 39.5 % of 384 KiB, +12.1 KiB flash, +3.7 KiB RAM); plain images unchanged in behaviour (Manta -4 B, Octopus -8 B from the `abort_armed` refactor; G0 images identical in size).

## Fix round (review ksk-dkgu-review.md)

- Tx FIFO: a frame is written at the put index only when its TXBRP bit is clear (fdcan_bridge::fifo_free_put_index, host-tested); otherwise back-pressure (the next host frame is not read), re-checked on the next Tx event or the status task's 10 ms tick.
- USB suspend (cable pull without VBUS sensing) and power removal stop the channel as interface down (Handler::suspended / enabled); resume restarts nothing. hwtest 319 covers pull and suspend.
- One chip rule for the bridge (kiseki_board::build_target::can_bridge_refusal: STM32H723 only) read by the build scripts and by refuse_unbuilt / the derivation; CAN_BRIDGE_FIRMWARE removed; a Sovol Zero bridge config fails in kiseki-printer check and cargo build-fw naming ksk-px0s.
- hwtest 317: timestamp correctness checks. Interrupt bound stated as about 1.5 us per element, about 70 us per full entry (UNMEASURED). FDCAN1_IT0 unmasked only when the priorities were set and read back. fdcan_bridge out of the Miri filter. usb_in_abort uses USB_REGS.
