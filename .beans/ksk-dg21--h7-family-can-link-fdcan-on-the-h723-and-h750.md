---
# ksk-dg21
title: 'H7 family: CAN link (FDCAN) on the H723 and H750'
status: todo
type: feature
priority: normal
created_at: 2026-12-08T19:20:45Z
updated_at: 2026-12-08T19:44:03Z
---

The CAN link (`can_link.rs`, FDCAN in classic CAN at 1 Mbit/s) is built for the STM32G0 only; `fw/kiseki-fw-stm32/build.rs` refuses `KISEKI_LINK=can` on other families. Build it for the H7 family: H723 (Octopus, Manta M8P) and H750 (Sovol Zero main board).

ksk-no9u holds the H723-specific part (FDCAN1 on PD0/PD1, its pin alternate function, the MCP2542 test) and lists the family work: FDCAN interrupt names per family in build.rs, the FDCAN kernel clock (`rcc.mux.fdcansel`, bit timing from `kiseki_fw_support::can_timing`), `can_link.rs`'s direct register use checked against the H7 FDCAN (message RAM shared by FDCAN1..3, embassy's H7 message-RAM layout, the 3-buffer TX FIFO assumption), and a per-boot nonce source on the H7 (`entropy.rs` is G0-specific).

Sovol Zero: FDCAN on PB8/PB9 at 1 Mbit/s (stock config, user's printer). There the board is also the host's USB-to-CAN bridge (ksk-pg52), which has its own FDCAN driver and does not need this bean (user, 2026-12-08); this bean is the plain CAN device link, independent of the bridge.

## Todo
- [ ] family-level CAN link on H7 (build.rs gate, interrupts, clocks, register checks, nonce)
- [ ] H723 pins (ksk-no9u), H750 pins PB8/PB9
- [ ] hwtest beans
