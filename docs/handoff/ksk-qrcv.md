# Handoff: ksk-qrcv, resonance slice 3 (part 1; part 2 at the end)

Branch `resonance-accel` (workspace `../kiseki-ws-resonance-accel`), on
`main` 62786a34. Stopped at the context budget at a green, committed
state. Bean ksk-qrcv stays in progress; the rest is bean **ksk-maqx**.

## What is built

| crate | what |
|---|---|
| `kiseki-proto` | `AccelConfigEp` 0x3c `kiseki/accel/cfg`, `AccelStreamEp` 0x3d `kiseki/accel/stream` (both `Counts`), `AccelTopic` 0x50 `kiseki/accel/batch`; `AccelConfig {accel, kind, rate, range}`, `AccelKind`, `AccelRate`, `AccelRange`, `AccelChipId`, `AccelError`, `AccelStream`, `AccelStatus` (`terminal()`), `AccelBatch` (`sample(i)`); `ACCEL_BATCH_LEN` 8, `ACCEL_BATCH_MIN_US` 2000, `ACCEL_BATCH_BURST` 4; `adxl345` module (the UNVERIFIED chip facts, one place); schema dump lists them |
| `kiseki-fw-core` | `accel` module: trait `Accelerometers` (`ACCEL` false by default, `accel_count`), `AccelJob`, `AccelRun`, `AccelState` in `LinkCore` (L's; thread mode only); `LinkCtx::{take,finish,cancel}_accel_job`, `accel_run`, `accel_push`, `accel_event`, `flush_accel_batches`; `Hal` is now `LinkHal` (which includes `Accelerometers`) |
| `kiseki-host` | `Client::configure_accel`, `accel_start`, `accel_stop` (fix round 1; was `accel_stream`), `take_accel`, `accel_batches_dropped`, `accel_error_text`; `accel::AccelStream` (indices, gaps, duplicates, overflow flags, terminal status, `fit()`), `AccelFit` (`tick_of`, `rate_hz`, `error`), `raw_to_g` |
| `kiseki-config` | `accelerometer "n" from="dev:RES"` and `resonance-test { accel "n" axes="x y"; max-accel; frequency-range; sample-rate }` -> `PrinterConfig::accelerometers`, `resonance_test`; `accelerometer::can_share` |
| `kiseki-sim` | `SimHal` implements `Accelerometers` (`ACCEL` true, count 0 until ksk-maqx) |
| `fw/` | one empty `impl Accelerometers` per HAL (stm32 `BoardHal`, `BoardLink`; rp `Hal`): no behaviour change, images keep the endpoints compiled out. This is the one `fw/` edit, mechanical, required by the new HAL bound |
| `configs/sim/corexy-accel-ebb36.kdl` | the tests' printer: corexy-4z-ebb36 plus the EBB36's ADXL345 and a `resonance-test` |

## Public surface for the next slices

* Slice 4 (host): `Client::configure_accel(&AccelConfig)`, `accel_start(accel, seconds)`, `accel_stop(accel)` (fix round 1),
  `take_accel()`; feed batches to `AccelStream::new(accel, near_tick)` /
  `push`; `fit(nominal_period_ticks)` gives `tick_of(index)`; convert with
  the device `ClockModel::instant_at`; error = `AccelFit::error` (ticks) +
  `ClockModel::uncertainty`. Losses: `gaps()` (index, count, device share),
  `overflows()`, `refused()`, `ended()`.
* Slice 5 (firmware): implement `Accelerometers` with `ACCEL = cfg!(...)`;
  board task: `take_accel_job` -> bus -> `finish_accel_job`; while
  `accel_run(0)` is `Some`, empty the FIFO when `run` changes, then per entry
  `accel_push(0, read_start_tick, left_after, raw6)`; `accel_event(0,
  Overflow|Bus|NotConfigured)`; call `flush_accel_batches` in the
  `Chore::EddyProbeFlush` slot. Verify every constant in
  `kiseki_proto::adxl345` against the datasheet first.

## Wire as built

Batch worst 64 B (= `MIN_LINK_MESSAGE`, test
`accel_batch_is_exactly_min_link_message_at_worst`), typical 63 B (a tick
above 2^28 is a 5-byte varint; the proposal said 62). 10 CAN frames per
batch. 1600 Hz: 200 batches/s, 12.6 kB/s, 25 % of 1 Mbit/s CAN; 3200 Hz:
400/s, 25.2 kB/s, 50 %; USB ~1-2 %. Topics are not acknowledged: the device
publishes with `send_topic_with` and the host answers no topic, so the
designer was right and the reviewer's ack-frame note (F17) does not apply.

## Datasheet

Not obtained: the Analog Devices download hung again (HTTP/2 stream reset,
then no bytes over HTTP/1.1 for 60 s). Every ADXL345 fact used (DEVID 0xE5,
FIFO depth 32, 3.9 mg/LSB full resolution, rate codes 0x0D/0x0E/0x0F) is in
`kiseki_proto::adxl345`, marked UNVERIFIED, nowhere else. Overflow
reporting, bandwidth and rate tolerance: not used by this part.

## Stream stop rules (device)

Off at boot; off on `kiseki/halt`, `kiseki/fault/clear`, host link loss (at
once); off at the next flush after the host-loss timer expired or a fault
latched; off on a board-reported `Bus`/`NotConfigured` (last batch carries
the status). Start refused while a fault is latched; configuration refused
while streaming or locked out. Load bound: token bucket, 500 batches/s
average, burst 4, whatever the board or host does.

## Deviations from 3.3, 3.4, 3.7, 5

* `AccelConfig` carries enums, not chip codes (codes stay in one unverified place).
* `AccelError` adds `NoSuchAccel`, `NotConfigured`, `Streaming`, `Faulted`.
* Four batch buffers, not two: a late poll draining a full 32-entry FIFO
  must not drop (found by the test).
* `data` is `[[u8; 6]; 8]` (serde limit), same 48 bytes.
* Config: only `from=` (the breakout `kind= spi-bus= cs=` form is not built).
* Section 5 (sim sensor and plant): not built yet (ksk-maqx).

## Choices for the user

* Keys 0x3c, 0x3d, topic 0x50.
* Stopping a stream that does not run answers `Ok`; a second start answers `Streaming`.
* Batch rate bound 2 ms average, burst 4; 4 batch buffers (~260 B RAM).
* Config bounds: `max-accel` > 0 and <= 50 000 mm/s²; `frequency-range`
  5 <= min < max <= min(150, rate/4), default 5 130; `sample-rate`
  800/1600/3200, default 1600; one accelerometer per device; an axis
  measured by one sensor; a CAN bus refused above a 50 % share
  (10 frames x 125 bit per batch).
* Range: not in the config; slice 4 picks it (±16 g full resolution is the natural default).
* No real printer config declares the EBB36's sensor (no firmware reads it;
  `cargo build-fw` ignores both nodes, so declaring it would also work).

