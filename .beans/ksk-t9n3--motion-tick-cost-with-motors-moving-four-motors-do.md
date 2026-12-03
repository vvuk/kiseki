---
# ksk-t9n3
title: 'Motion tick cost with motors moving: four motors do not fit the 20 kHz tick on the G0'
status: completed
type: bug
priority: critical
created_at: 2026-11-29T08:06:18Z
updated_at: 2026-12-02T12:00:00Z
---

Bench stream on the SKR Mini (2026-11-29, see ksk-9l68 for the table): one moving motor adds about 80 device ticks per tick (idle 53 -> 134-138 of 400); four motors replaying the test print cost 546 and fault (Late) within three ticks; each segment start costs 1400-1550 in one tick; enqueue handling holds the device lock up to 4517 ticks; entry lateness saturates its counter. The evaluator's per-tick step itself is three 64-bit additions and a shift, so most of the cost is around it.

- [ ] Profile the moving path with the bench image (per-phase and per-motor), find where the 640 cycles per motor per tick go.
- [x] Segment start: no validation or wide arithmetic in the interrupt (validated at enqueue). Measured: start spike 1524 -> about 240.
- [x] Enqueue: validate outside the device lock (built; hold measurement pending, #163).
- [ ] Target at 20 kHz on the G0: four motors typical under 50 % of the period, no tick over the period at a segment start.
- [ ] Each change measured on hardware with the bench image before the next.

## Stop 1 on hardware (2026-11-29, SKR Mini, level 2, period 400)

a: tick max 366, typical 141/145/155, fast 238 / 93-97-102, start ticks
236, overruns 0, bit-exact. d: tick max 474, typical 139/141/149, fast
425 / 91-94-99, start ticks 240, overruns 3, bit-exact. b run 1: device
latched `Motor(2) SequenceGap` (expected 94, got 95) while queuing; run
2: 337 overruns, host timed out on `kiseki/system/timing`. Before stop 1:
a 138/106/1557, d 134/102/1421, overruns 31 and 987. Lock holds: usb-handle
855 (a), 3255 (d). Reading: start spike fixed; the steady cost of one
moving motor (fast typical 97 vs idle 25: about 70 device ticks, 560
cycles) did not move. Table in #163.

## After stop 1 (branch movecost, not measured yet)

- Enqueue work before the lock (`SegmentWork`); lateness statistic fixed
  (longest single delay, lost ticks counted); counters for received-frame
  drops and segment-request hold/work; `check-tick-code.sh` guard.
- Static path count (disassembly of `fast_path_busy`): one moving,
  non-stepping motor executes about 85 instructions in its own loop body
  (advance: 4 x 64-bit state in memory, 13 loads, 10 stores, 1 literal
  load), but the busy fast path as a whole is about 350 instructions
  against the idle path (timed-wake scan of 8 slots, news checks, 4 motor
  iterations, groups, summary, reports), about 40 of them literal-pool
  loads from flash (each a data read at 2 wait states) and about 25 taken
  branches (prefetch refill). 560 cycles / 350 instructions = 1.6 CPI,
  plausible for an M0+ at 2 WS: the earlier 70-instruction count was the
  motor body only. Unconfirmed until the bench-lean and tick-in-ram runs.
- SequenceGap (b run 1): detail 0x005E005F = expected 94, got 95: segment
  94 never accepted. With the host's window (`next - done < depth`, done
  from completions) the ring cannot overflow, and no other refusal
  applies before a fault or a stop; the remaining causes are a dropped
  received frame (now counted: `received frames dropped`) or a refusal
  whose reply was lost in a full transmit channel. Not reproduced on the
  simulator (`--sim-bench` profile b streams clean). Next run decides.


## Round 2 (branch movecost, up to `b3bd30b7` and tests/docs after; not measured)

- Busy fast path gate, one-pass motor loop, step hand-over out of line,
  segment-start position check (`PositionMismatch`), host ends a stream on
  a wire error reply, Motion-page diagnostics (`rx_bad`, `tx_dropped`,
  `rx_reset`).
