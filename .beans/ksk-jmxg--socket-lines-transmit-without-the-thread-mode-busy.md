---
# ksk-jmxg
title: 'Socket lines: transmit without the thread-mode busy-wait, capture ending with the reply'
status: todo
type: task
priority: low
created_at: 2026-12-06T22:36:03Z
updated_at: 2026-12-06T22:36:03Z
---

Optimisation follow-up of ksk-exc3 (docs/tmc2209.md "Socket lines"). Today the socket task busy-waits in thread mode (interrupts enabled) through the transmit phase (460 us for a read, 807 us for a write) because the line must be released before the module replies (8 bit times at SENDDELAY 0..1); USB and the link's transmit path (a triggered stop's report and relay) wait that long. And the capture always runs its full worst-case length (1.81 ms for a read) even when the reply ended earlier. Ideas: await most of the transmission and busy-wait only its last bit times (needs a bound on the executor's resumption delay), or release the line in hardware; decode the capture while it runs (read NDTR) and stop at the last reply byte. Only if measurements (hwtest 284) show the thread-mode hold matters.

## Open-drain line drive (from the ksk-exc3 review, 2026-12-06)

Drive the socket line open-drain (GPIO OTYPER = open-drain, pull-up on) instead of push-pull while transmitting. A BSRR "set" word then releases the line instead of driving it high, so the line is free at the end of the last stop bit by construction:

- no timed release, so no thread-mode busy-wait (the 460/807 us hold goes away; the task can await the transmit count);
- the module's reply can never meet a driven MCU high. Today, at the module's reset SENDDELAY 0..1 (reply 69 us after our last stop bit; a read after a motor-supply cycle before the host rewrites SLAVECONF), a release delayed by stacked preemptions (e.g. the FDCAN interrupt's masked body, estimated 20..90 us, plus a motion tick up to 43.75 us) lets the MCU's push-pull high fight the module's start bit for tens of us: a failed read, never wrong data, but a short contention between two outputs.

To check first:

- the pull-up on each board's line: the Octopus has only the MCU's internal ~40 kOhm (no resistor named in the board file); the Manta has the level shifter's 470 Ohm to 3.3 V (MCU side) and 806 Ohm to 5 V (module side);
- what sits on the Octopus V1.1's DRIVERn_CS nets: its board file names nothing (the V1.0/V1.1 schematic, sheet 1); note that the Octopus Pro schematic in the reference folder (a different board) routes DRIVERn_CS through a TXS0104E auto-direction translator, whose one-shot edge accelerators and ~4 kOhm pull-ups would change both the contention and the open-drain rise time; check that the V1.1 has none;
- any series resistor on each board's comm lines and on the modules (the TMC2209 reference circuit puts 1 kOhm in series with TXD, Rev. 1.09 fig. 4.1, p. 21), per schematic;
- the rise time at 115200 with the receiver sampling at 16x: with ~40 kOhm and the line's capacitance (module, trace, analyser), the rising edge must reach the input threshold well inside a bit (8.68 us) and before the bit centre the module samples; measure on the analyser (Octopus first). A slow rise moves our rising edges late, which the echo check (`BadEcho`) and the chip's own sampling would see;
- whether the Manta's level shifter, already open-drain by nature, behaves the same with the MCU side open-drain.
