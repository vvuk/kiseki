---
# ksk-no9u
title: 'H723: CAN link (FDCAN1 classic 1 Mbit/s on PD0/PD1)'
status: todo
type: task
priority: normal
created_at: 2026-11-28T03:38:41Z
updated_at: 2026-12-08T19:44:00Z
parent: ksk-dg21
---

The H723 image builds USB only; build.rs refuses KISEKI_LINK=can for non-G0 chips. Needed: FDCAN1 interrupt names (FDCAN1_IT0/IT1) per family in build.rs, rcc.mux.fdcansel = HSE (12 MHz: 12 quanta at 1 Mbit/s via kiseki_fw_support::can_timing), check can_link.rs's direct register use (TXBRP/TXBCR/TXBTO/TXFQS/IR/PSR/ECR, the 3-buffer assumption: min(2) on TXFQS.TFQPI) against the H7 FDCAN (pac can_fdcan_h7, message RAM shared by FDCAN1..3, embassy's H7 message-RAM layout), and a per-boot nonce source for the H7 (entropy.rs uses ADC1 internal channels and TIM16/LSI capture, G0 specifics; an H7 port could use ADC3 noise and HSI-vs-HSE jitter via LPTIM1 as in chip/h7.rs). Also the PD0/PD1 alternate-function number (board file UNVERIFIED). Hardware test: CAN through the MCP2542 at 1 Mbit/s.


Note (2026-12-08): the CAN bridge (ksk-dkgu) brings up FDCAN1's kernel clock (fdcansel = HSE), the H7 interrupt names and PD0/PD1 (AF9, DS13313 Rev 5 Table 8) first, with its own driver; this bean is independent of it and can reuse those pieces. It is not a prerequisite of the bridge.