- Static counts (SKR, level 2, instructions / literal loads, fe319bc0 ->
  b3bd30b7): fast_path_busy head 43/7 -> 31/5, tail 23 -> 17, motion
  setup + post-loop 53/10 -> 26/4, 3 inactive motor slots 51/3 -> 38/1,
  moving motor without a step ~89/5 -> ~79/2, a step 33 inline -> 5 +
  `step_out`, start_segment 110 -> 145 static (~6 more executed). Fixed
  busy part above idle about 170 -> 110 (target 60 fixed + 45 per motor
  not reached: 64-bit d-term loads/stores and spills). Guard counts:
  fast_path_busy 1482, start_segment 145, segment_done 143, SysTick 3453,
  emit_pending 638, pulse_run_one 50.
- Equivalence with the frozen pre-change evaluator (test-only
  `kiseki-motion-eval` `reference` module): no accept/reject, error or
  value difference over 200 000 random cases, extremes and every class's
  limit/limit+1.
- Hardware plan: #163 "Next run: plan" (seven saved ELFs, cli per
  commit, profiles a, d, b, then c).

Open:
- [x] Hardware run of #163's plan (2026-11-29, results in the coordinator's checkpoint; profile b failed on every image: fixed in round 4).
- [x] CAN reassembly drops into `RX_DROPPED` (review finding 3, firmware; round 4).
- [x] After the hardware run: `SegmentWork::compute` `#[inline(never)]` and
  used by the inline fallback (round 4; at the round-4 transmit fix: SKR
  text 142 992 -> 139 784, -3 208 B; EBB36 CAN 99 400 -> 99 228, -172 B;
  EBB36 CAN + probe 111 128 -> 110 956, -172 B); tick-in-ram functions by
  exact v0 path, an ASSERT per function and one on the copied size (minor
  5; `motion::step_out` added, `flush_steps` dropped: inlined); `pos_check`
  comment corrected.
- [x] User decision: `tick-in-ram` for the normal build: DECIDED
  2026-11-29, a board build option, default on (round 4, Task C).

## Round 4: the four-motor stream failure (2026-11-29)

Root cause (reproduced bit-for-bit on the simulator before the fix: motor
0 `SequenceGap` detail 0x4D004E = expected 77, got 78, as on hardware):

