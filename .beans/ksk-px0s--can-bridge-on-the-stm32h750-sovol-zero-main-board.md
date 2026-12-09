---
# ksk-px0s
title: CAN bridge on the STM32H750 (Sovol Zero main board as the host's CAN interface)
status: completed
type: task
priority: normal
created_at: 2026-12-08T20:00:54Z
updated_at: 2026-12-09T05:40:27Z
parent: ksk-pg52
blocked_by:
    - ksk-dobv
    - ksk-dkgu
---

The Sovol Zero's main board (STM32H750) as the host's USB-to-CAN bridge, as on the Manta: the same gs_usb core (kiseki_fw_support::gs_usb, ksk-hy0x) and the same bridge driver and tasks (can_bridge.rs, ksk-dkgu) built for the H750, with its own pins (PB8/PB9, docs/can-bridge-proposal.md 'Build plan'). Needs H750 firmware support first (ksk-dobv) and the H723 bridge (ksk-dkgu).

To check against RM0433 (the H742/743/750/753 reference manual), all UNVERIFIED until read: the FDCAN instance and its kernel clock options on the H750 (fdcansel source, the Sovol board's crystal frequency) and so the BT_CONST limits (the 4..81 tq bit-time range); message RAM size and sharing between FDCAN1/2 and the layout's fit (the H723 layout is 234 words); the clock calibration unit (CCFG.BCC reset state, bypass); INIT/CCE reset behaviour of TXBRP/TXFQS/TXEFS that the MODE reset relies on (RM0468 Rev 3 p. 2508 on the H723); TSCC.TSS timestamp sources (TIM3 on the H723) and the H750 images' embassy time driver; the pin alternate function for FDCAN on PB8/PB9 (the H750 datasheet). USB core: the H750's OTG (FS or HS-with-FS-PHY port the board wires), its endpoint count and FIFO RAM against the bridge's EP0 + 3 IN + 2 OUT, and whether embassy-usb-synopsys-otg offers the per-endpoint IN abort the MODE reset uses (ksk-dkgu). Image size against the flash ksk-dobv decides on (user decision 2026-12-08 recorded there: the H750 treated as having 1 MiB of flash, the application at 0x0802_0000 behind Katapult, 896 KiB for the image).

Hardware tests: added when built (the H723 ones, hwtests 316-322, are the model).

Note from the ksk-dkgu fix round: the chip rule is one function, kiseki_board::build_target::can_bridge_refusal, read by the firmware build scripts (kiseki_fw_support::chip::can_bridge_refusal) and by the printer config (firmware_options::refuse_unbuilt: cargo build-fw, kiseki-printer check, real bring-up); lifting the H750 refusal is a change there plus its tests (kiseki-board tests_build, kiseki-config tests/bridge.rs, kiseki-fwbuild tests/printer.rs, kiseki-printer tests/oneshot_bin.rs check_reports_what_a_real_start_refuses). chip/h7.rs usb_in_abort already takes the part's USB core (USB_REGS: OTG_FS on the H750).


Hardware tests: hwtest 353 (ksk-be59: pins, clock, CCU bypass, enumeration on OTG_FS), hwtest 347 (ksk-87ae: toolhead session, flow control, faults, timestamps, tick), hwtest 348 (ksk-1typ: flashing through and of the bridge), under the CAN hwtest epic ksk-r7oy.

## Summary of Changes

- The chip rule `kiseki_board::build_target::can_bridge_refusal` takes every H7 part the firmware builds (H723 and H750); G0 refused with "built for the STM32H723 and STM32H750 only", F1 by ksk-pirk's shared packet SRAM rule, RP2040 for no CAN. The firmware build scripts, `cargo build-fw`, `kiseki-printer check` and real bring-up all follow it.
- No firmware logic changed: `can_bridge.rs` and `chip/h7.rs` now cite RM0433 Rev 9 / DS12556 Rev 8 beside RM0468 for each fact the driver uses (FDCAN/CCU/message RAM addresses p. 135, CCFG p. 2581 with reset value 0x0000_0004, CCE reset list p. 2462, TSCC.TSS = TIM3 p. 2527, FDCANSEL = HSE p. 413, NBTP/4..81 tq p. 2526, FDCAN1_IT0 p. 754, PB8/PB9 AF9 DS Table 8 p. 80, OTG_FS 9 endpoints / 4 KB Table 517 p. 2590, OTG IN registers pp. 2627, 2684, 2686). UNVERIFIED: the Zero's CAN transceiver, termination and crystal (board facts, hwtests 326/343).
- Image: `KISEKI_BOARD=sovol-zero-main KISEKI_CAN_BRIDGE=can cargo build-h750` 146 908 / 364 / 32 568 (16.1 % of 896 KiB, +12.1 KiB flash, +3.7 KiB RAM).
- Tests moved: kiseki-board tests_build, fw-support chip::can_bridge_tests, kiseki-config bridge (a_bridge_on_the_h750_is_built), kiseki-fwbuild printer (H750 from a config and board mode), kiseki-printer oneshot_bin check (H750 passes, a G0 bridge refused).
- AGENTS.md: H750 bridge build and clippy lines in the fw block, a `cargo build-fw sovol-zero-main --board --config-node 'bridge ...' --print` check line; docs: proposal "As built: the H750 bridge (ksk-px0s)", fw/README, config.md, 12-status, user guide (03, 11), decisions.md unsafe-register row (CCU address on both parts), board file comments.
