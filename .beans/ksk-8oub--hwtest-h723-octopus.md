---
# ksk-8oub
title: "hwtest: H723 Octopus"
status: todo
type: epic
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware tests of this area, one hwtest bean each (`beans list -S hwtest`). Common setup: `docs/hardware-test-queue.md`.

## From the queue section "Octopus V1.1 H723 first power-up (106-115)"

Firmware: `cargo build-fw btt-octopus-v1.1-h723 --board`
(STM32H723ZE, `thumbv7em-none-eabihf`, USB, Katapult at `0x0802_0000`;
`fw/README.md` "Octopus V1.1 H723"). The image drives all 8 sockets as
motors (STEP on four ports, ksk-kv0j; tests 116-121; keep driver modules
out until 116), no CAN (ksk-no9u), no probe bus
(ksk-19g5); heaters BED/HE0..HE2, fans FAN0..FAN3 and thermistors
TB/T0..T2 are usable, HE3, FAN4 and FAN5 are held off and T3 is sampled
but not reported (ksk-fqp8). Bean ksk-rm47.

The order is a safe first power-up: run the tests in this order and stop
at the first unexpected result. Do test 74 first. Until test 113, no
driver modules in the sockets and no heaters, fans or thermistors
connected (resistors from test 112 on, lamp loads only in 113). The
watchdog is established (110) and the outputs are measured in every
state, the refusal and reset-loop states included (111), before any load
is switched.

## From the queue section "Octopus V1.1 H723 step output (116-121)"

Firmware as for 106-115 (all 8 sockets are motors; bean ksk-kv0j). Run
after 115. Driver modules (TMC2209 in step/dir mode, current set on the
module's potentiometer: no driver configuration over the socket lines,
ksk-4jsr) only from 118 on; 116 and 117 with empty sockets.

## From the queue section "Octopus V1.1 H723 socket lines (122-131)"

Run after 121. Modules in UART mode (fw/README "Octopus V1.1 H723"); bean
ksk-4jsr.
