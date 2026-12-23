# Load cell (HX711)

The reference for probing by nozzle force through a load cell read by an
HX711: chip facts, wire, device behaviour, the host's tare and contact
fit, the firmware reader, the configuration and the simulator. Built: the
wire, the device side in fw-core (the `LoadCell` trigger condition), the
STM32 reader (build option `load-cell`), the board-file and printer-config
`load-cell` nodes with the check of the probe speed against the rate, the
host client and maths, the machine's configuration of each load cell and
the `LOAD_CELL_READ` summary of raw readings, Z homing and probing by the
contact fit, the sample-delay calibration, the raw readings on the
monitor feed and in recordings, and the simulator. Not planned:
calibration to grams, drift compensation and other load-cell ADCs.

Code: `kiseki-proto` (types), `kiseki-fw-core/src/load_cell.rs` and the
`LoadCell` arms in `motion.rs` and `link.rs` (device),
`fw/kiseki-fw-support/src/hx711.rs` and `fw/kiseki-fw-stm32/src/load_cell.rs`
(reader), `kiseki-board` and `kiseki-config/src/load_cell.rs` (nodes),
`kiseki-host/src/load_cell.rs` (timing, tare, contact fit, summary of
raw readings), `kiseki-machine/src/load_cell.rs` (bring-up, read, the
readings held for the telemetry tap),
`kiseki-machine/src/load_cell_probe.rs` (the approach, homing, probe
descents, the delay calibration), `kiseki-gcode` (`LOAD_CELL_READ`,
`LOAD_CELL_CALIBRATE_DELAY`), `kiseki-sim/src/load_cell.rs` (simulated
chip); tests `kiseki-fw-core/src/tests_load_cell.rs`,
`kiseki-host/tests/load_cell.rs`, the `load_cell` and `load_cell_homing`
modules of the `kiseki-machine` integration tests, the `load_cell` module
of the `kiseki-gcode` ones.