## SCHEMA_HASH

Changed. Every board, the Ender 3's SKR and Eddy USB on the bench
included, must be reflashed with an image built from this commit before a
daemon built from it will talk to it (the daemon refuses a schema mismatch).
`PROTOCOL_VERSION` unchanged.

## Tests added

* proto: `accel_batch_is_exactly_min_link_message_at_worst`, `accel_batch_samples_decode_little_endian_and_bounded` (+ pinned key/liveness tables updated).
* fw-core `tests_accel` (split contexts, mock HAL): unknown key without the
  module; configure/start/batches with `first`/`left`/`tick` over a full
  FIFO; bad requests (index, busy, failed job, finish without job, cancel,
  configure while streaming, garbage body, wild `left`); drops beyond every
  buffer; token bucket; full outbox retried; overflow and bus error with
  terminal batch; halt / fault clear / link loss; host-loss timeout and
  latched fault, lock-out; u16 index wrap.
* host `accel`: rate error (+0.7 %, -1 %, 0) fitted within 1e-5 and every
  sample tick inside the stated error; late polls; lost and duplicate
  batches (never reordered); u16 wrap, overflow, terminal, empty batch,
  late first batch.
* config: example loads; defaults; 21 refusals; CAN share (3200 Hz on
  500 kbit/s refused, 1600 accepted).

## Check results (this part)

* `cargo test-quick`: 2011 passed, 31 skipped (208.7 s wall, machine under
  load from other sessions; not a before/after figure: the plant is not built).
