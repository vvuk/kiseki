---
# ksk-52un
title: A stream that fills its device's CAN path gets every queued move on the machine refused
status: completed
type: bug
priority: normal
created_at: 2026-12-07T05:17:13Z
updated_at: 2026-12-07T05:49:53Z
parent: ksk-2xzs
---

**DECIDED neither (user, 2026-12-06): accepted behaviour.**

Found in ksk-dq4h (delta review of ksk-qrcv); reach corrected by its review (N2). While an accelerometer stream fills its device's CAN transmit path (3200 Hz on 1 Mbit/s, 1600 Hz on 500 kbit/s in the simulator's CAN model), every reply of that device waits behind what the path holds (up to 3 batches: 8.1 ms at 1 Mbit/s, 16.2 ms at 500 kbit/s). The streaming device's clock uncertainty reaches 1.5 to 9.7 ms against the 350 us limit, and any queued move on the machine is refused before anything is sent, X/Y on another board included (`queue.rs` `start_run` checks every device that has a motor). That is a machine fault: everything halts, heaters off, nothing left energised or half-queued. Seen before and after the ksk-dq4h fix. At 1600 Hz on 1 Mbit/s it does not happen (moves run, no sample lost).

A resonance sweep is itself motion, so at those rates a measurement cannot run at all as things stand; keeping the sweep off the streaming device's motors does not avoid it. Heater control and the stream's own timing fit do not use the clock model; lining the samples up with motion on other boards does, and inherits a few milliseconds of offset.

The three options:

- (b) refuse on CAN the rates above the known fit (config, measurement pre-flight or device): 3200 Hz would be unavailable on CAN, though user decision 4 made it available. Filed as ksk-aohv;
- (c) a protocol change that timestamps clock samples at transmission, so a busy transmit path no longer degrades the clock model. Filed as ksk-3lkv;
- neither.

**DECIDED neither** (user, 2026-12-06). It is acceptable that a stream which fills its CAN path makes the machine fault with "clock model too poor" when a move is queued: the fault is clean, and the user fixes it in the config by choosing a rate that fits (1600 Hz at 1 Mbit/s is the CAN rate known to fit).

docs/resonance-measurement-proposal.md section 10 item 11, 13.1 and 13.3.

- [x] user decision

## Summary of Changes

Decision recorded (proposal, config.md, config warning text, status). No behaviour changed; nothing remains under this bean.
