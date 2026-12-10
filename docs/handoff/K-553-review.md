# Review: K-553, STM32F103 I2C2 eddy probe bus, DMA shared with the LIS2DW12

Branch `k553`, commit 1925f9d1 (change vypqrqln). Reviewed read-only;
one experiment in a throwaway workspace (removed). Scratch:
`/tmp/claude-1000/-home-vladimir-proj-bullet/6a350f80-1955-498a-aafd-aea5b5498c6d/scratchpad/`.

Verdict: **land after a small fix round** (no blocker, no major). The
physical ownership is sound by construction, and every eddy trigger
path stays fail-safe: arming needs a fresh sample, and a stale one while
armed faults (`motion.rs` `eddy_probe_check`). The findings are about
fw-core's logical rule (one hole), doc accuracy, and test/hwtest gaps.

## Findings

### 1. minor: a keepalive expiry window lets both sensors be active logically

`crates/kiseki-fw-core/src/link.rs:1695-1701` (`eddy_probe_holds_dma`),
`:1762-1768` (`eddy_probe_stream` refusal), `:646-653` (`host_link_lost`).

The eddy stream counts as a hold only `&& !host_expired()`, but only
`host_link_lost` turns eddy streams off; a keepalive expiry leaves
`decimate != 0`. While the host is expired, the accelerometer's
configuration and stream start are accepted. Once the host is heard
again (H's next run), the old eddy stream holds again, so both hold at
once. A decimation change of that eddy stream is then accepted too,
because the refusal checks `!self.eddy_probe_streams()`.

Physically nothing is shared wrongly: the accelerometer task keeps the
channels and the eddy task waits for them. But the eddy stream silently
delivers nothing, and this breaks the decided rule ("refused, nothing
waits").

Evidence (experiment appended to `tests_accel.rs`, scratch file
`exp_host_expiry.rs`):

```
after expiry: eddy holds false
accel cfg after expiry: Ok(AccelChipId { devid: 229 }); eddy holds false
accel stream start: Ok(()); eddy holds false
after H ran: eddy holds true, accel run Some(AccelRun { .. run: 1 })
eddy stream 1: Ok(())
panicked: both hold: eddy stream true and accel stream
```

How it can be reached: an accelerometer activation must come within an
expiry window while an eddy stream is left on. The daemon does not do
this in its own flows, but a second client (`kiseki-device`), or the
daemon's first commands after a stall longer than the keepalive, could.

Fix direction: end eddy streams on a shared device wherever the
accelerometer stream is ended for host expiry (the flush path that
stops it "after expiry"), not only in `host_link_lost`. Then drop the
`!host_expired()` term, so the rule depends on state alone. Or make the
eddy stream refusal check `accel_holds_dma` on every `decimate != 0`
request, not only on the first. Add this sequence as a fw-core test.

### 2. minor: the docs say embassy's `Config::timeout` bounds the F1 v1 async driver; it does not

`fw/kiseki-fw-stm32/src/i2c_bus.rs:13-16, 25-27`; `docs/eddy-probe.md`,
"Sovol Zero toolhead" ("the same `Config::timeout` bound on its busy
waits ... as v2's").

In embassy-stm32 0.6.0 `src/i2c/v1.rs`, `self.timeout()` is used only in
the blocking paths (lines 160-361) and the slave paths. The async
`write_frame` and `read_frame` (lines 390-720) wait only through
`poll_fn` on interrupts and have no deadline and no busy wait. The only
bound on the F103 is the task's own `with_timeout`
(`ldc1612_task.rs:212, 219`), which exists, and the `OnDrop` and DMA
`Transfer` drop on cancel (also present in v1). No safety effect.

Fix direction: correct both texts. On the F1 the transfer bound is the
task's `with_timeout` alone, and `Config::timeout` is unused by the
async v1 driver.

### 3. minor: the physical release lag is untested, and no hwtest covers "measurement stops, eddy homing at once"

`crates/kiseki-sim/src/lib.rs:2227-2234`;
`crates/kiseki-machine/src/eddy_probe.rs:629-645`; K-610, K-611.

The simulator reads the eddy probe whenever fw-core's logical hold
says so. It does not model the time the physical channels need to
change hands, so the host's settle wait (2 conversions + 2 polls +
5 ms, about 20 ms at 250 Hz) is never checked against it.

On the device, an accelerometer stream stop is seen only at the
accelerometer task's next poll (up to `poll_us(Hz800)` = 10 ms). It
then writes standby and releases. The eddy task notices within one I2C
poll period and runs the bus clear, the driver build and a read. If a
previous I2C failure left `pause` set, the retry pause comes before all
of that.

If the sum exceeds the settle wait, the arming is refused as not ready.
That is a clean refusal, not a hazard, but it would make "resonance
measurement, then G28 Z" fail intermittently. K-611 step 4 measures in
the other order, and K-610 step 3 checks eddy readings "within 10 ms"
of a stream start, with no homing.

Fix direction: add an hwtest step (K-610 or K-611): stop an
accelerometer stream, then start eddy Z homing or a probe-at within
50 ms, 20 times; no not-ready refusals. Optionally make the host's
settle wait for an actual fresh sample (poll the device's latest
eddy sample tick, bounded) instead of a fixed time.

### 4. minor: the host infers sharing from the config, not from the device

`crates/kiseki-machine/src/eddy_probe.rs:569-572`;
`crates/kiseki-machine/src/sim.rs:810-815`.

`shares_dma` is "the config has an accelerometer on the eddy device and
the device is an F1". If the image and the config disagree, Z homing
fails with the generic "refused to arm ... no eddy probe sample". For
example: the image was built with both sensors and the accelerometer
was later removed from the config, or a config check does not catch
the mismatch. The failure is safe but misleading. Holding when the
image does not share is harmless.

Fix direction: if a firmware-options or board-hash check at bring-up
already refuses such a mismatch, say so in `docs/eddy-probe.md`.
Otherwise, take the flag from the device: a capability bit, or a
`shares_dma` field in an existing info reply. That is a wire change,
so it is best folded into this branch's `SCHEMA_HASH` change.

### 5. note: SPI2's pins float between periods of use on the shared image

`fw/kiseki-fw-stm32/src/spi_bus.rs` (`SharedPort::open`, the `Spi`
dropped per period). Dropping the embassy `Spi` puts SCK, MISO and MOSI
in analog/disconnected mode (embassy-stm32 0.6.0 `gpio.rs:822`,
`Flex::drop`). With CS held high the LIS2DW12 ignores SPI. Until the
first configuration writes CTRL2 `I2C_DISABLE`, though, its I2C
interface is live on floating SCL/SDA (its SCK/MOSI). Spurious traffic
matching its address is improbable, and nothing like this happened
before (the pins were driven for good).

Fix direction: none required. Either keep SCK/MOSI as GPIO outputs at
their idle levels while released (as CS is), or note it in the
`spi_bus.rs` module doc and hwtest 361.

### 6. note: the extra I2C2-only check in `kiseki-fwbuild` cannot fire

`crates/kiseki-fwbuild/src/printer.rs:209-225`.
`tables::eddy_probe_bus(.., Family::F1)` already returns only I2C2
(`STM32F103_I2C`), so `stm32f1_i2c_parts(&bus.periph).is_none()` is
never true. It is harmless as a guard against a future table entry.
Either say that in the comment, or rely on the table's own error, which
already names "I2C2: SCL PB10, SDA PB11".

### 7. note: the K-553 checklist item is still open

The issue's review todo ("the build accepts both on the F1 only with
this sharing") is met: `build.rs` sets `shared_sensor_dma` whenever
both sensors are in an F1 image, and there is no way to build both
without it. Tick it when the issue is closed.

## What held up

- **Physical ownership.** `DmaShare`/`Claim` keep the channel tokens in
  one `Cell<Option<T>>`, so only one task can have them at a time, by
  construction. Both drivers borrow from `Claim::get()`, so the borrow
  checker forces the driver to drop before `release`. `release` is
  reached on every path out of a session: `End::Idle`, and the
  `!holds_dma` loop head after `Failed` or `Switch`. The accelerometer
  side releases after `serve` returns with no work. Neither task drops
  a session mid-transfer for a hold change: `holds_dma` is checked only
  between polls and jobs. A timed-out transfer drops the embassy DMA
  `Transfer`, which stops the channel, and the I2C `OnDrop`, which
  clears DMAEN and the interrupts. The next driver build resets the
  peripheral (`enable_and_reset_without_stop` plus SWRST in v1 `init`).
  No other F1 code takes `DMA1_CH4/5` (grep; a second move would not
  compile), and every NVIC line, I2C2_EV/ER and DMA1 CH4/CH5 included,
  is set to the HAL level (`chip/f1.rs` `set_interrupt_priorities`).
- **The logical rule** (`link.rs`): eddy config and stream start are
  refused while an accelerometer job (taken or not; `job` stays `Some`
  until `finish`) or stream holds the channels, and the other way
  round. An armed eddy trigger holds. A stream stop is never refused.
  Host link loss ends eddy streams. Session end cancels an eddy job
  while the task may still run it; the physical lock covers that.
- **Eddy Z homing and triggered moves are fail-safe.** Every
  `TriggerCondition::EddyProbe` user goes through `run_triggered`: Z
  homing, probe descents and the travel guard (`guard.rs:389`). It
  holds, and so do `home_eddy_probe_run`, `measure_bed_with` and
  `eddy_probe_measure`, each pairing hold and release on every exit.
  Arming refuses without a fresh good sample (`motion.rs:925-933`). An
  armed trigger without new samples faults `EddyProbeStale` after
  `stale_ticks` (`motion.rs:1660-1663`). If the accelerometer streams
  when homing starts, the hold's stream-on is refused with
  `AccelActive`. The machine stays `Ready` and nothing moves
  (integration test `sensor_dma`, run). Measurement readings are
  filtered by tick window, so a late hold sample cannot enter a point's
  measurement.
- **embassy-stm32 0.6.0 v1 async.** DMA on reads of 2 bytes or more
  sets `LAST` and STOP after the DMA completes, and 1-byte reads take
  the NACK/STOP path at ADDR. The LDC1612 task reads only 16-bit
  registers, so always 2 bytes. Whether that works on the F1 is for
  hwtest 360. `OnDrop` on cancel, and the errata SWRST on construction,
  are as the code assumes.
- **Build acceptance.** F1 + I2C2 + accelerometer always gives
  `shared_sensor_dma`. The G0 still uses DMA1 CH1/CH2 and its own
  bindings. H7 is refused. The config refuses `internal-pull-ups` on
  the F103. Test configs and the `check-fw-config.sh` line are present.
- **Wire.** Two variants appended; the host texts name the busy sensor.
- **The three tests that failed under load.** They are not plausibly
  affected. The branch changes `kiseki-host` only in error texts, and
  `kiseki-sim` only adds a `holds_dma` read inside the eddy-probe
  block. All three pass here: `profile_b_*` 2.6 s each,
  `a_stop_is_never_dropped...` 0.015 s.

## Checks run (once each, no full gate)

- `cargo nextest run --workspace --profile gate -E 'test(shared_dma) |
  test(sensor_dma) | fw-core tests_accel | fw-core tests_eddy_probe |
  the relay stop test | test(profile_b_)'`: 41 passed in 2.64 s (build
  already up to date in the builder's workspace).
- `fw/`: `cargo test -p kiseki-fw-support --features build --target
  x86_64-unknown-linux-gnu`: 398 passed (3.5 s), the `shared_dma_*`,
  `sensor_dma` and ldc1612/adxl345 task tests among them.
- Experiment for finding 1 in a throwaway workspace (the build took
  56.8 s); it fails as described above.

## Not checked

- No firmware image built or size verified. `check-host.sh`,
  `check-fw.sh` and `check-fw-config.sh` were not rerun; the
  implementer's results are in the handoff.
- The F1 v1 2-byte DMA read on silicon, and STM32F103 errata against
  this exact sequence: hardware only (hwtest 360).
- `fw/kiseki-fw-rp/src/ldc1612.rs` (signature adaptation only) was
  read, not exercised.
- The web front end and API: no change there.

## Delta review of the fix round (1925f9d1 -> 37ec3fcf)

Same change vypqrqln, read-only, experiments in a throwaway workspace
(removed). Experiment sources:
`/tmp/claude-1000/-home-vladimir-proj-bullet/2a72e5a8-bd79-467e-b61c-43f11d553bf1/scratchpad/exp/experiments.diff`.

Verdict: **land**. Findings 1 to 7 are fixed or answered as described in
the handoff. Nothing in the delta can keep an eddy trigger armed without
fresh samples or put both sensors on DMA1 ch4/5. The delta findings
below are minor (two) and notes (three).

### D1. minor: an eddy stream the returning host starts is ended silently if L's chore runs before H clears the expiry

`crates/kiseki-fw-core/src/link.rs:2051-2055` (`flush_accel_batches`);
`house.rs:257-264` (only H clears `host_expired`).

`flush_accel_batches` ends eddy streams on every chore pass while
`host_expired()` holds. That flag is cleared only on H's next run after
L has heard the host. When the host's first request after an expiry is
an eddy stream start (a hold or a measurement), L accepts it (`Ok`). If
the chore slot then runs before H, the stream is turned off and the
host is not told.

Evidence: a fw-core experiment (`exp_delta_expiry_window` in the diff
above):

```
eddy stream start after expiry: Ok(()); holds true
after L's chore before H: holds false
after H ran: holds false
```

Effect: the host holds a stream the device has dropped. Arming then
finds no fresh sample and is refused as not ready, and a measurement
inside the hold gets no samples. The outcome is safe, but the failure
is spurious. The accelerometer had the same window before this branch:
a stream started in that gap is stopped by `stop_accels`.

Fix direction: end the eddy streams once per expiry, not on every pass
while expired. For example, keep in L the `heard` count at which it
ended them, and skip the stop once `p.lw().heard()` has moved past it.
Or refuse a stream start while `host_expired()` with an error, so the
host sees it. Add the sequence above as a test.

### D2. minor: the release-bound test misses the worst point of the poll cycle

`fw/kiseki-fw-support/src/adxl345_task_tests.rs:1034-1066`.

The stop instants `10 p + i p/8 + 77` start just *before* a poll (lag
about 11 µs) and step through the cycle in eighths. None lands just
after a poll's `link.run()` check, which is the worst case: one full
period, the poll and the standby write. With `RELEASE_LAG_US` cut to
`poll_us(Hz800)` (10 ms), and then to 9 ms, the test still passes; the
largest lag it sees is 8 761 µs. Moving the stop points to 13 to 523 µs
after the poll gives lags of 9 998, 9 988, 9 938 ... µs at 800 Hz,
4 998 µs at 1600 Hz and 2 498 µs at 3200 Hz. Both runs are in the diff
above.

So the constant is right: the worst case is about 10.0 ms against
12 ms, and the 2 ms covers the poll and the standby write. The test
does not show it, as the handoff claims ("every point of the poll
cycle").

Fix direction: add stop points just after the poll instant (a few µs to
p/8 after it). Also assert that the largest lag seen is at least
`poll_us(rate) - p/8`, so the test proves it reached the worst case.

### D3. note: settle-time numbers in the docs

`docs/eddy-probe.md:537` gives "about 32 ms at 250 Hz on a 400 kHz
bus". The formula gives 12 + 2 × 4 + 2 × 1 + 5 = 27 ms
(`eddy_probe_timing::poll_us(400)` = 1 000 µs; conversion 1/250 s). The
fix-round account says the old wait was "about 20 ms", but it was
15 ms, as the handoff's own choice 2 (line 83) says. Choice 2 does not
mention the added 12 ms either. Fix: correct the three numbers.

### D4. note: the capability's main claim is not tested

`crates/kiseki-machine/src/sim.rs:810-815`;
`docs/eddy-probe.md:371-374`.

The simulator sets `shared_sensor_dma` with the same config rule the
host used before (eddy probe and accelerometer on one F1 device). The
`sensor_dma` tests therefore pass under either host rule. One case is
untested: an image built with both sensors and a config that names only
the eddy probe still homes. The doc states it.

The capability is correct by construction on hardware: one
`cfg!(shared_sensor_dma)` drives both the device rule and the field,
on both STM32 HAL structs; RP2040 keeps the default `false`. So this is
a test gap, not a defect.

Fix direction: add a `SimOptions` override per device. Then test that
flag on with no accelerometer in the config gives a hold and homing,
and that flag off with an accelerometer gives no hold.

### D5. note: K-610 step 7's analyser expectation measures the wrong interval

K-610 step 7 expects 12 ms from "the last SPI2 transfer (the standby
write) to the first I2C2 read". But 12 ms (`RELEASE_LAG_US`) bounds the
time from the *stop* to the standby write and release. The analyser
cannot see the stop. From the standby write to the first I2C2 read is
the eddy task's part: at most one eddy poll (1 ms at 400 kHz), then the
bus clear and the first read, so about 1 to 2 ms.

Fix: expect about 2 ms (one eddy poll period plus the clear) from the
standby write to the first I2C2 read. If the 12 ms part is to be
measured, take the stop from the request's USB capture, or from the
`accel` topic's end tick.

### Delta: what held up

- **Expiry fix (finding 1).** The stop sits in L's chore after
  `stop_accels`. Both are logical state only; the physical handover
  stays with the tasks' `Claim`. An armed eddy trigger still holds
  through an expiry, because the `armed_eddy_probes()` term is
  untouched and `stop_eddy_probe_streams` only zeroes `decimate`/`fill`.
  Expiry itself posts `STOP_HALT`, so no homing move goes on without
  the host. With `!host_expired()` dropped there is no state left in
  which an eddy stream is on while the accelerometer holds:
  - accelerometer configuration and start are refused while the stream
    is on;
  - loss and expiry end the stream before the accelerometer can be
    accepted;
  - a fault blocks the accelerometer.

  The builder's test reproduces the original sequence.
- **Capability (finding 4).** The field is appended to `Capabilities`,
  and `SCHEMA_HASH` changes with it (proto tests pass, `max_messages_fit`
  covers it). The device reports it from `hal.shares_dma_with_accel()`.
  The host takes it from `d.info.caps`. If it is absent or false, there
  is no hold: correct, because such an image samples whenever
  configured. If it is true, every eddy operation holds. It cannot
  disagree with the device's behaviour. `docs/protocol.md` lists it.
  `PROTOCOL_VERSION` is untouched.
- **`RELEASE_LAG_US`.** The bound covers every rate: `poll_us` is
  largest at 800 Hz. `next_poll` never waits more than one period after
  a poll's scheduled start unless the poll overran. A transfer is
  bounded by `TRANSFER_TIMEOUT_US` = 1 ms on a failing bus, which falls
  outside "on a working bus", as stated. On the eddy side:
  - the eddy task re-tries `claim()` each eddy poll;
  - the bus clear takes µs;
  - the I2C retry pause is not covered, as documented: the failure is a
    clean not-ready refusal.

  `hold_settle` adds the lag to the old formula and starts after the
  stream-on reply, which comes after the stop. That makes it
  conservative. The `hold_settle` test checks the formula, not timing,
  which is fine since the simulator does not model the handover.
- Findings 2, 5, 6 (texts) and 3 (hwtests K-610 step 7, K-611 step 5;
  step 8 for note 5) are present. K-611 step 5 tests the right thing
  (G28 Z right after a resonance measurement, 10 times).

### Delta: checks run (once, builder's workspace `target/`)

- `cargo nextest run --workspace --profile gate -E 'test(shared_dma) |
  test(sensor_dma) | test(hold_settle) | package(kiseki-proto) |
  (package(kiseki-fw-core) & test(eddy))'`: 56 passed, 3.3 s.
- `fw/`: `cargo test -p kiseki-fw-support --features build --target
  x86_64-unknown-linux-gnu shared_dma`: 5 passed, 0.2 s.
- Experiments (D1, D2) in workspace `rv-k553d`, since forgotten and
  removed.

### Delta: not checked

No `check-host.sh`, `check-fw.sh`, `check-fw-config.sh` or image
builds; the handoff's numbers stand. Nothing on hardware.