* `cargo test --workspace --doc`: ok. `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: ok; `fw` `cargo fmt --check`: ok.
* thumbv6m build line: ok.
* `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool`:
  builds; text 88 684 (main) -> 88 912 (+228 B), bss 13 224 -> 13 504
  (+280 B). Not zero as decision 5 asks: bean ksk-po2c.
* Not run: the rest of the firmware block (other images, `check-tick-code.sh`,
  fw clippy lines, fw-support tests), the other `build-fw` resolve lines,
  slow tests. The fw edits are three empty impls, but the block must be run
  before landing.

## What remains (ksk-maqx)

1. `kiseki-sim::accel`: simulated ADXL345 (FIFO 32 with overflow, rate error
   default +0.7 %, mounting rotation, gravity, 4 mg Gaussian noise, 3.9 mg
   quantisation, range clamp, faults missing / wrong id / bus mid-run /
   stuck / late polls), truth log per sample; `SimConfig::accel`,
   `SimHal.accels`, the task in `CoreN::service` (job, `accel_run`, poll
   every 8 nominal samples, push/event, `flush_accel_batches` next to the
   eddy flush). Design notes: sample at world-time instants of its own
   oscillator; box-filter the plant's velocity history ((v(t)-v(t-T))/T)
   so the sample is the mean acceleration over its period; only samples
   up to the plant's latest step are in the FIFO.
2. `kiseki-machine::sim` plant: World event at 20 kHz (self-rescheduling,
   virtual time only, only when the config declares an accelerometer; stop
   flag on `SimPrinter` drop/stop), commanded toolhead from every device's
   step counts; exact per-step solution of the homogeneous system in
   relative coordinates (`y = x - x_c`, `x_c` linear in the step) via a
   precomputed `exp(A h)` (4x4, scaling and squaring): single mode, two
   masses (modes from eigenvalues: Faddeev-LeVerrier + Durand-Kerner), CoreXY
   cross term on Y; velocity/acceleration ring (~200 ms) for the sensor.
   `SimOptions` for plant and sensor specs.
3. End-to-end tests on `configs/sim/corexy-accel-ebb36.kdl` for each plant
   form (stream started via `Machine::with_devices`, queued moves, samples
   vs truth through rotation, gravity, noise and the rate error, host
   timestamps within the stated error); host loss and device reboot with a
   stream running; digests of configs without the sensor unchanged;
   `cargo test-quick` time before (208.7 s here, under load: re-measure on
   main) and after; slow list if any test >= 10 s.
4. Then: the full firmware block, `docs/dev` chapter on simulated sensors,
   proposal section 13 completed, bean ksk-qrcv completed, ksk-2xzs slice 3 ticked.

## Commits

On bookmark `resonance-accel`: wire + fw-core (`qtropvmp`), host
(`xvlrlvpx`), config (`nnzqwkzw`), docs/beans/handoff (the commit on top;
see `jj log -r resonance-accel`).

# Part 2: ksk-maqx and ksk-po2c (slice 3 completed)

Same branch and workspace; no rebase onto newer `main` (base still
62786a34). ksk-qrcv, ksk-maqx and ksk-po2c are completed; slice 3 is ticked
in ksk-2xzs, which stays open. Nothing here runs on hardware; no hwtest
bean.

## What is built

| where | what |
|---|---|
| `kiseki-proto::adxl345` | every chip fact with its datasheet page (Rev. 0); added the register addresses used (`REG_BW_RATE`, `REG_POWER_CTL`, `REG_INT_SOURCE`, `REG_DATA_FORMAT`, `REG_DATAX0`, `REG_FIFO_CTL`, `REG_FIFO_STATUS`) and `FULL_RES_BITS` (10 to 13) |
| `kiseki-fw-core::accel` | `AccelPort` (the stream state, board-owned, lent by `Accelerometers::accel_port`, default `None`); every accelerometer entry point of `LinkCtx` takes the HAL: `flush_accel_batches(hal, now, out)`, `take_accel_job(hal)`, `finish_accel_job(hal, result, out)`, `cancel_accel_job(hal)`, `accel_run(hal, accel)`, `accel_push(hal, accel, tick, left, raw)`, `accel_event(hal, accel, status)`; `ACCEL_BUFS` 4 -> 5 |
| `kiseki-sim::accel` | `SimAccel`, `SimAccelSpec`, `SimAccelFault`, `AccelSource`, `AccelTruth`, `G_MM_S2`; `SimConfig::accel`; `SimHandle::accel()`; the device's `accel_task` and the flush; `SimHal` holds an `AccelPort` only with a sensor |
| `kiseki-sim` | `SimHandle::reboot()` (fresh fw-core contexts on the same link; `Hooks` is `Clone`) |
| `kiseki-machine::sim::plant` | `SimPlantSpec`, `AxisPlant` (`Rigid`, `Single`, `TwoMass`), `Mode`, `SimPlant`, `PlantStep`, `log_velocity`; the 20 kHz world event (`schedule_plant`, stops with the `SimPrinter`); `SimOptions::plant`, `SimOptions::accel_spec`; `SimPrinter::accel()`, `SimPrinter::plant()` |
| tests | `kiseki-machine/tests/accel.rs` (5), plant unit tests (4), sensor unit tests (3), fw-core `a_board_that_lends_no_port_has_no_accelerometer` and the reworked buffer test |

For slice 5 the board task is as Part 1 says, with the HAL passed to each
call and the board's HAL holding an `AccelPort` (and returning it from
`accel_port`) when `ACCEL` is true.

## Datasheet facts (ADXL345 Rev. 0, Analog Devices 2009, 24 pages)

Verified against Rev. 0 only; the current revision could not be fetched.
**Slice 5 must check every value against the current revision before it
builds the chip driver.** Nothing the design assumed was wrong.

| fact | page |
|---|---|
| DEVID register 0x00 reads 0xE5 | Table 16 p. 14; p. 15 |
| FIFO 32 entries; stream mode keeps the newest 32; one more entry in the output filter (33 readable) | p. 12; Table 19 and "Entries Bits" p. 18 |
| rate codes 0b1101/0b1110/0b1111 = 800/1600/3200 Hz, bandwidth half the rate (400/800/1600 Hz) | Table 6 p. 6; Table 1 note 3 p. 3 |
| full resolution: 3.9 mg/LSB typical (3.5 to 4.3) in every range, 10/11/12/13 bit for ±2/4/8/16 g (p. 17 rounds it to "4 mg/LSB", p. 21 uses 3.9 at ±16 g) | Table 1 p. 3; p. 17; p. 21 |
| data: DATAX0..DATAZ1 0x32..0x37, two's complement, low byte first; one multiple-byte read pops one entry, 5 µs before the next FIFO or FIFO_STATUS read | p. 18; p. 13 |
| overflow: INT_SOURCE 0x30 bit 0 Overrun, in stream mode set "when FIFO is filled", cleared by reading the data | p. 12; p. 17 |
| BW_RATE 0x2C, POWER_CTL 0x2D (Measure bit 3), DATA_FORMAT 0x31 (FULL_RES bit 3, Justify bit 2, range bits 1:0), FIFO_CTL 0x38 (stream 0b10 in bits 7:6), FIFO_STATUS 0x39 (entries bits 5:0) | Table 16 p. 14; pp. 16 to 18 |
| SPI 4-wire up to 5 MHz, CPOL 1, CPHA 1; first byte bit 7 R/W, bit 6 multi-byte | p. 8; Figures 5 and 6 p. 9 |

Still unverified (not in Rev. 0): the output data rate's tolerance; the
noise at 800 to 3200 Hz (Table 1 gives < 1 LSB rms on X/Y and < 1.5 on Z at
100 Hz only; the simulator's 4 mg is a test choice); what the chip outputs
beyond full scale (p. 17 says data must be clipped to avoid rollover); the
polarity of the R/W bit is shown in the figures, not stated in the text.

## ksk-po2c: image sizes

`cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool`,
`arm-none-eabi-size`:

| | text | data | bss |
|---|---|---|---|
| branch base (`main` 62786a34) | 88 684 | 168 | 13 224 |
| Part 1 tip | 88 912 | 168 | 13 504 |
| final | 88 772 | 168 | 13 224 |

RAM is back to the base. +88 bytes of flash remain, all `.rodata` (text
section -8, rodata +96): the two new rows of the shared `ENDPOINTS` table,
which `host_liveness` scans on every device. Removing them is a protocol
framework change (out of the brief): draft bean ksk-7rtz.

## The plant and its independence

Textbook linear dynamics in the time domain. X and Y are each a chain of
one or two masses driven by springs and dampers from the commanded
position (the motors' emitted microsteps through the kinematics, sampled
every 50 µs, linear in between). In coordinates relative to the command
the motion inside a step is free, so a step is exactly `z <- exp(A h) z`
(exponential by scaling and squaring, once); at a step boundary only the
command's velocity changes. Modes come from the eigenvalues of `A`
(Faddeev-LeVerrier characteristic polynomial, Durand-Kerner roots). The
CoreXY cross term adds a fraction of the X toolhead motion to Y at the
sensor. It shares no code with `kiseki-machine::resonance` (slice 2, not
on this branch) and uses no frequency response. It runs only in virtual
time, only for a config with an accelerometer, and stops when the
`SimPrinter` is dropped or stopped (a weak token).

## Tests and tolerances

* `accel.rs` (all in virtual time on `configs/sim/corexy-accel-ebb36.kdl`,
  brought up and homed, queued moves at 250 mm/s):
  * `single_mode_samples_match_the_plant_through_rotation_gravity_noise_and_rate_error`
    (sensor 30° about Z, upside down, rate +0.7 %),
  * `two_mass_plant_samples_match_and_its_modes_come_from_the_eigenvalues`
    (modes 39.5 and 90.8 Hz from the eigenvalues; sensor -75°, rate -1 %),
  * `corexy_cross_term_shows_x_motion_at_the_sensor_in_y` (0.05, sensor 90°;
    slope of world Y on world X within ±0.004),
  * each: every sample's raw equals the chip's; value vs truth within
    `6 sigma + LSB/2` (a 6-sigma excursion: about 2e-9 per value) and RMS
    within 10 % of `sqrt(sigma^2 + LSB^2/12)` (seen 4.14 to 4.17 mg vs
    4.15); host timestamp vs truth instant within `AccelFit::error` plus
    `ClockModel::uncertainty` (bound about 1.22 to 1.25 ms; largest error
    seen 204 to 269 µs); world value vs the plant's mean acceleration at
    the host timestamp within the value tolerance plus the most that mean
    moves within the timestamp's bound (sampled every 25 µs from the plant
    log), signal RMS above 10 sigma and residual RMS under 20 % of it (seen
    10 to 18 %); fitted rate within 0.1 % of the real (device drift up to
    120 ppm plus the fit);
  * `overflow_bus_error_restart_and_reboot_follow_the_stop_rules`: 40 ms
    stall -> one overflow, lost samples = gaps in the chip's numbering
    (28 to 38), no index gap, the flag on the batch holding the first sample
    after the loss; a stop -> no poll; a restart -> index 0 and no sample
    from before it; a bus error -> terminal `Bus`, nothing after, a
    configuration refused until repaired; a reboot -> nothing after, the
    stream unconfigured;
  * `host_loss_stops_the_stream_at_once_or_at_the_timeout`: link loss ->
    no poll within 5 ms; a muted host -> still polling 4.5 s in, stopped by
    5.3 s (5 s timeout plus one flush).
  * A stop drops what is still on the device: the tests allow a tail of up
    to 40 samples (five buffers) with no gap.
* plant: `single_mode_eigenvalues_are_its_parameters`,
  `two_equal_masses_have_the_textbook_modes`,
  `the_per_step_solution_is_exact_for_a_single_mode` (1e-9 against the
  closed form), `a_ramp_start_rings_at_the_damped_frequency` (0.1 %).
* sensor: `rest_reads_gravity_through_the_rotation_and_the_noise_is_as_stated`,
  `acceleration_is_the_window_mean_and_saturates_at_full_scale`,
  `a_late_poll_overflows_and_faults_answer_as_the_chip`.

Each new test runs in under 2 s; none goes on the slow list.

## Finding: four buffers were not enough

The overflow test found that a late poll draining a full FIFO (32) on top
of a partly filled batch (up to 7) needs 39 slots: with four 8-sample
buffers the device dropped up to 7 samples. `ACCEL_BUFS` is now 5 (fw-core
only, no wire change; about 58 B more RAM on images with the sensor),
squashed into the wire/fw-core commit; the fw-core buffer test now covers
that case. Part 1's "a full FIFO fits without a drop" held only with an
empty current batch.

## Timing

`cargo test-quick`: base 1991 tests in 94.8 s (wall 97.9 s, load 48 -> 25),
tip 2024 tests in 90.9 s (wall 91.4 s, load 23 -> 20). The load differed a
lot, so a fixed set of sim-heavy binaries (kiseki-machine `determinism`,
`bringup`, `host_loss`, `continuous`, `corexy_mapping`, 24 tests) summed:
base 19.55 s vs tip 19.62 s at load 34 and 35 (an earlier pair at 17 and 28:
21.42 vs 22.94 s). No recorded digest or result changed; a config without
an accelerometer runs no plant, no sensor and no flush.

## Check results (final state)

* `cargo test-quick`: 2024 passed, 31 skipped.
* `cargo test --workspace --doc`: ok (21 binaries, 2 doc-tests).
* `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: ok.
* thumbv6m build line: ok.
* Every `cargo build-fw` line of AGENTS.md: resolve (both blocks), flash
  plan, and the real EBB36 tool image: ok.
