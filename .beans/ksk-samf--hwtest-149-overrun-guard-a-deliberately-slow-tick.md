---
# ksk-samf
title: 'hwtest 149: Overrun guard: a deliberately slow tick trips it, USB stays up (ksk-2823)'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-09T18:04:33Z
parent: ksk-e56h
---

Hardware test 149 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 149" or "#149" mean this bean).

Implementation: ksk-2823

- [ ] **Closes:** ksk-2823 (guard on hardware), user requirement "USB must
  always come up" (docs/decisions.md, 2026-11-28).
- **Equipment:** USB to the host; debug probe for the log (optional);
  meter on a heater MOSFET gate and a driver EN. **No printer config, no
  motor, heater or fan configured; motor power (VM) off**, so nothing can
  be energised while a meter is on a gate.
- **Do:** flash the slow-tick image
  (`cargo build-fw btt-skr-mini-e3-v3.0 --board --features slow-tick-test`, then
  Katapult as in #17 or `probe-rs run --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32`);
  wait 10 s; then, in this order:
  `$DEVICE --serial $DEV identify`; `$DEVICE --serial $DEV motor enable 0`;
  `$DEVICE --serial $DEV driver attach 0`; `$DEVICE --serial $DEV clear-fault`;
  `$DEVICE --serial $DEV identify`; `$DEVICE --serial $DEV bootloader`; flash
  the default image back.
- **Expected:** USB enumerates (the slowing starts 5 s after boot). At
  5 s the log shows `motion tick over budget (8 in a row or the 64-tick
  window above 7/8; last N device ticks, period 400): TickOverrun ...`
  with N about 800-850 (the body spins to two periods from entry; the cost
  is read again after the lock), and then every 10 s `motion tick overrun
  guard tripped (TickOverrun) ...`. The status LED switches to three
  100 ms flashes, then 1 s dark. Both gates stay inactive throughout. The
  first `identify` answers and prints
  `fault reported: Fault { source: System, code: TickOverrun, severity: Shutdown, ... }`
  (the fault goes out with the first reply after the trip; a later
  `identify` does not print it again). `motor enable 0` and `driver
  attach 0` fail with an error naming `Faulted` (refused at the source); `clear-fault` prints
  `no fault was latched` (latched until reset; it clears nothing); the
  second `identify` answers (the LED is the lasting sign of the trip);
  `bootloader` is accepted and Katapult enumerates. With
  `--config-node 'firmware { watchdog #true }'` the board keeps running (no IWDG reset: the
  supervisor still sees motion ticks and feeds it).

Note (ksk-bg41, driver-table slice 3): `kiseki/driver/attach` and `kiseki-device driver attach` are gone (the command now fails naming cargo build-fw). Build the image with the modules instead (a printer config naming them, or board mode with --config-node 'firmware { socket-modules "..."; }'); `driver info` then shows each one, gated until `driver setup`. A soldered line driver (Sovol Z) is in every image of its board. Images built before slice 3 are refused (SCHEMA_HASH changed): rebuild. Slice 4 (ksk-qu3g) rewrites the steps.
