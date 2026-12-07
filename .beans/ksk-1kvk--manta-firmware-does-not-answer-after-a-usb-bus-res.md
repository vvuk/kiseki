---
# ksk-1kvk
title: Manta firmware does not answer after a USB bus reset (re-enumerates, then silent; fault LED)
status: todo
type: bug
priority: high
created_at: 2026-12-07T05:43:51Z
updated_at: 2026-12-07T05:43:51Z
---

Trident 2026-12-06: after the dwc2 hub reset (ksk-g0ot) the Manta re-enumerated (by-id node back, descriptors served) but never answered identify for 3+ minutes; status LED fast flash (fault). Only a power cycle recovered it, so the motors could not be released from the host. A bus reset must bring the link back (or leave the board safe and answering). Capture the RTT log over the J-Link (SWD works now: probe-rs attach --chip STM32H723ZETx <elf>, no reset) during a reproduction. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).

## Reproduced 2026-12-06 21:51 with RTT (coordinator)

RTT (probe-rs over the J-Link, re-attached without reset after the hub reset): `1070.07 USB disconnected`, `1071.82 USB configured`, then every status line shows `usb-handle 0` (no message handled) while the host's `identify` times out; motion tick, thermal, socket-bus chores keep running. Lead (unconfirmed): `rx_loop` (fw/kiseki-fw-stm32/src/usb_link.rs) waits for `motion::link_ready(UsbHandle)` before handling a request; both times the reset hit while a socket-line driver job was in flight (the homing current restore; `timeout waiting for kiseki/driver/reg`). `new_session` cancels the driver job; if the "previous request answered" state is not cleared with it, the loop spins on `link_ready` forever. Check that, and that a session end with an in-flight socket (DMA, ksk-exc3) job always leaves the link ready. SWD works for state reads (`probe-rs attach`, no reset). Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 3).
