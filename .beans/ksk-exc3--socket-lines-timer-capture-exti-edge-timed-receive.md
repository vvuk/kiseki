---
# ksk-exc3
title: 'Socket lines: hardware-timed transmit and receive (timer-paced DMA), reads during motion'
status: completed
type: task
priority: normal
created_at: 2026-11-28T05:29:06Z
updated_at: 2026-12-06T22:36:29Z
---

Optimisation: the Octopus socket software UART masks interrupts up to 1.41 ms for a read reply, so socket jobs run only on a quiet device. A TIM input-capture or EXTI-edge timestamped receiver would shorten the masked window and could allow status reads during motion. Only if runtime socket reads during motion are wanted. docs/tmc2209.md 'Socket lines'.



Hardware tests: hwtest 283 (ksk-i1va), hwtest 284 (ksk-iq0w), hwtest 285 (ksk-kvoz). Superseded and scrapped: hwtest 124 (ksk-k7n4), 129 (ksk-m6is), 131 (ksk-dmyl). Follow-up: ksk-jmxg (no thread-mode busy-wait, capture ending with the reply); ksk-jl3z (STALLGUARD_TUNE on socket lines) can now rely on reads during motion.

## Summary of Changes

- Mechanism (docs/tmc2209.md "Socket lines", with the pin analysis for both boards): neither U(S)ART nor timer capture covers every comm pin of the Octopus H723 or the Manta M8P V2.0, and EXTI edges need an interrupt to be timed (and only EXTI0 can trigger DMA), so both directions are timer-paced DMA: TIM7 + DMA2 stream 0 write one GPIO BSRR word per bit (recovery idle, frames, trailing high), TIM6 + DMA2 stream 1 sample the port's IDR at 16x for the whole transaction (echo + reply window), DMAMUX1 requests 70/69 (RM0468 Rev 3 Table 118). No interrupt enabled on the streams or timers (embassy's `init` already enables every DMA stream's NVIC line; streams 0/1 have no handler), no new `unsafe` (buffers are atomics); one masked section of two timer-start writes. Thread mode busy-waits (interrupts on) through the transmit phase and releases the line at the trailing level (460 us read, 807 us write), then awaits the capture. Transmit masking (87 us per byte, more than a 50 us motion tick) was judged not acceptable during motion and is gone too.
- `kiseki_fw_support::sw_uart` rewritten: `Timing::for_clock`, `tx_levels`, capture sizing, `sample_edges` (samples to edge times), `decode` (edge timestamps in, bytes or errors out; same checks as before: glitch start, framing, echo, reply and gap windows, truncation; wrapping times). 13 host tests against a simulated line and auto-bauding chip: every byte value with sampling jitter and counter wrap, +-4 % pass / +-8 % fail, wrong baud, dropped samples, glitches (600 randomised: never a wrong value), truncated reply and capture, stop bit low, stuck line, echo mismatch, late release, the slowest reply.
- Firmware: `socket_bus.rs` on the DMA engine (H723 only: build.rs refuses socket lines elsewhere); generated `SOCKET_LINE_PORT_PIN`; TIM6/TIM7/DMA2_CH0/CH1 tokens taken in main.rs.
- fw-core: the quiet-device rule removed (`socket_quiet`, `take_socket_job`, the `socket_taken` shared word, the `SocketBusy` refusals of stream start, group join, trigger arm and pin toggle). A socket job now follows the board-bus rules (reads any time, writes refused while that motor is enabled or moving). No wire or evaluator change; `SocketBusy` stays on the wire, no longer produced (proto docs updated).
- Simulator takes socket jobs like board-bus ones; host `Busy` message reworded; kiseki-machine tests updated (`octopus::socket_reads_run_during_motion_and_while_a_group_is_joined`: DRV_STATUS read every 10 ms during a move, motor 0 streaming; `sensorless::a_register_write_while_a_stop_group_is_armed_follows_the_board_bus_rule`).
- Docs: tmc2209.md, protocol.md, firmware-contexts proposal, dev chapters 05/06, 12-status, fw/README, board-definition, user guide 05.

## Review fix round (2026-12-06)

- Line release vs reply: the claim that the line is always released before the reply holds at SENDDELAY 2 only; at the reset SENDDELAY 0..1 (69 us) a release delayed by stacked preemptions (FDCAN interrupt body plus a tick) can overlap the reply's start bit: a failed read, never data (new decoder tests with the overlap modelled). Docs reworded; hwtest 283 case (d); open-drain drive recorded in ksk-jmxg.
- DMA errors: FEIF (FIFO overrun/underrun, the flag direct mode can set) and TEIF fail the transaction; DMEIF dropped (needs MINC = 0; RM0468 Rev 3 p. 632).
- DMB (`fence(SeqCst)`) instead of a compiler fence where the buffers are handed to and taken back from the DMA.
- kiseki-machine: the `Busy` hint and the STALLGUARD_TUNE refusal text reworded (refusal kept, now naming ksk-jl3z).
- Docs: quiet-device wording, hwtests 127 and 128, the triggered-stops latency note, image sizes.
- Decoder tests from the review made permanent: dropped-sample sweep, long glitches, release margin at SENDDELAY 0, garbage input.