* Firmware block: all ok: `cargo fmt --check`; default build and
  `check-tick-code.sh` (630/700, 50/70); both eddy-probe builds; EBB36 CAN
  88 604 of 104 448 bytes of flash budget (text + data 88 436 + 168), EBB36
  USB 85 580, EBB36 with the eddy probe 104 064 (384 left); both H7 builds;
  the timed bench-stream build; timed clippy; timed build and
  `check-tick-code.sh` (47/60, 263/300); `cargo clippy --release`;
  `clippy-small`; both `clippy-h7`; `build-rp` and the UF2 (406 blocks);
  `clippy-rp`; fw-support tests 247 passed.
* Slow tests of the touched areas: `kiseki-config` `mutated_configs_never_panic`
  (49 s), `kiseki-machine` `eddy_probe` slow test (17 s), the three
  `thermal` slow tests (all pass).
* Not run (landing gate only): Miri, `cargo test-gate`. Web block not run
  (`kiseki-api` and the telemetry format unchanged). No module added here
  contains or supports `unsafe`.

## Choices for the user

* Plant default for a config with an accelerometer: one mode per axis,
  X 48 Hz zeta 0.08, Y 37 Hz zeta 0.12 (the proposal's first test); 20 kHz.
* The plant runs only in virtual time: a real-time `--sim` printer's
  accelerometer sees gravity and noise but no motion.
* Simulated sensor defaults: rate error +0.7 %, 4 mg rms noise, poll every
  8 nominal periods, 20 µs per entry read, identity mounting.
* `ACCEL_BUFS` 5 (was 4): about 290 B for the port on images with the sensor.
* `SimHandle::reboot` keeps the device tick counter running and the
  peripheral chips' state (a simplification).

## What is untested or open

* No firmware reads a sensor; every claim is simulator-only.
* Samples after a chip FIFO overflow cannot be timed through one line
  (the indices shift by the lost count); the host flags the batch, and
  slice 4 must skip what touches it (noted in proposal 13).
* The plant's microstep-level detail: the commanded position is the
  emitted microsteps sampled at 20 kHz and linear in between, so a
  stepper's real rotor smoothing is not modelled (it adds high-frequency
  content to the damper term; the sensor's window mean smooths it).
* The +88 B wire-table rows on images without the sensor (ksk-7rtz).

## What remains

Slice 2 (analysis), slice 4 (excitation, run, daemon), slice 5 (firmware
SPI and the ADXL345 task, after checking the datasheet facts against the
current revision), slice 6 (web).

## Commits (bookmark `resonance-accel`)

See `jj log -r 'main..resonance-accel'`: wire + fw-core (`qtropvmp`), host
(`xvlrlvpx`), config (`nnzqwkzw`), simulated sensor and device task
(`yylrtskm`), plant and end-to-end tests (`ktwtzlqz`), docs and beans
(`xknmzmxz`, the tip).

# Fix round 1 (review `ksk-qrcv-review.md`: 4 should-fix, 6 minor, 7 notes)

Same branch and workspace, not rebased (base still `main` 62786a34; `main`
is now at 43fd9c96, the integrator rebases). Each change is squashed into
the commit it corrects; no commit added, none conflicted.

## Per finding

* **F1** (stream ahead of trigger and fault messages): done. A stream and
  an armed trigger exclude each other; the bound left for `Fault` is
  stated in code (`kiseki-fw-core::accel` module doc), in proposal 13.1 and
  measured on the simulated CAN link. The per-flush count is left at five
  (it does not set the worst case; see below).
* **F2** (a dead host on CAN leaves a stream running): done. The stream's
  own time limit, at most 120 s, `TimeLimit` last batch.
* **F3** (the device does not bound the rate against its bus): done. The
  device refuses a rate above 50 % of its own CAN bus (`BusShare`), the
  token bucket holds the same share; the priority question answered in
  13.1 (a lower-priority id for batches would change the CAN framing: a
  question, not done).
* **F4** (old batches poison a restarted stream): done.
  `Client::accel_start` drops every batch of that accelerometer still
  queued or received before its reply; the assembler ends a stream with
  `AccelEnd::NewStream` when a newer-ticked batch goes back in index (a
  device reboot with a stream started again), never splicing.
* **F5** (refused empty batch records a gap): done, the empty check comes
  first. Regression: `a_refused_empty_batch_records_no_gap` (E1).
* **F6** (end-to-end tests that cannot fail): done. Mean signed timestamp
  error in [-period/8, period/2], set by the poll's read time (8 x 20 µs at
  most) plus the clock model's offset (seen 178 to 195 µs, period 625 µs);
  world value against the plant at the true instant within the value
  tolerance (`6 sigma + LSB/2`, plus 1e-6 g for the test's own reading of
  the plant log) with its RMS within 10 % of the noise model (seen
  4.14 to 4.17 mg, equal to the value-against-truth RMS). With
  `e2e_mutations.diff`'s two mutations applied by hand and then removed:
  the one-period timestamp shift fails all three plant tests (mean 809 to
  815 µs against the 310 µs bound); the 1.05 scale fails the single-mode
  test (0.4719 g against 0.4435 g at sample 343).
