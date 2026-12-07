# Handoff: ksk-dq4h, delta review of ksk-qrcv (D1 to D4)

Bean ksk-dq4h (bug, parent ksk-2xzs). Review:
`~/proj/kiseki-docs/reviews/ksk-qrcv-delta-review.md` (experiments in
`ksk-qrcv-experiments/delta/`). Slice 3 was already on `main`, so this is a
new branch `accel-outbox` on `main` 81afe1672549: one commit for the code
and tests, one for docs and beans. Nothing here has run on hardware.

## Per finding

### D1 (should-fix): the stream starved the device's other messages

**Reproduction.** `crates/kiseki-host/tests/accel_can_share.rs` (the
reviewer's experiment as a test: the simulated CAN link, a hotend held at
60 °C by a bang-bang loop on the streaming device, the firmware's CAN drain
model). On `main`'s code, 10 s streams: the longest gap between thermal
reports **3.25 s** (3200 Hz, 1 Mbit/s; 4 reports in 10 s) and **2.76 s**
(1600 Hz, 500 kbit/s; 1 or 2 reports), a `HeaterDeadline` warning 19 ms and
34 ms after its deadline, 50 to 60 stream frames ahead of a latched fault.
With the simulator's CAN path holding the two datagrams the firmware's holds
(D2) and the old enqueue rule, 120 s streams: gaps of **8.7 s** and **61 s**,
35 and 5 reports, the warning 25 and 44 ms late. Credits, measured here for
the first time (`credits_for_a_motor_on_the_streaming_device_are_not_starved`,
a motor queue streamed by `kiseki_host::motion::Streamer` for 3 s during the
stream): 3 Credits, one gap of **2.85 s** and one probe (the streamer had to
ask for the position; no underrun only because the probe rescued it).