Source for every chip fact: Avia Semiconductor HX711 datasheet, English,
2009-06 (page numbers are the PDF's).

## Device/host split

As for the eddy probe ([eddy-probe.md](eddy-probe.md)): **raw counts on
the device, maths on the host.**

- Device: reads the chip, timestamps every conversion, classifies it
  (saturated, stuck), keeps a median-of-three filter, streams raw samples
  on request, and runs the trigger "filtered value minus tare past a
  threshold for N consecutive samples, with a force limit either way".
- Host: picks the timing from the chip's rate, tares from streamed samples
  at rest, chooses the threshold and limit in counts, and fits the contact
  position from the streamed force against the stepped-out position.

## Chip facts used

- PD_SCK is the serial clock and the power-down input; DOUT the data
  output; RATE selects 10 SPS (low) or 80 SPS (high) (p. 2).
- DOUT high: no conversion ready, PD_SCK should be low. DOUT low: a
  conversion is ready. 25 to 27 PD_SCK pulses shift out 24 bits, MSB
  first; the 25th pulls DOUT high again; fewer than 25 or more than 27 in
  one conversion period is a serial error (p. 4).
- Pulses per reading choose the next conversion's input: 25 channel A gain
  128, 26 channel B gain 32, 27 channel A gain 64 (p. 4, Table 3).
- Timing: DOUT falling to the first rising edge at least 0.1 µs (T1);
  rising edge to valid data at most 0.1 µs (T2); high time 0.2 µs min,
  1 µs typical, **50 µs max** (T3); low time 0.2 µs min (T4) (p. 5).
- PD_SCK high for more than 60 µs powers the chip down; returning low
  resets it, at channel A gain 128 (p. 5).
- Data: 24-bit two's complement; out of range it reads `0x800000`
  (minimum) or `0x7FFFFF` (maximum) until the input returns (p. 3, p. 4).
- Settling after power-up, reset or a channel or gain change: 400 ms at
  10 SPS, 50 ms at 80 SPS (p. 3).
- Input noise at gain 128: 50 nV rms at 10 SPS, 90 nV rms at 80 SPS
  (p. 3). The full-scale input at gain 128 is ±0.5 AVDD / 128 (p. 3),
  ±20 mV at 5 V: 2.4 nV per count, so the noise is 21 to 38 counts rms.
  The datasheet gives no noise figure at the other gains.
- The datasheet does not say what the digital filter is or how long
  after the force a reading stands for (its delay). The settling time of
  four conversion periods suggests a filter longer than one period.

## Wire

Keys and the general rules: [protocol.md](protocol.md) "Load cell".

| message | kind | body |
|---|---|---|
| `kiseki/load-cell/cfg` (0x34) | request -> `Result<(), LoadCellError>` | `LoadCellConfig { load_cell, gain, sample_offset_ticks, ready_timeout_us, stale_ticks }` |
| `kiseki/load-cell/stream` (0x35) | request -> `Result<(), LoadCellError>` | `LoadCellStream { load_cell, decimate }` (0 = off; boots off) |
| `kiseki/load-cell/batch` (0x4d) | topic device -> host | `LoadCellBatch { load_cell, dropped, count, samples: [LoadCellSample { tick, reading }; 4] }` |
| `kiseki/trigger/arm` | | `TriggerCondition::LoadCell { load_cell, tare, direction, threshold, limit, count }` |

- `LoadCellGain`: `A128`, `B32`, `A64` (`pulses()`: 25, 26, 27).
- `LoadCellReading`: `Raw(i32)` (sign-extended, unfiltered) or
  `Failed(LoadCellFailure)`: `NoDataReady`, `DoutStuckLow`,
  `SaturatedHigh`, `SaturatedLow`, `Stuck` (`code()` 1 to 5, the fault
  detail).
- `LoadCellDirection`: `Positive`, `Negative`, `Either`: the sign of
  `filtered - tare` that pressing the nozzle gives.
- Related: `LoadCellError::{NoSuchLoadCell, BadParameter, Armed,
  Faulted}`, `GroupError::LoadCellNotReady`, `StopCause::LoadCellFault`,
  `FaultSource::LoadCell(n)`, `FaultCode::{LoadCellError, LoadCellStale,
  LoadCellForceLimit}`.
- Batches: 4 samples, at most one per 15 ms (`LOAD_CELL_BATCH_MIN_MS`,
  266 samples/s, above the chip's 80); excess samples are dropped and
  counted.

## Device behaviour (fw-core)

- `load-cell/cfg` checks the timing (`stale_ticks` 1 ms to 2^31,
  `ready_timeout_us` at least 1 ms), refuses while a load-cell trigger is
  armed (`Armed`), stores the configuration and bumps its generation. The
  reply is immediate: the chip has no id to check, and a missing chip
  shows as failed readings. Board code reads the configuration and its
  generation (`load_cell_config`), resets the chip when the generation
  changes and passes the generation back with every reading
  (`load_cell_sample`); a reading of an older generation is dropped.
- Each reading is stamped `read_tick - sample_offset_ticks`: the host's
  sample delay, the time from the force a reading stands for to its read.
- **Classification** (L, per reading): `0x7FFFFF` is `SaturatedHigh`,
  `0x800000` `SaturatedLow`; 6 readings in a row with the same value
  (`LOAD_CELL_STUCK_SAMPLES`) are `Stuck`. With the chip's own noise
  (21 to 38 counts rms at gain 128) two readings agree by chance about
  once in 75 to 135 readings, six in a row once in 10^9 readings or more
  rarely, if the noise is independent from one reading to the next. At
  gain 32 or 64 a count is two or four times larger, and if the input
  noise is the same, six equal readings come about once in 10^6 to 10^9
  readings; a false `Stuck` stops a probing move, which is safe. Six
  periods are 75 ms at 80 SPS. A failed reading, from the reader or
  classified here, restarts the filter; a value that stays frozen keeps
  reporting `Stuck`.
- **Filter**: the median of the last three raw readings. There is no
  filtered value until three readings have come since the last (re)start
  (a configuration or a failed reading, saturated and stuck ones
  included), so neither a spike nor a stale stuck value reaches the
  trigger, not even among the first readings; a step in force shows one
  sample later. The trigger sees only the filtered value; the stream
  carries the raw one.
- **Arm**: refused `LoadCellNotReady` unless the load cell is configured
  and has a filtered value (three readings since the last restart), that
  value is good and at most `stale_ticks` old, and it is less than `limit`
  from `tare` either way;
  `AlreadyTriggered` if it is already past the threshold in `direction`;
  `BadParameter` for `count` 0 or above 16, `threshold` 0 or at least
  2^24, `limit` not above `threshold` or at least 2^25.
- **Check** (every motion tick, in the fast path after the motion
  samples, on the latest sample): a new sample whose filtered value is
  `limit` or more from `tare` either way stops the group
  (`LoadCellFault`) and latches a `StopMotion` fault
  (`LoadCellForceLimit`, detail the size in counts). Otherwise, past the
  threshold in `direction` extends the run (the trigger tick is the run's
  first sample), below resets it; `count` in a row fires like a switch
  (local stop on the same tick, `Triggered`). A failed reading stops and
  faults (`LoadCellError`, detail the failure code); so does a new sample
  with no filtered value, which follows a failure that a good reading
  replaced before the motion tick looked (`LoadCellError`, detail
  `0xFFFFFFFF`); so does no new sample for more than `stale_ticks`
  (`LoadCellStale`, detail the age).
- **Why a limit as well as the threshold**: the raw direction of a press
  depends on how the cell is mounted and wired. With the wrong `direction`
  the threshold never fires; the limit then stops the nozzle at a bounded
  force (counted from the tare: "A nozzle already on the bed" below)
  instead of driving on to the end of the move. It also bounds the
  force if the stop of a relayed group is late. It does not help when the
  reading stops following the force; those cases are bounded in time
  instead (below).
- **How far the nozzle travels before the stop.** Each way the device can
  stop takes a time; the travel is that time times the probe speed, plus
  the motion tick and the stop's deceleration, plus the host relay when
  the Z motors are on another device (below). With R the rate and
  `count` the trigger's:

  | case | time | 80 SPS, `count` 2 | 10 SPS, `count` 2 |
  |---|---|---|---|
  | the trigger, after the force reaches the threshold | (`count` + 1) / R plus the sample delay | 44 ms | 350 ms |
  | a frozen reading (`Stuck`) | 6 / R | 75 ms | 600 ms |
  | no reading at all (stale) | `stale_ticks` less the sample delay: 4 / R plus 10 ms | 60 ms | 410 ms |
  | no data-ready (`NoDataReady`) | 1 / R plus `ready_timeout_us` | 50 ms | 400 ms |

  (host timing from `config`, sample delay half a period). At 3 mm/s that
  is at most 0.23 mm at 80 SPS but 1.8 mm at 10 SPS: the probe speed must
  fall with the rate. `kiseki_host::load_cell::stop_delay_s` gives the
  longest of these times. When the cell's device does not drive the Z
  motors (the SV06 ACE: cell on the toolhead, Z on the main board) the
  stop reaches them through the host, which has no tighter bound than the
  50 ms keepalive timeout ([triggered-stops.md](triggered-stops.md) "Stop
  paths").
- Batches go out from the eddy probe's flush slot of the housekeeping
  rotation.

## Firmware

The STM32 images read the cell when built with the `load-cell` option
(`fw/README.md` "Load cell"): a thread-mode task polls DOUT every 0.5 ms,
clocks a conversion out with each PD_SCK high phase about 3 to 5 µs on
the F103 (well under the 50 µs maximum) and interrupts masked only while
it is high, and hands the reading to fw-core
with the tick of the poll that saw data-ready. A new configuration resets
the chip (PD_SCK high 200 µs, then low); the four readings of the settling
time after it, and four more after a gain other than A128 takes effect,
are dropped. DOUT still low after the last pulse is `DoutStuckLow`, no
data-ready for the ready timeout `NoDataReady`.

## Configuration

The board file's `load-cell` gives the pins, the pull on DOUT and the rate
(the RATE pin is wired on the board); the printer config's `load-cell`
gives the trigger, tare and approach settings
([config.md](config.md) "Load cell",
[board-definition.md](board-definition.md) "Load cell"). The loader
refuses a probe speed whose travel before the Z motors stop exceeds
`max-overtravel` (default 0.3 mm). The time it checks,
`kiseki_config::load_cell::check_delay_s`, is the longest time of the
table above for the board's rate and the config's `count`, with two
worst cases taken in:

- the sample delay is the larger of `sample-delay` and the chip's
  settling time, four periods: a filter that takes four periods to settle
  may answer the contact's ramp that late, and a measured delay is not
  yet a bound. Samples are still back-dated by `sample-delay` alone;
- 50 ms more when a Z motor is on another device than the cell (the
  keepalive timeout, `kiseki_host::trigger::Keepalive`'s default).

At 80 SPS and `count` 2 that is 87.5 ms on the cell's own device and
137.5 ms relayed: 0.26 mm and 0.41 mm at 3 mm/s. Without these two terms
`kiseki_config::load_cell::stop_delay_s` agrees with the host's
`stop_delay_s`.

The SV06 ACE toolhead's HX711 is on PD_SCK PB13 and DOUT PB15 with the
MCU pull-down; the rate is taken as 80 SPS until measured. PB5, a third
line of its front end, may be tied to the probe input PB6; it is in no
resource or header of the board file, so nothing drives it. The Z motors
are on the main board, so the printer config probes at 2 mm/s (at most
0.28 mm relayed).

## Host

`kiseki_host::load_cell`:

- `config(load_cell, gain, rate_sps, tick_rate_hz, sample_delay_s)`:
  `sample_offset_ticks` the sample delay; `ready_timeout_us` three
  periods; `stale_ticks` the sample delay plus four periods plus 10 ms.
  The device measures a sample's age from its back-dated tick, so the
  silence it tolerates after a read is four periods plus 10 ms whatever the
  delay: at 80 SPS, 37.5 ms and 60 ms.
- `assumed_sample_delay_s(rate_sps)`: half a conversion period (6.25 ms
  at 80 SPS). This is an assumption, not a chip fact (see "Chip facts
  used"); it stands until the delay is measured on the machine.
- `stop_delay_s(config, rate_sps, tick_rate_hz, count)`: the longest time
  from an event to the device's stop (the table above).
- `tare(samples, n, max_spread)`: the mean of the last `n` samples, taken
  with the toolhead at rest right before the approach; refused if any
  failed or they spread by more than `max_spread` counts (not at rest, or
  a noisy cell).
- `read_before_stop(samples, sample_offset_ticks, stop_tick)`: the good
  samples read before the device began its stop.
- `fit_contact(points, limits)`: the contact from an approach's points
  in time order (travel towards the bed at the sample's tick, force in
  the pressing direction relative to the tare).
- `delay_error_from_two_speeds(c1, v1, c2, v2)`: how much longer the true
  sample delay is than the configured one, from contacts fitted at two
  probe speeds.

- `summarise(readings)`: from readings with their times, the count; of
  the good ones the mean, shortest and longest interval between them, the
  mean, standard deviation (about the mean), smallest, largest and drift
  (the slope of a least-squares line, counts per minute); failed readings
  by kind.

### Machine

At bring-up the machine configures every config `load-cell` on its device
(`config` with the board's rate, the device's tick rate and
`sample-delay`), after the eddy probe. A refusal is a bring-up warning
naming the load cell and its device, and the machine runs; reads of it
then refuse with the same reason. An image built without the reader
does not know the load-cell endpoints (or has no load cell 0): the reason
is "this firmware image has no load cell: rebuild it with `cargo fw build
--config <file> --device <device>`", with the printer config's file and
the device's name filled in. Such an image normally fails bring-up
earlier: the firmware options are part of the build hash, so only
`--allow-firmware-mismatch` gets that far.

`recover` sends each configuration again, after the heaters are re-armed,
with a halt point before each: a device that reset lost it, and one that
did not resets the chip, which then settles again (four conversions:
50 ms at 80 SPS). A refusal or a lost reply (the client's request
timeout) is a warning, `Machine::take_warnings`, and the machine
recovers; `M999` replies with these warnings, and the daemon turns those
left after an API recover into `warn` events. A device that resets on
its link is normally lost (a USB device enumerates again, a CAN node
falls silent) and the machine has to be restarted, which configures it
at bring-up.

`Machine::load_cell_read(name, seconds)` (G-code `LOAD_CELL_READ`) waits
for queued motion and streams every raw reading (`load-cell/stream`
decimate 1) for `seconds`, more than 0 and at most 120. Like the heat
wait it takes the machine lock only for each poll (every 5 ms: halt and
abort checked, devices serviced, batches taken), so status, heaters and
fans stay live during a read. A fault or a halt ends it with `Faulted`,
an abort with `Refused`. It takes the readings stamped from the stream's
start to `seconds` later, turns the stream off on every exit (a stream
start whose reply was lost is turned off before the error) and
summarises them with `summarise`, timed with the device clock's measured
rate. The interval comes from the good readings only: the reader reports
`NoDataReady` each ready timeout (three configured periods) without a
conversion, so a 10 SPS chip on an 80 SPS configuration gives two failed
readings between good ones 100 ms apart. `dropped` counts readings: the
device's batch overflow (`LoadCellBatch::dropped`) and the readings of
the batches the host dropped (buffer full); a batch lost on the link has
no sequence number and shows only as a long interval. No reading at all
is refused: with less than two conversion periods asked for, as too
short; otherwise as a chip or image to check. With several load cells it
needs the name. The standard deviation is about the mean, so a drift
adds to it (a ramp of `d` counts over the read adds `d / sqrt(12)` rms).
The drift needs a long read: with the chip's noise at 80 SPS a 10 s read
gives it to about ±100 counts per minute, a 30 s read to about ±20.

### On the monitor

Every batch the host takes while a cell streams (`LOAD_CELL_READ`, the
approaches of homing, probing and `LOAD_CELL_CALIBRATE_DELAY`) also goes
to the telemetry tap, as `load_cell` records ([monitor.md](monitor.md)
"Stream format"): each reading's raw counts (`null` for a failed one),
its device tick unwrapped and its time through the device's clock model,
and the readings lost (by the device, the host's inbox or the tap);
each approach adds a `tare` mark (when the tare was taken, its counts), a
`trigger` mark (the device's trigger tick) and an `end` mark (its stream
stopped, whatever the outcome). A tare applies to the readings after it
until its approach's end, so a `LOAD_CELL_READ` shows only raw counts.
The contact fit is not on the feed: it is in the travel of the approach,
not in time, and the console note of each approach says it.

The machine holds the readings only while a tap with a feed takes them
(the daemon's default), and the tap takes them only between machine
operations. Homing holds the machine for each approach, and a bed mesh,
a Z tilt or a probe of several samples for the whole sequence; the
readings of that time reach the feed when it ends (each reading keeps
its own time). The machine holds at most 2048 readings (about 25 s of
one cell at 80 per second) and 256 marks: past that the oldest readings
go, counted as lost, and the marks older than every reading held go with
them, counted as marks lost, except the tare still in force at the
oldest reading kept. So a long sequence shows its last approaches, each
reading against its own approach's tare. The web's Load cell panel
charts the raw counts and the counts from the approach's tare against
the threshold; `ks-tui`'s Heaters panel says each cell's newest reading,
its tare and the force from it.

### Contact fit

The trigger stops the approach; it does not give the contact height. It
fires some way past the contact: the threshold's compression, plus one
sample for the median and `count - 1` more, plus the conversion period
(at 3 mm/s one sample is 37.5 µm; the simulator's default spring stops
about 0.2 mm past the contact with `count` 2). The position at the
trigger tick is therefore not used as the result.

Force against travel is flat in free air and rises roughly linearly once
the nozzle touches. The chip's filter rounds the knee between the two
over the travel of its length. The fit is a continuous two-piece line (a
hinge) with a rounded knee, `f = a + b p + k r(p - c, w)`, by least
squares: `r(x, w)` is `max(0, x)` averaged over the travel `w`, a parabola
between the two lines. It is linear in `a`, `b`, `k` for a fixed knee `c`
and rounding `w`; for each `w` from 0 to 4 sample steps in half steps
(the chip settles in four conversions, so its filter is no longer), `c`
is searched over the sample positions and refined by golden section
between the best one's neighbours, on travel scaled to 0..1 so the unit
does not matter. The best pair is taken; its knee, where the two lines
meet, is the contact.

A sharp knee fitted to a rounded one lies too shallow, by more the fewer
samples lie past the rounding: more on a stiff cell and at a higher
speed, and by an amount that depends on where the samples fall. In a
model of a four-conversion average that is 4 µm at 2 mm/s and 340 000
counts per mm, and 5 µm at 1 mm/s and 3 million counts per mm. The
rounding is fitted, not configured, because the datasheet gives no
filter response; an average serves for other symmetric filters too (the
unit test tries several).

Only samples taken while the axis moved at speed count:

- The caller passes only samples read before the device began its stop
  (`read_before_stop`). A reading averages the force over the time before
  it is read; one read after the stop began mixes the travel at speed
  with the stop and the rest after it, and its force does not belong to
  the position at its tick.
- `fit_contact` starts the approach at the shallowest point before the
  deepest one, so a retract or an earlier move at the start of the window
  is skipped. From there it keeps only the points that lie further along than
  the previous kept one by more than a quarter of the median advance
  between samples. Samples at rest all sit at one position; counted as
  several pressed points, they would let a single pressed depth pass,
  with the knee anywhere between it and the last free point.

It refuses rather than return a doubtful number (`FitLimits::for_threshold`
defaults): a position or force that is not finite, no finite fit at any
knee, fewer than 4 points before the knee's rounding or 3 after its
start (the points on the rounding carry force), the deepest
point less than 1.5 median sample steps past the knee, a rise from the
knee to the deepest point below half the threshold, a residual RMS above
10 % of the rise, or a free-air baseline that changes by more than 25 %
of the rise over the approach (drift, a dragging cable, an early touch).

### Sample delay

A sample's position is the travel at its tick, the read tick minus the
sample delay. If the delay is wrong by `e`, every force is put at a
position `v e` off, at probe speed `v`, and the fitted contact moves by
the same amount: deeper if the true delay is longer. The delay of a
symmetric filter is half its length; the rounding it gives the knee does
not move the contact, because the fit follows it.

At one probe speed this error is a constant offset: the Z offset
calibration, made at that speed, absorbs it, and it cancels between the
points of a bed mesh. Changing the probe speed changes it. Probing at two
speeds measures it: `delay_error_from_two_speeds` gives `e`, and the
measured delay is the assumed one plus `e`.

### Homing and probing

`axis "z" { endstop load-cell="<name>" }` makes the load cell the Z
endstop for homing and for every probe descent (`probe-at`, Z tilt, the
bed mesh, the delay calibration). Each **approach**
(`Inner::lc_approach`):

1. The load cell refused if it did not configure at bring-up or the last
   recover (before anything moves).
2. The stream on (every reading) with the toolhead at rest; readings
   stamped from then on are collected until `tare-samples` of them are
   in (at most `tare-samples` + 15 periods and the batching slack). The
   tare is their mean, refused when one failed or they spread by more than
   `tare-spread`. It is refused too when it lies the threshold or more
   from the cell's last **free-air tare** (the tare of the last approach
   whose fit passed, kept per cell since the start): the nozzle may be
   resting on the bed. That refusal drops the kept tare, so a cell that
   really drifted that far is not locked out: the next approach runs as
   the first after the start. A client recognises this refusal, and the
   others that ask for Z to be raised, with `ApiError::nozzle_on_bed`
   (`kiseki-api`) or by the error's `data.nozzle_on_bed`, and should offer
   to lift Z rather than to try again.
3. `TriggerCondition::LoadCell` armed with the config's direction,
   threshold, limit and count, and the approach planned at `probe-speed`
   and `probe-accel` and run as a triggered move (the stop relayed through
   the host when the Z motors are on another device). An arm refused by
   the device (no fresh good reading within the limit of the tare) is an
   error before anything moves.
4. The readings still in flight collected (a batch slot and a period
   more), then those read before the device began its stop
   (`read_before_stop`; the stop is the earliest motor device's stop tick
   on the cell device's time line). Each is placed at the Z travel of its
   tick: the tick through the clock models to the motor device, into the
   lead Z motor's stream mirror (the same rule as the trigger position:
   the position after every motion tick at or before it, interpolated
   between motion ticks). The ticks stay on one non-wrapping time line
   however long the approach ran: the stream start's tick as extended
   from the clock model when it was queued (`MotorResult::start_tick_ext`,
   the same for the trigger position of every triggered move), the
   readings unwrapped in order (those at rest from the tare's start, those
   collected after the move from now: the client keeps only its last
   batches), the stops near now.
5. The points from 1 mm of travel before the trigger position
   (`FIT_WINDOW_MM`) to the stop, force signed by `direction`; with
   `either`, by the sign of the largest force in the window. `fit_contact`
   with `FitLimits::for_threshold`. A contact more than two readings of
   travel past the trigger is refused too, and so is one that lies closer
   to the start of the approach than the travel to reach the speed (at
   `probe-accel` within the Z limits) plus six readings at that
   speed: the fit's 4 in free air, and the 2 that the longest rounding
   takes before the contact (`Inner::lc_min_free_travel`).
6. The stream off on every exit.

Any refusal ends the approach as an error and gives no height: a tare
refused (failed, unsteady, or away from the free-air tare), the arm refused, no trigger within the travel ("did not
trigger"), a fit refused (with the reason in words), a contact past the
trigger, late steps on a motor device. The device itself stops the axis
on the trigger, at the force limit and on a failed, frozen or missing
reading; the last three and the force limit are device faults, which
fault the machine.

**Homing** (`home_load_cell_run`): at the `xy-position`, after a rise to
`position + retract` when Z is homed and lower; one approach over the
whole travel plus `2 x retract`; its contact is the reference (the
motors' positions at the contact replace those at the trigger in
`set_reference`). With a second approach (`second-approach`, default on)
a retract to `position + retract` and a second approach of `2 x retract`
with a fresh tare, whose contact is the reference. Then the retract to
`position + retract`. Both approaches run at `probe-speed`; the homing
`speed` moves the retracts. Each approach adds a line to the homing
report: how far past the fitted contact the trigger fired, how far past
the trigger the axis stopped, the largest force read before the stop, the
tare, the fit's free and pressed samples, stiffness and residual. A clock
model too poor to arm is retried three times, as for a switch descent. Before anything
has moved an error is a refusal, after it a homing error with Z
unhomed.

**Where an approach starts.** Each start must lie at least the least
free travel (`kiseki_config::load_cell::min_free_travel`) from the
expected contact, with a quarter to spare (`FREE_TRAVEL_SPARE`, for the
contact's scatter and the bed's height under the start). The loader
checks it with the config's limits for homing's second approach
(`retract`, when on), the probe descents (`probing { lift }` above the
homing `position`) and the samples after the first (`sample-retract`,
with `samples` above 1); `validate_load_cell_homing` checks `retract`
again before anything moves. At the SV06's 2 mm/s and 50 mm/s² that is
0.19 mm, 0.24 mm with the spare.

The refusal of a contact too near the start says which case it is: a
contact within two readings of the start is a nozzle that started on the
bed (lift Z); one further on met the bed while the axis accelerated (the
start too close: it names `retract`, `sample-retract` and `lift`, or a
bed higher there than expected).

**A nozzle already on the bed.** The device's `limit` counts from the
tare, which is taken where the nozzle stands, so with the nozzle resting
on the bed it bounds the force added, not the absolute force. Four things
cover it:

- The free travel before the contact. Started pressed, the force rises
  from the start of the approach and has no free air before it; the
  readings of the acceleration crowd near the start, and a chip whose
  filter lags the configured delay can make them look flat, with a knee
  further on. Asking for the acceleration and six readings at full speed
  before the contact refuses that unless the delay is wrong by six
  conversion periods (a delay error is a fraction of a period).
- The free-air tare above. Once one approach has passed since the start,
  a tare the threshold or more away from it is refused before anything
  moves, so the absolute force stays within the threshold plus `limit`
  of free air.

- **The move back.** An approach that triggered, or stopped by a fault,
  and gave no height (`Pressed`, `lc_back_off`) moves the Z motors back up
  before the error is reported (before homing unhomes the other axes): to
  the trigger position less `FIT_WINDOW_MM` when it triggered (the contact
  lies within that window before the trigger), to its start otherwise, at
  `probe-speed`. It is a move of known length, the reverse of the one just
  made, so a retry tares where the previous try began and presses no
  further. The error ends "Z moved back up X mm, off the bed".
- **The pressed marker.** When nothing can move (the approach faulted the
  machine, the force limit for one) or the move back fails, the cell keeps
  where its Z motors stopped and the position to move back to. The next
  approach is refused before its tare until the lead Z motor stands at or
  above that position, naming the distance (`FORCE_MOVE Z=<d>` with Z not
  homed). It is runtime state, cleared at a passed approach or a restart.

What is left: with the nozzle resting on the bed when the daemon starts,
the first approach runs, presses by the threshold above the resting
force plus the stop's travel (about 0.17 mm at 2 mm/s on the SV06), is
refused by the fit, and moves back to where it began; a retry presses no
deeper. The absolute force of that one press is the resting force plus
at most `limit`.

**Probe descents** run like a switch probe's (from `probing { lift }`,
`samples` per point, down to the homing `position` less the probing depth
and margin) with each height the logical Z at the fitted contact; the
load cell sits at the nozzle (offset 0 0).

A whole-travel first approach at 2 mm/s can take two minutes from the
top of the axis: the trigger compares against a tare taken at the start,
so a cell that drifts by the threshold in that time would stop early
(and the fit then refuses for too few free samples, or finds the
contact where the force rose). The client keeps the last 400 readings
(5 s at 80 SPS), more than the fit window needs.

An approach drains the cell's batches from the client and turns the
stream off at its end, so a `LOAD_CELL_READ` running at the same time
from another client loses its readings and reports fewer, or none. Do
not read the cell while homing or probing.

### Sample delay calibration

`LOAD_CELL_CALIBRATE_DELAY [SAMPLES=n]` (`Machine::load_cell_calibrate_delay`)
needs Z homing through the load cell and X, Y, Z homed. Refused before
anything moves when the saved data cannot be written or a speed fails
the config's speed check (`kiseki_config::load_cell::check_delay_s` with
the current delay). At the Z homing `xy-position`, from `probing { lift
}`: `n` (default 5, 3 to 50) touches at half `probe-speed` and `n` at
`probe-speed`, alternating so a slow drift acts on both alike, back to
`lift` after each. With the mean contact Z at each speed,
`delay_error_from_two_speeds` (travel toward the bed is -Z) gives the
error, and the new delay is the old one plus it. It is not saved when it
lies outside 0 to 1 s (the config's range) or when the speed check with
it would refuse `probe-speed` (the config would then not load). Saved as
`load-cell "<name>" { depends-on load-cell "<name>"; sample-delay <s> }`
in the config's saved data (`kiseki_config::load_cell::saved_block`), so
the next start loads it and the speed check uses it, and a block left by
a renamed or removed cell is skipped with a warning; and in force at
once: the cell's configuration is sent again with the new back-dating.
Z is then unhomed: its reference was fitted with the old delay, so
`probe-at` and the bed mesh would disagree with it by the speed times
the delay error until Z is homed again. A failure after motion lifts
back to `lift`. The rate is not in the guard: it is the board's, which
`depends-on` cannot name. When the loader's speed check refuses
`probe-speed` and the config or saved data sets `sample-delay`, the
error names that value and where it was written.

Before saving, the touches must repeat: the standard error of the delay
error, the two means' standard errors combined over the speed difference
(`delay_error_sd`), must be at most a quarter conversion period
(`CALIBRATE_DELAY_MAX_ERROR_PERIODS`; 3.1 ms at 80 SPS, which at 1 mm/s
between the speeds is a combined 3.1 µm on the means). Each µm of scatter
in a mean is a ms of delay per mm/s between the speeds, so `SAMPLES` is
at least 3 (`CALIBRATE_DELAY_MIN_SAMPLES`), giving a scatter to judge.
The reply shows the result with one standard error.

## Simulator

`kiseki_sim::SimLoadCell` (`SimConfig::load_cell`): `raw = offset + drift
x t + heat_offset + sign x stiffness x max(0, -gap)` plus uniform noise;
the gap comes from a function (`GapFn`: nozzle height above the bed,
negative when pressed). Conversions at the configured rate, each the
time-averaged penetration over the last `filter_periods` periods (a
model of the chip's unknown filter: its delay is half its length),
clamped to 24 bits; the first after a (re)configuration after the
settling time (50 ms at 80 SPS). Defaults: 80 SPS, one period, offset
-200 000, 340 000 counts per mm, sign +1, ±300 counts. With one period
the default host delay matches the model; a test sets four periods to
show the error of a wrong delay and its measurement at two speeds.
Like the reader, it reports `NoDataReady` each time the configuration's
ready timeout passes without a conversion (the first wait after a reset
three timeouts), so a chip slower than configured gives failed readings
between its good ones. Faults: `Missing` (no data-ready), `PulledDown`
(DOUT stuck low),
`Stuck`, `SaturatedHigh`, `SaturatedLow`, `Silent`. `max_penetration`
records the deepest press.

The simulated printer (`kiseki_machine::sim`) gives a device the chip
when the config has a `load-cell` on it, at the board's rate
(`SimOptions::load_cell_chip_rate_sps` for a chip at another rate,
`SimOptions::load_cell_spec` for the rest of the model), with the
nozzle's gap above the simulated bed as its gap; `SimPrinter::load_cells`
hands them out for fault injection. So `ks-printer --sim` with the SV06
ACE's config runs `LOAD_CELL_READ` end to end, and with
`configs/sim/sovol-sv06-ace-load-cell.kdl` (the same printer homing and
probing through the load cell) homing, probing, Z tilt and
`LOAD_CELL_CALIBRATE_DELAY`.
