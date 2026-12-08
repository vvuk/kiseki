---
# ksk-px0s
title: CAN bridge on the STM32H750 (Sovol Zero main board as the host's CAN interface)
status: todo
type: task
priority: normal
created_at: 2026-12-08T20:00:54Z
updated_at: 2026-12-08T22:44:14Z
parent: ksk-pg52
blocked_by:
    - ksk-dobv
    - ksk-dkgu
---

The Sovol Zero's main board (STM32H750) as the host's USB-to-CAN bridge, as on the Manta: the same gs_usb core (kiseki_fw_support::gs_usb, ksk-hy0x) and the same bridge driver and tasks (can_bridge.rs, ksk-dkgu) built for the H750, with its own pins (PB8/PB9, docs/can-bridge-proposal.md 'Build plan'). Needs H750 firmware support first (ksk-dobv) and the H723 bridge (ksk-dkgu).

To check against RM0433 (the H742/743/750/753 reference manual), all UNVERIFIED until read: the FDCAN instance and its kernel clock options on the H750 (fdcansel source, the Sovol board's crystal frequency) and so the BT_CONST limits (the 4..81 tq bit-time range); message RAM size and sharing between FDCAN1/2 and the layout's fit (the H723 layout is 234 words); the clock calibration unit (CCFG.BCC reset state, bypass); INIT/CCE reset behaviour of TXBRP/TXFQS/TXEFS that the MODE reset relies on (RM0468 Rev 3 p. 2508 on the H723); TSCC.TSS timestamp sources (TIM3 on the H723) and the H750 images' embassy time driver; the pin alternate function for FDCAN on PB8/PB9 (the H750 datasheet). USB core: the H750's OTG (FS or HS-with-FS-PHY port the board wires), its endpoint count and FIFO RAM against the bridge's EP0 + 3 IN + 2 OUT, and whether embassy-usb-synopsys-otg offers the per-endpoint IN abort the MODE reset uses (ksk-dkgu). Image size against the flash ksk-dobv decides on (user decision 2026-12-08 recorded there: the H750 treated as having 1 MiB of flash, the application at 0x0802_0000 behind Katapult, 896 KiB for the image).

Hardware tests: added when built (the H723 ones, hwtests 316-322, are the model).

Note from the ksk-dkgu fix round: the chip rule is one function, kiseki_board::build_target::can_bridge_refusal, read by the firmware build scripts (kiseki_fw_support::chip::can_bridge_refusal) and by the printer config (firmware_options::refuse_unbuilt: cargo build-fw, kiseki-printer check, real bring-up); lifting the H750 refusal is a change there plus its tests (kiseki-board tests_build, kiseki-config tests/bridge.rs, kiseki-fwbuild tests/printer.rs, kiseki-printer tests/oneshot_bin.rs check_reports_what_a_real_start_refuses). chip/h7.rs usb_in_abort already takes the part's USB core (USB_REGS: OTG_FS on the H750).