**Fix (option 1 of the brief, with the bound at one batch).** A new
`Outbox::grant_stream` (fw-core, `where Self: Sized`, so not in any vtable
and absent from images that stream nothing), default `grant_topic`. A
bounded outbox grants it only while no more than `STREAM_QUEUED_MAX` (0)
datagrams are queued: the firmware's `ChannelOutbox` (`fw/kiseki-fw-stm32/
src/outbox.rs`, shared with the RP2040 image) and the simulator's outbox
implement it; `flush_accel_batches` publishes through it. So the stream
holds at most one datagram of the queue, and every other producer finds a
free topic slot at each drain whatever the link's speed. A refused batch
waits in its buffer (samples that then find every buffer full are dropped
and counted, as designed) and is no longer counted in `tx_dropped`. Why
this is enough without option 2: the stream cannot refill "its" slot while
anything else is queued, and the topic share has 5 slots, so a thermal
report, a Credit or a fault record always has room; nothing is reordered,
no priority queue. The change outside the stream's own path is the new
trait method and its two implementations; existing grants are unchanged.

**Bounds and the tests that hold them** (all on the simulated CAN link,
the sensor nominal and 10 % fast, at 3200 Hz / 1 Mbit/s and 1600 Hz /
500 kbit/s drained by the firmware's path model, and 1600 Hz on a 1 Mbit/s
bus drained at 500 kbit/s; each the path slower than the stream):

| claim | bound | measured | test |
|---|---|---|---|
| thermal report gap over a 120 s stream | 300 ms (period 250 + 50) | 252 ms, 480 reports | `accel_can_share::thermal_reports_and_fault_records_keep_their_time_behind_a_stream_on_a_slow_can_link` |
| non-latching fault record (`HeaterDeadline`) after its deadline | 50 ms | 8.6 ms (1 Mbit/s), 14.3 ms (500 kbit/s) | same |
| Credits of a motor queue on the streaming device | no probe, no underrun | 0 probes. Best (3200 Hz / 1 Mbit/s): 38 Credits, longest gap 141 ms (no stream: 80, 44 ms). Worst (500 kbit/s): 11 Credits, longest gap 838 ms (no stream: 67, 52 ms) | `accel_can_share::credits_for_a_motor_on_the_streaming_device_are_not_starved` |
| latched `Fault` | 3 batches, 30 frames; 8.1 ms / 16.2 ms | 30 frames, 7.9 ms / 13.9 ms | `accel_can::a_fault_waits_behind_at_most_three_batches_of_a_stream_on_can` (was "six") |
| hotend held through a 120 s stream (machine, CoreXY EBB36 on CAN) | 196 to 204 °C, readings ≤ 350 ms apart | 197.5 to 201.0 °C, 309 ms (3200 Hz), 311 ms (1600 Hz) | `accel_share::the_hotend_holds_through_a_120_s_stream_that_outruns_the_can_path` (slow list) |
| supervision of that hotend, fault injected 2 s into a 3200 Hz stream | same rule, no stream's time + 50 ms | sensor open / short 228 ms (no stream 235), detached 5.521 s (5.502), heater disconnected 5.518 s (5.502), stuck on 29.514 s (29.505) | `accel_share::supervision_of_the_streaming_toolheads_hotend_reacts_in_its_normal_time` (slow list) |
| report loss (toolhead silent during a stream) | heater off ≤ 2.25 s + 50 ms | last on 1.715 s after | `accel_share::a_silent_streaming_toolhead_turns_its_hotend_off_by_its_deadline` |
| extruder moves on the streaming device, at the rate that fits (1600 Hz, 1 Mbit/s) | no underrun, no loss | 110 mm in 120 s, 0 samples lost | `accel_share::extruder_moves_on_the_streaming_toolhead_run_through_a_stream_that_fits` |
| every lost sample counted | taken + lost = pushed, lost = device-dropped | exact in every run | the 120 s tests above |
| throughput | ≥ 98 % of the path | 3688 of 3704 frames/s, 1836 of 1852 | the thermal test |
| one batch per flush into a bounded outbox, none behind another datagram, not counted as dropped | | | fw-core `a_batch_goes_only_into_an_empty_bounded_outbox` |

`Triggered` and `TriggerAlive`: unchanged (no batch is made while a trigger
is armed); what an arm finds queued or in the CAN path is now at most 3
batches plus the 3-frame terminal batch, 33 frames (8.9 ms at 1 Mbit/s,
17.8 ms at 500 kbit/s), against 63 (73 on the firmware's path) before.

**The device's own heater safety when no report gets out at all**
(confirmed from the code): `house.rs` `run_thermal` runs the thermal core
in the thermal slot of every fourth motion tick; command deadlines expire
there (duty 0 at the deadline, a `HeaterDeadline` warning), and every
latched thermal fault goes through `HouseCore::raise`, which calls
`thermal.heaters_off(hal)` (and `power_cutoff` for `OverTemp`) before the
record is pushed for sending (`house.rs:441-452`, `612-635`). Nothing there
waits for the outbox. The host's command deadline is 2 s after the report
it answers (device cap 3 s), so a host that sees no reports sends no duty
and the heater stops. Only the host-side rules ("stuck on", "falling while
heating", model checks) need the reports.

**Found here, not fixed: DECIDED (user, 2026-12-06): accepted behaviour**
(facts corrected by the review fix round, N2). While a stream fills its device's CAN path, every
reply of that device waits behind what the path holds (up to 3 batches:
8.1 ms at 1 Mbit/s, 16.2 ms at 500 kbit/s in the model). The streaming
device's clock uncertainty reaches 1.5 to 9.7 ms against the 350 µs limit,
and any queued move on the machine is refused before anything is sent, X/Y on
another board included (`queue.rs` `start_run` checks every device that has a
motor). That is a machine fault: everything halts, heaters off, nothing left
energised or half-queued. Seen at 3200 Hz / 1 Mbit/s and 1600 Hz /
500 kbit/s, before and after the D1 fix. At 1600 Hz on 1 Mbit/s it does not
happen (moves run, no sample lost). A resonance sweep is itself motion, so at
those two rates a measurement cannot run at all as things stand, and keeping
the sweep off the streaming device's motors does not avoid it. Heater control
and the stream's own timing fit do not use the clock model; lining the
samples up with motion on other boards does, and inherits a few milliseconds
of offset. The decision is under "Choices for the user".

### D2 (minor): the firmware's CAN path holds one more batch

Computed from `fw/kiseki-fw-stm32/src/can_link.rs` `tx_loop` (521-595):
the port frames one datagram (`queue_message` answers `Busy` while it does),
`held` takes the next from the channel at once, and with D1 the channel
holds at most one stream batch. Ahead of a fault: **3 batches, 30 frames**
(4.05 / 8.1 ms back to back at 1 / 0.5 Mbit/s; 8.1 / 16.2 ms with one frame
in flight). Before D1 it was 7 batches (70 frames). The simulator now models
it: `kiseki_sim::CAN_PATH_HELD` = 2, the CAN drain branch moves datagrams
out of the queue into a two-deep path as soon as there is room (small
change in `kiseki-sim/src/lib.rs`), so the test bound covers it (measured
exactly 30). A hardware measurement is in the slice 5 notes (proposal
13.4). `SimTx::can_bit_rate` is used only by the accelerometer tests, so no
other recorded value moved.

### D3 (minor): the bus-share interval rounds towards sending more

`kiseki_proto::accel_batch_min_us` and fw-core `batch_min_ticks` now
`div_ceil`. Tests: proto (833 333 bit/s: 3001 µs, was 3000; 300 001 bit/s:
8334) and fw-core `the_bus_share_interval_rounds_up` (12 345 678 Hz ticks at
833 333 bit/s: 37 050 ticks; the floor would give 37 049, the exact
interval 37 037.07). Every existing figure (1 Mbit/s, 500 kbit/s, USB) is
an exact division and unchanged.

### D4 (minor): the assembler spliced a new stream past half the index space

Fix: a stream id on the wire (the "generation number" option; the tick
comparison cannot be exact: a stop at index 65 535 followed by a start
within the poll slack is indistinguishable from a continuation on the old
wire). `AccelStream` gained `stream: u8`, chosen by the host at every start
(`Client::accel_start` now returns it, wrapping); the device stamps it on
every batch (`AccelBatch::stream`). To stay within 64 B the batch's `tick`
became four raw little-endian bytes (`AccelBatch::read_tick`; a varint tick
took 5 bytes), so the batch is **64 B worst, 63 B typical** as before
(`accel_batch_is_exactly_min_link_message_at_worst`). The assembler takes
only its stream's batches (the id given with `AccelStream::with_stream`, or
the first batch's); another id with a newer tick ends it (`NewStream`), one
with an older tick is refused (`OtherStream`, new); within a stream the
index logic is unchanged. Host-chosen rather than a device counter because
a device counter restarts at a reboot. **`SCHEMA_HASH` changed again**
(`PROTOCOL_VERSION` unchanged): every board needs a reflash before it talks
to a daemon built from this branch. Test
`a_restart_or_a_reboot_is_told_apart_at_every_phase_of_the_index_space`
(host unit test): old streams of 63 phases across the index space plus
4095, 4096 (exactly half), 4097, 8191, 8192 (exactly the full wrap), 8193,
12 288, 16 384, 24 576 and 48 000 batches (a whole 120 s at 3200 Hz); for
each, a restart whose first batch has index 0, the index a continuation
would have, or another index: always `NewStream`, nothing spliced; a reboot
with the tick restarted: refused, the stream goes on; the old stream's own
next batch: still a continuation across the wrap; with and without the id
given. The machine reboot test (`accel.rs`) still ends with `NewStream`.

### Remarks (docs)

* The device bounds only its own stream: section 13.1, `docs/protocol.md`,
  `docs/config.md`.
* 1600 Hz at 1 Mbit/s is the CAN rate known to fit: 13.1, `docs/config.md`,
  and the config now **warns** when one stream takes more than 25 % of its
  CAN bus (3200 Hz / 1 Mbit/s, 1600 Hz / 500 kbit/s: "accepted, but expected
  to lose samples (counted) until the CAN transmit path is measured on
  hardware; 1600 Hz at 1 Mbit/s is the CAN rate known to fit"); the
  refusal's hint says the same. The device still accepts both. Test
  `a_can_rate_above_the_known_fit_is_accepted_with_a_warning`.
* The lower-priority identifier question: recorded in 13.1 as closed, not
  urgent, no framing change.
* Slice 5 notes (13.4): the 3200 Hz loss test, the fault and report delay
  behind a full path (30 frames computed), the report period during a
  stream, the toolhead clock model during a 1600 Hz stream, and calling the
  flush with `ChannelOutbox`.

## Sample loss after the fix (120 s, drain model; before in brackets)

From the simulator's CAN model, which is deliberately pessimistic (two frame
times per frame): not measurements; the real figures need slice 5's hardware
test.

| rate, bus | sensor nominal | sensor +10 % |
|---|---|---|
| 3200 Hz, 1 Mbit/s | 29 788 of 383 972, 7.8 % (7.4 %) | 68 240 of 422 368, 16.2 % (15.8 %) |
| 1600 Hz, 500 kbit/s | 15 650 of 191 986, 8.2 % (7.4 %) | 34 832 of 211 184, 16.5 % (15.8 %) |
| 1600 Hz, 1 Mbit/s drained at 500 kbit/s | as the row above | as the row above |
| 1600 Hz, 1 Mbit/s | 0 | 0 |

The fix costs 0.4 to 0.8 points (the other messages' frames). Without the
drain model (frames leave at once) nothing changed: an outbox without a
`SimTx` is unbounded, and 3200 Hz on 1 Mbit/s still loses what a fast
sensor adds above the share (the review's 33 of 12 889 in 4 s at +0.7 %).

## Image sizes (EBB36, `DEFMT_LOG=off ... cargo build-small`, text / data / bss)

| image | `main` 81afe167 | this branch |
|---|---|---|
| CAN | 88 428 / 168 / 13 224 | 88 436 / 168 / 13 224 |
| USB (`KISEKI_LINK=usb`) | 85 492 / 80 / 12 120 | 85 500 / 80 / 12 120 |
| eddy probe (`KISEKI_EDDY_PROBE=I2C.3,I2C.4`) | 103 888 / 168 / 14 064 | 103 896 / 168 / 14 064 |

+8 bytes of text in each image without the sensor, RAM unchanged. Traced:
with `main`'s `AccelBatch` and every other change of this branch the CAN
image is exactly 88 428 (D1, D2, D3 cost nothing; `grant_stream` is not
linked). Renaming one field of `main`'s `AccelBatch` (no layout change, no
code) gives the same 88 436: the 8 bytes follow the `SCHEMA_HASH` value,
which changes the register allocation of the CAN receive loop (with this
branch's change, `can_link::run`'s stack frame grows from 144 to 152 bytes
and the offsets after it shift). Any wire change can
move it a few bytes either way (fix round 1 moved it by -8). Not avoidable
for D4 except by a different wire shape that happens to hash luckily.

## Choices for the user

* **DECIDED (user, 2026-12-06): motion while a stream fills its CAN path**
  (above). Neither (b) refusing on CAN the rates above the known fit (ksk-aohv)
  nor (c) timestamping clock samples at transmission (ksk-3lkv) is built now. The
  machine fault is acceptable; the remedy is a rate that fits, in the config.
  Record: bean ksk-52un, proposal 10 item 11, 13.1, 13.3.
* **The config warns** for a CAN stream above 25 % of its bus (new
  message; the device accepts it).
* A refused stream batch is no longer counted in `tx_dropped` (it waits; it
  is not lost).
* `Client::accel_start` returns the stream id; `AccelRefused::OtherStream`
  is new; the batch's `tick` is read with `read_tick()`.
* The stream holds at most one queued batch on every bounded link (USB too:
  one batch per flush there, at least 625 batches/s at the slowest flush
  rate, against at most 500 the bucket allows).

## What is computed, not measured

* The firmware path bound (3 batches, 30 frames, 8.1 / 16.2 ms): from
  `tx_loop`'s code; the simulator models it, no hardware ran.
* Every figure comes from the simulator's pessimistic CAN drain model
  (135-bit frames, two frame times per frame); the real path is between one
  and two frame times (slice 5).
* The firmware's `ChannelOutbox::grant_stream` is built and clippy-clean but
  no firmware calls `flush_accel_batches` yet (slice 5).

## New tests

fw-core `a_batch_goes_only_into_an_empty_bounded_outbox`,
`the_bus_share_interval_rounds_up`; proto D3 asserts and `read_tick`;
host `a_restart_or_a_reboot_is_told_apart_at_every_phase_of_the_index_space`,
`a_new_stream_ends_the_old_one_and_is_never_spliced` (rewritten for the id);
`kiseki-host/tests/accel_can_share.rs` (2); `accel_can.rs` fault bound
tightened to 3 batches; `kiseki-machine/tests/accel_share.rs` (4, two on the
slow list); config `a_can_rate_above_the_known_fit_is_accepted_with_a_warning`.
Test support: `SimOptions::tx_can` (a transmit path for CAN devices only),
`kiseki_sim::CAN_PATH_HELD`.

## Check results (final state, each once)

* `cargo test-quick`: 2132 passed, 41 skipped, 0 failed (124.8 s).
* `cargo test --workspace --doc`: ok (2 doc-tests).
* `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: ok.
  thumbv6m line: ok.