* **F7** (five buffers, the condition missing): wording fixed in
  `accel.rs`, `docs/protocol.md` and proposal 13 ("provided no complete
  batch is still waiting to be sent").
* **F8** (the CAN load model and per-sensor check): the config says
  "average" (125-bit frames; worst case +4.8 %, 52.4 % at the limit) and
  sums the shares of every accelerometer on one CAN interface. Regression:
  `accelerometers_on_one_can_bus_share_its_half`.
* **F9** (eddy image margin): measured before and after (below), stated in
  proposal 13.2 and `fw/README.md`, with the question about eddy probe plus
  accelerometer on one EBB36.
* **F10** (the fit's bound capped the spread): `error = period + spread`,
  uncapped.
* **Notes**: N1, N2, N3, N7 carried into proposal 13.3 (slice 4) and 13.4
  (slice 5); N4: a line in `docs/config.md` (what the device answers for an
  image built without the sensor); N5 (the reflash in the user guide): not
  done, as for every earlier wire change (12-status and this handoff say
  it); N6: nothing to do (pre-existing flake; it did not show in this
  round's run).
* **Fit attacks (review "Not covered")**: added
  `the_fit_holds_at_two_percent_off_nominal_and_over_a_long_drifting_stream`
  (±2 %, near the tick wrap: worst 161 ticks; 120 s at 20 ppm rate drift
  with late polls: worst 0.43 period, bound 2.4 periods). A drifting rate
  lets the fitted line pass before a sample's true instant (by the bend),
  still inside the stated bound. A clock-model step test is not the fit's:
  device ticks do not step; the conversion's uncertainty is the clock
  model's.

## F1, F2, F3: mechanism, bound, test

**F1.** `kiseki/trigger/arm` ends every running stream before it is passed
to M (`LinkCore::end_accels`, status `TriggerArmed`, unsent batches
dropped, only the empty last batch goes out); a start is refused while M's
published armed words (inputs, eddy probes) are non-zero; the flush ends a
stream that slipped in between (a start L took before M published the
arm). I chose ending the stream over refusing the arm: refusing needs a
new error in the existing `kiseki/trigger/arm` reply (out of the brief),
and a homing move must not fail because a measurement stream ran. Bound
for the device's own `Fault`: a topic is granted only with more than
`REPLY_RESERVE` (2) of `TX_SLOTS` (8) free, so at most 5 queued datagrams
plus 1 in the CAN path: **6 batches, 60 frames: 8.1 ms at 1 Mbit/s and
16.2 ms at 500 kbit/s back to back, up to 16.2 ms and 32.4 ms with the one
frame in flight** (135 bits per frame). Test
`a_fault_waits_behind_at_most_six_batches_of_a_stream_on_can`
(`crates/kiseki-host/tests/accel_can.rs`, the simulated CAN link with the
new `SimTx::can_bit_rate` drain): 60 frames ahead and 16.0 ms at 1 Mbit/s
(3200 Hz), 60 and 30.1 ms at 500 kbit/s (1600 Hz). The fw-core tests
`a_trigger_armed_refuses_a_start_and_arming_ends_a_running_stream` (five
complete batches waiting, the arm: only the empty `TriggerArmed` batch
goes out) and `a_start_that_raced_an_arming_is_ended_at_the_next_flush`.
Fewer batches per flush would not lower the 60 frames: the worst case
comes from the outbox's topic share filling across flushes on a link that
drains slower than the stream (the model shows it does at the share), and
a smaller burst would lose samples after a late poll on a fast link. Left
at five.

**F2.** `AccelStream { accel, on, seconds }`: 0 refused (`NoDuration`),
clamped to `ACCEL_STREAM_MAX_S` = **120 s** (about twice the 62.5 s sweep).
fw-core counts the stream's ticks at each flush (a backwards tick step
counts nothing) and ends it with a `TimeLimit` last batch after its
complete batches; nothing more is sent. Host-loss rules unchanged. Tests:
fw-core `a_stream_ends_at_its_time_limit_and_says_so` (2 s at 10 kHz ticks,
the 120 s clamp, the backwards step, the host-loss timeout off) and
`a_silent_host_with_no_host_loss_timeout_leaves_a_stream_that_ends_at_its_limit`
(simulated CAN link, host-loss timeout off, host silent 10 s: last batch
2.9999 s after the start in host time, 3 s in the device's drifting clock,
nothing from the device after it; the host later reads every sample and
`TimeLimit`).

**F3.** The device refuses a configuration whose rate needs more than
50 % of its own CAN bus (`AccelError::BusShare`; `kiseki_proto::
accel_rate_fits`, 1250 bits per batch as the config), and its token
bucket's interval is `accel_batch_min_us(bit rate)` (2.5 ms at 1 Mbit/s,
5 ms at 500 kbit/s, 2 ms on USB), so a fast or misbehaving sensor cannot
push the stream above the share. The bit rate comes from the board:
`Accelerometers::accel_bus_bit_rate` (default 0; on a CAN link 0 refuses
every rate, failing closed); the simulator passes the config's
`bitrate=`. I first added it as a `kiseki_fw_core::Config` field, as
`link` and `max_message` are: that cost the eddy EBB36 image 124 bytes (a
larger `Config` copied at start, a layout change in the receive loop), so
it moved to the trait, which costs an image without the sensor nothing.
Tests: fw-core `the_device_bounds_the_rate_to_half_its_can_bus` (3200 Hz
refused at 500 kbit/s and accepted at 1 Mbit/s, 1600 Hz at 500 k / 250 k,
800 Hz at 250 k, the fail-closed case, the bucket at 500 kbit/s: at most
200 + 4 batches in 1 s) and `the_device_holds_the_stream_to_half_its_can_bus`
(simulated CAN link: the refusal through the client, and the share
measured over 2 s at 3200 Hz / 1 Mbit/s, 1600 Hz / 500 kbit/s, 800 Hz /
250 kbit/s and with the sensor 10 % fast: 50.0 % at 125 bits per frame,
52.0 % with each frame's worst-case stuffing). Priority: batches go out on
`0x101 + 2N`, losing to host -> node traffic for node ids up to `N` and
winning against host -> node traffic for higher node ids; the 50 % share
bounds the sustained load the others see, the queued run (60 frames,
8.1 ms at 1 Mbit/s) a single frame's worst wait if the frames went back to
back (about one frame with one in flight).

**Found on the way** (simulator model, a hardware question for slice 5):
with one frame in flight the CAN path carries about 3700 frames/s at
1 Mbit/s and 1850 at 500 kbit/s, less than a stream at the 50 % share
(4000, 2000): the queue stays full and samples drop, counted (51 of about
1570 in 0.5 s at 3200 Hz). On CAN as built, 1600 Hz at 1 Mbit/s fits.

## Wire as it now is

`AccelStream { accel: u8, on: bool, seconds: u16 }`; `AccelError` +
`BusShare`, `NoDuration`, `TriggerArmed`; `AccelStatus` + `TimeLimit`,
`TriggerArmed` (terminal); constants `ACCEL_CAN_BATCH_BITS` 1250,
`ACCEL_CAN_SHARE_PCT` 50, `ACCEL_STREAM_MAX_S` 120; functions
`accel_batch_min_us`, `accel_rate_fits`. Batch unchanged: 8 samples, 64 B
worst, 63 B typical. Inside the commit that already changes `SCHEMA_HASH`;
`PROTOCOL_VERSION` unchanged. Host API: `accel_stream(accel, on)` became
`accel_start(accel, seconds)` and `accel_stop(accel)`; `AccelStream::ended`
returns `AccelEnd`.

## Image sizes (EBB36, `DEFMT_LOG=off ... cargo build-small`, text / data / bss)

| image | before this round | after | left of 104 448 |
|---|---|---|---|
| CAN | 88 436 / 168 / 13 224 | 88 428 / 168 / 13 224 | 15 852 |
| USB | 85 500 / 80 / 12 120 | 85 492 / 80 / 12 120 | 18 876 |
| eddy probe I2C.3,I2C.4 | 103 896 / 168 / 14 064 | 103 888 / 168 / 14 064 | **392** |

Trident tool image through `cargo build-fw`: 88 772 -> 88 764 text, data
and bss unchanged. An EBB36 image with both the eddy probe and the
accelerometer cannot fit the budget on these figures (driver estimated at
6 to 10 KiB): a question for the user before slice 5.

## Choices for the user

* Stream time limit: a start must carry a duration; 0 refused; maximum
  120 s (`ACCEL_STREAM_MAX_S`), clamped, not refused, above it; the end is a
  `TimeLimit` last batch, not a fault.
* A trigger armed while streaming **ends the stream** (last batch
  `TriggerArmed`, unsent batches dropped) rather than refusing the arm; a
  start while armed is refused (`TriggerArmed`).
* The device's bus-share cap is 50 % on the average model (125-bit
  frames): 3200 Hz on 1 Mbit/s is accepted at exactly 50 % (52.4 % worst
  case), and there a sensor faster than nominal loses its excess to the
  bucket (counted). The alternative, the worst-case model, would refuse
  3200 Hz on any classic CAN bus and 1600 Hz on 500 kbit/s.
* New errors: `BusShare`, `NoDuration`, `TriggerArmed`, with their texts in
  `accel_error_text`.
* A CAN board that gives no bit rate refuses every rate (fails closed).
* The config sums the shares of every accelerometer on one CAN interface.
* `Client::accel_start` drops every queued batch of that accelerometer
  (take the old stream's tail before starting again).
* The assembler ends a stream (`AccelEnd::NewStream`) on a newer-ticked
  batch that goes back in index, and only refuses an older-ticked one.
* Questions: a lower-priority CAN identifier for batches (a framing
  change); the eddy probe plus accelerometer EBB36 image and its budget.

## New tests

fw-core `a_stream_ends_at_its_time_limit_and_says_so`,
`a_trigger_armed_refuses_a_start_and_arming_ends_a_running_stream`,
`a_start_that_raced_an_arming_is_ended_at_the_next_flush`,
`the_device_bounds_the_rate_to_half_its_can_bus`; proto bus-share asserts
in `accel_batch_samples_decode_little_endian_and_bounded`; host
`a_refused_empty_batch_records_no_gap`,
`a_new_stream_ends_the_old_one_and_is_never_spliced`,
`the_fit_holds_at_two_percent_off_nominal_and_over_a_long_drifting_stream`;
`kiseki-host/tests/accel_can.rs` (4: restart without taking, silent host
and time limit, bus share, fault bound); config
`accelerometers_on_one_can_bus_share_its_half`; machine `accel.rs`
tightened (timestamp mean, plant at the true instant) and the rebooted
device's new stream fed to the old assembler. Simulator: `SimTx::can_bit_rate`
and `SimTx::firmware_can`, `SimConfig::link_bit_rate`. Each new test runs
in under 1 s; none goes on the slow list.

## Check results (final state, run once)

* `cargo test-quick`: 2036 passed, 31 skipped (92.6 s).
* `cargo test --workspace --doc`: ok (2 doc-tests). `cargo clippy
  --workspace --all-targets`: clean. `cargo fmt --check`: ok. thumbv6m
  line: ok.
* Every `cargo build-fw` line of `AGENTS.md` (resolve, flash plan, the
  Trident tool image): ok.
* Firmware block: all ok (`cargo fmt --check`; default build and
  `check-tick-code.sh`, both eddy builds; the three EBB36 `build-small`;
  both `build-h7`; timed bench-stream build; timed clippy; timed build and
  `check-tick-code.sh`; `cargo clippy --release`; `clippy-small`; both
  `clippy-h7`; `build-rp` and the UF2, 406 blocks; `clippy-rp`;
  fw-support tests 247 passed).
* Slow tests of the touched areas: `mutated_configs_never_panic`, the
  `eddy_probe` slow test, the three `thermal` slow tests: all pass.
* Not run (landing gate): Miri, `cargo test-gate`. Web block not run
  (nothing it builds changed). Each intermediate commit was not built on
  its own; the final state was.