- Device: the 8-slot transmit channel drains at USB speed while the
  receive loop answers requests at once, so most replies of the
  stream-start burst (4 x 63 enqueues) were dropped (`tx_dropped`; 22 of
  profile a's 31-request burst).
- Host: the bench (and the print-time queue) matched enqueue replies by the
  1-byte request seq alone. A stale entry whose reply was lost took a reply
  256 requests later, crediting another motor's completion count to motor
  0: the host overfilled its queue (`QueueFull` at 77, the gap at 78). One
  motor never shows it (same counter).

Fix: replies are never dropped (topics through `Outbox::grant_topic`, the
last `REPLY_RESERVE` = 2 slots for replies, every answering firmware task
waits for room first: `outbox::wait_room`); fault records refused by the
outbox stay queued; host matches replies in order with at most 128
outstanding (`kiseki_host::inflight`, used by the bench and the print-time
queue). Simulator: `SimConfig::tx` / `SimTx` models the bounded, rate-
limited transmit path. Tests: `profile_b_survives_lost_replies_on_the_old_transmit_path`,
`profile_b_loses_no_reply_on_the_firmware_transmit_path`,
`refused_segment_mid_stream_is_reported_and_nothing_more_is_sent`
(finding 4), fw-core `topics_leave_the_reply_reserve_and_are_kept_until_sent`,
kiseki-host inflight unit tests. Hardware: #164.

- [ ] Hardware #164: profile b on the SKR with the round-4 bench image.

## Round 4, tick from SRAM as a board build option (Task C)

- `mcu { tick-in-ram #true|#false }` (kiseki-board, not hashed),
  `KISEKI_TICK_IN_RAM=on|off`; default on for the G0, off and refused on
  the H723 (OPEN). The `tick-in-ram` Cargo feature is gone.
- Layout: `.kiseki_ramtext` `INSERT BEFORE .text`, load image after the
  vector table (no reserved region, no `.bin` padding, size budget counts
  it). Boot copy verifies every word; failure = boot check `RAM_CODE`,
  no SysTick, no watchdog, link up (`boot-ramtext-test` fakes it).
- Sizes and RAM per image: fw/README "Tick from SRAM" (flash +0.6..0.8
  KiB, RAM +8.2 KiB EBB36 .. +12.6 KiB SKR). EBB36 + probe at 91.1 %:
  exception raised 90 -> 92 % (PROPOSED).
- check-tick-code.sh reads function ranges from the symbol table and
  counts thunked calls: same counts from flash and SRAM.
- [ ] Hardware #165: normal SKR image with the tick from SRAM, and the
  `boot-ramtext-test` lock-out.


## Hardware 2026-11-29 on e52ca555 (recorded in #164, #165)

Profiles a, b, d done; b (four motors) 60 s bit-exact, 0 replies lost,
from SRAM and from flash (numbers in #164). Normal SKR image from SRAM
enumerates and answers identify (#165, rest still owed). Profile c
fails at once on both images with `System/Late` (detail 4 236 / 6 172).

## Profile c diagnosis (bounded, from code; no hardware)

Not a bench start-margin issue: the bench starts every stream 300 ms
ahead with synchronous StartStream requests, and a start in the past is
refused at StartStream (a reply), not raised as a fault. `System/Late`
comes from only one place, the motion interrupt's overrun monitor
(`motion.rs` `note_overrun`: body cost over the 400-tick period for
`OVERRUN_FAULT_TICKS` ticks in a row while moving; detail = cost of the
last one). So it is **tick cost**. Profile c drives four motors at 25
steps/tick: the parallel slot loop costs 25 slots x ~73 cycles (~228
device ticks, counted, not measured) on top of the four-motor evaluation
(typical 176, max 730 in profile b). The sum is at or above the period
on every tick, so the monitor trips on the first run of consecutive
ticks. The reported 4 236 / 6 172 (530 / 770 us, 10-15 periods) is more
than this static model explains; the next step is a `tick-profile`
bench image on profile c (phases per tick) to see where a single tick
spends that. Not optimised here (task brief); the step limit 25 stands
or falls with hardware test #73 (`step.rs` `MAX_STEPS_PER_TICK`).

## Round 4 review fix round (major 1, minors 2-8)

- Major 1: `kiseki_fw_support::tx_room` (session number + waker
  registry; host tests `host_leaves_while_device_waits_for_room`,
  `new_session_receives_nothing_from_the_old_one`,
  `room_freed_wakes_waiter_and_room_is_granted`). USB: the receive loop
  races the wait against the line state; the transmit loop aborts a
  write when the session ends and ends the session itself on a write
  error (disconnect, bus reset); every session end clears the queue.
  CAN: only a completed node message waits (after reassembly);
  `end_session` replaces the link's own session counter.
- Minor 2: one out-of-line `poll_room`, woken by the transmit task (no
  50 us timer). Flash not given back: +0.9..1.7 KiB (fw/README).
- Minor 3: `TopicSeq::peek`/`advance`: refused topics take no number
  (fw-core test extended).
- Minor 5: the print-time queue ends the run on a lost reply with the
  cause; `SimOptions::tx`; test `kiseki-machine/tests/tx_backpressure.rs`.
- Minor 6: `InFlight::push` drops an entry whose seq is reused (and all
  older) as lost; unit test.
- Minor 8: EBB36 + probe 91.8 % after minor 2: 92 % kept PROPOSED.
- Minor 4: bean ksk-ppyp. Minor 7: assumption in protocol.md, #166.
- [ ] Hardware #166: session end and back-pressure on USB and CAN.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 164 (ksk-7abj, todo)
- hwtest 165 (ksk-tlnm, todo)
- hwtest 166 (ksk-n78j, todo)