* Every `cargo build-fw` line of `AGENTS.md` (resolve, flash plan, the
  Trident tool image): ok.
* Firmware block: all ok (`cargo fmt --check`; default build and
  `check-tick-code.sh`; both eddy builds; the three EBB36 `build-small`;
  both `build-h7`; timed bench-stream build; timed clippy; timed build and
  `check-tick-code.sh`; `cargo clippy --release`; `clippy-small`; both
  `clippy-h7`; `build-rp` and the UF2, 406 blocks; `clippy-rp`; fw-support
  tests 247 passed).
* Slow tests of the touched areas: `accel_share` (4, incl. the two slow:
  13.1 s and 10.2 s), `mutated_configs_never_panic`, the three `thermal`
  slow tests: all pass.
* Not run: Miri, `cargo test-gate` (landing gate), `cargo test-realtime`
  (its area untouched), the web block (nothing it builds changed).

## Commits

Base `main` 81afe1672549; bookmark `accel-outbox`. Code and tests:
376ba2f135f1 (change twtluyxs); docs and beans: change zrvlxnqu (the commit
that holds this note). No conflicted commit.

## Review fix round

Review: `~/proj/kiseki-docs/reviews/ksk-dq4h-review.md`. No production logic
changed (one test, one warning string and its doc comment, docs, beans).

