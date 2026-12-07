---
# ksk-nsy9
title: 'hwtest 265: logging-off EBB36 image boots, identifies over CAN and shows the LED patterns; a logging-on rebuild logs over RTT'
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:24:45Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-r7oy
blocked_by:
    - ksk-2tm4
    - ksk-qpw4
    - ksk-3jz7
---

Hardware test 265.

Implementation: ksk-npum

Needs first: hwtest 076 (first CAN identify, ksk-2tm4), 012 (status LED
patterns, ksk-qpw4), 160 (EBB36 at the size profile, ksk-3jz7).

- **Equipment / Setup:** an EBB36 V1.2 with a USB-CAN adapter (can0 up
  at 1 Mbit/s) and a debug probe on SWD; the Trident config
  (`configs/printers/trident-manta-ebb36.kdl`, device `tool`).
- **Do:**
  1. `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device
     tool` (logging off, the default at 128 KiB: `--print` shows
     `log "off"` and `DEFMT_LOG=off` in the command); flash it; run
     `kiseki-device devices --can can0` and a bring-up of the config.
  2. Watch the status LED: 2 flashes without a host, 1 s on / 1 s off with one, the fault pattern
     after a fault (for instance host loss), and steady on after a panic
     (a `--features panic-test` image built the same way: outputs safe,
     LED steady, then the watchdog reset).
  3. Add `status-pin "<a free pin>"` and `log #true` to the device's
     `firmware { }` node (frees PA13/SWDIO for the probe), rebuild,
     flash, attach `probe-rs` and check the defmt lines over RTT (boot
     lines, the 10 s statistics lines).
- **Expected:** the logging-off image boots, is discovered over CAN and
  passes the bring-up (its build hash is the config's); the LED patterns
  are as hwtest 012 describes, the panic image lights it steadily; the
  logging-on rebuild has another build hash (only `log` differs in
  `--print`) and streams the boot and statistics lines over RTT.


## Observation 2026-12-05 (hwtest 268)
A logging-off EBB36 CAN image (hash 0xdff0651322b01d1d, board mode, id trident-ebb36-t1) booted on Trident toolhead 1 and was discovered over CAN, but latched InterruptPriority 1 s after boot (ksk-azro), so no bring-up is possible yet. LED not observed.
