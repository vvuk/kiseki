---
# ksk-on50
title: Soldered TMC2209 on a dedicated single-wire line (Sovol Zero Z on PA6)
status: in-progress
type: feature
priority: normal
created_at: 2026-12-08T20:02:18Z
updated_at: 2026-12-09T01:05:54Z
---

The Sovol Zero main board's Z driver is a soldered TMC2209 on its own single-wire UART line PA6 (address 3, sense resistor 0.150 ohm, from the stock config); PA6 is not a USART pin. Kiseki's board format and host configure a TMC2209 on a dedicated line only for a socket (`driver "socket" { comm-pin }` plus the printer config's module), and a soldered `driver "tmc2209"` only on a `uart-bus`. The firmware's socket-line path (timer-paced DMA to the GPIO port, H7 only) would carry it; the H750's DMA1/DMA2 reach the GPIO ports (RM0433 Rev 9 Table 3, p. 104).

Needed: board vocabulary for a soldered TMC2209 with `comm-pin` (address and sense resistor as board facts), the host attaching and configuring it like a socket module, the board file `configs/boards/sovol-zero-main.board.kdl` updated (its Z stepper has no `driver` node now), hwtest beans. Found while building ksk-dobv.