* **N1, fixed.** `supervision_of_the_streaming_toolheads_hotend_reacts_in_its_normal_time`
  now injects each of the five faults on the same rig without and with the
  stream, requires the same rule in both reasons (`SensorRange`/`SensorJump`;
  "while the heater ran at full power"; "stuck on"), `with <= without + 50 ms`,
  the heater off afterwards, and a stream that was really running. Virtual
  time; 18.1 s alone, 30.0 s with its file in parallel; stays on the slow list.
  Without/with: open and short 235/228 ms, detached 5.502/5.521 s,
  disconnected 5.502/5.518 s, stuck on 29.505/29.514 s. With the check
  removed from the simulator's `grant_stream` (working copy only, then
  restored) it fails:

  ```
  sensor detached: 5.502260272s without a stream, 6.241417739s with: device `tool` fault HeaterDeadline (Heater(0), Warning)
  thread 'supervision_of_the_streaming_toolheads_hotend_reacts_in_its_normal_time' panicked at crates/kiseki-machine/tests/accel_share.rs:314:13:
  sensor detached: device `tool` fault HeaterDeadline (Heater(0), Warning)
  ```
* **N2, fixed (account).** Confirmed from `queue.rs` `start_run` and with
  `exp_xy_move_during_a_filling_stream` (X-only moves: the 5th faulted at
  3200 Hz / 1 Mbit/s, 1.51 ms, and 1600 Hz / 500 kbit/s, 3.93 ms; E-only at
  500 kbit/s: the 1st, 9.65 ms; 1600 Hz / 1 Mbit/s: all ran). One addition:
  the check is made when the queue starts from rest, so the first moves after
  a stream starts can still run. Corrected above, in 13.1, 13.3 and ksk-52un.
* **The question, then decided** (user, 2026-12-06): neither option built;
  the fault is acceptable, the remedy is the lower rate. Proposal section 10
  item 11, 13.1, 13.3 (no pre-flight refusal in slice 4; user guide and a
  slice 4 test for the fault), `docs/config.md`, status, ksk-52un completed.
  New beans ksk-aohv (refuse the rates on CAN) and ksk-3lkv (timestamp clock
  samples at transmission): type `task`, not `feature`, because `beans` does
  not allow a feature under ksk-2xzs (itself a feature). The config warning
  now also says that a queued move during such a stream faults the machine
  (string only; the config test's substrings still match, no test edited).
* **N3, fixed.** Best and worst Credit cases in the table above, 13.1 and
  ksk-dq4h.
* **N4, fixed.** "Simulator's CAN model, deliberately pessimistic, not
  measurements" in 13.1, this note, `docs/config.md`, `docs/protocol.md`,
  `docs/dev/12-status.md` and the `KNOWN_CAN_SHARE` doc comment.
* **Carried forward, nothing done:** N3's optional explicit Credit gap bound;
  N4's nit (the warning's hint could also name 800 Hz on 500 kbit/s); N5 (the
  terminal batch waits for an empty queue); N6 (the stream id starts at 1 for
  every new `Client`; revisit if slice 4 keeps an assembler across a
  reconnect). N7 and N8 ask for nothing.

Checks, final state, each once: `accel_share` (gate profile, all 4) pass;
`cargo test-quick` 2132 passed, 41 skipped; the three thermal slow tests
pass; `cargo test --workspace --doc` ok (2 doc-tests); `cargo clippy
--workspace --all-targets` clean; `cargo fmt --check` ok. Not run (no
production logic changed): firmware block, `build-fw` lines, Miri,
`cargo test-gate`, `mutated_configs_never_panic`. Base `main` 81afe1672549,
not rebased; changes twtluyxs and zrvlxnqu, no conflict.
