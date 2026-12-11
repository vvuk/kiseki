# Resonance measurement for input shaping (accepted, slices 1a to 6 built; ksk-2xzs)

Status: **ACCEPTED; slices 1a (2.5), 1b (2.6), 2 (section 12), 3 (section 13), 4 (section 15), 5 (section 14) and 6 (section 16) built.** The user took the recommended option
(a) on all eight decisions of section 10 on 2026-12-06; those are DECIDED.
Fix round 1 (2026-12-06, after the design review) redesigned the R1 tower
mechanics and the R2 excitation; everything it added is PROPOSED. Every
other choice below is PROPOSED unless marked OPEN. Decision 9, new in fix
round 1, is DECIDED (a) by the user on 2026-12-06. Slice 2 (the
analysis library, section 12) is built; decision 10 is DECIDED (a), with the
±5 % tolerance PROPOSED. Slice 3 (the accelerometer wire, the fw-core
module, the host client, the simulated ADXL345 and the plant, section 13) is
built on the simulator. Slice 4 (the excitation generator, the measurement
run, the daemon methods and the CLI words, section 15) is built on the
simulator. Slice 5 (the STM32G0B1 firmware, section 14) is built and never
run on hardware. Slice 6 (the web section on `#/calibration`, section 16)
is built and tested against the simulator. Every slice is built: 1a to 4
and 6 on the simulator, 5 never run on hardware; the hardware tests
(hwtests 287, 288, 301 to 311) are outstanding. Slice 7 is built only if
decided later.
Labels used: **DECIDED** (user), **PROPOSED** (designer), **OPEN**
(unresolved).

Builds on [motion-shaping-proposal.md](motion-shaping-proposal.md) and
[host-architecture.md](host-architecture.md) "Input shaping and pressure
advance" (the shapers as built: `zv`, `mzv`, `zvd`, per axis X and Y,
`frequency` 5 to 500 Hz, `damping` 0 to 0.5), and on the precedents of the
eddy probe ([eddy-probe.md](eddy-probe.md): a bus sensor with a streamed
sample path) and the daemon calibration flows
([eddy-calibration-daemon-proposal.md](eddy-calibration-daemon-proposal.md),
`heater.calibrate`).

Clean-room: designed from our own docs and code, the STM32 datasheets, the
ADXL345 datasheet (Rev. 0; facts and pages in section 3.1) and textbook theory
(Singer and Seering 1990 for shapers; Welch 1967 and Bendat and Piersol,
*Random Data*, for spectral and frequency-response estimation). No other
firmware's tooling was consulted.

## 1. What it is and is not

**Is:** two ways to find each axis' resonance and turn it into an
`input-shaper` line:

| route | needs | gives | effort to build |
|---|---|---|---|
| **R1 ringing tower** (guided test print and a ruler formula) | filament, calipers; nothing new in firmware or on the wire | frequency per axis (about 2 to 5 %); type chosen by eye from a second tower; damping not measured (default 0.1) | a small host slice (macro-readable limits and shapers, the shaper restore at job end) and the macros with their doc (section 2.3) |
| **R2 accelerometer** (excitation sweep, sensor stream, spectrum analysis) | an accelerometer on the toolhead (and on the bed of a bed-slinger for Y) | frequency and damping of every mode per axis, a scored suggestion for every shaper type, a plot | firmware SPI and a chip driver, wire types, a dedicated excitation generator, analysis, daemon method, web section |

**Build both, R1 first** (DECIDED, decision 1). R1 is small, needs no
sensor and works on the Ender 3 today (which carries no accelerometer).
R2 is the real tool; the Trident's EBB36 has one on board. R1 stays useful
afterwards as the independent check of R2 on a print.

**Is not:** automatic tuning applied without the user (the result is
config text, DECIDED decision 6); a vibration monitor during prints;
input shaping on Z or E; belt-tension analysis; a maximum-acceleration
recommendation (OPEN, section 9); support for accelerometer chips other
than the ADXL345 in the first build (`kind=` keeps room for them);
compensation of the corner rounding a shaper causes (unchanged from
ksk-flk6).

## 2. Route R1: ringing tower and ruler formula

### 2.1 Which wall shows which axis, and where to measure

The ripple seen on a wall is the toolhead's displacement **perpendicular**
to that wall. At a corner from a wall along Y into a wall along X, the Y
axis decelerates to the corner speed and stops; its mode rings, and the
ringing is drawn into the wall along X. So:

* **the wall parallel to X shows Y's frequency; the wall parallel to Y
  shows X's.** (X ringing on the X-parallel wall is along the wall: it
  only modulates the line's density, which is not readable.)
* After the corner the toolhead accelerates over `d_acc = (V² - v_j²) /
  (2 A)`; ripples there are spaced by a changing speed, so `f = V N / D`
  would come out low. **Counting starts at the first crest past `d_acc`**
  from the corner (the tower prints a small notch on the wall at that
  distance) and ends before the deceleration zone of the next corner.
* Ringing decays by `e^{-2πζ}` per cycle (0.53 at ζ 0.1), so the readable
  crests are the first few past the notch; higher acceleration moves the
  notch towards the corner and makes the ringing larger (amplitude about
  the velocity step over `2π f`).

What the tower needs from the planner (PROPOSED):

| quantity | value | where it comes from |
|---|---|---|
| acceleration `A` | `min(ACCEL, printer.motion.accel)`; a warning when below 2000 mm/s² (little ringing) | `SET_VELOCITY_LIMIT ACCEL=` in the macro; capped at the config's kinematics `max-accel` by `Machine::set_toolhead_limits` (`crates/kiseki-machine/src/machine.rs:2436-2440`) |
| corner speed `v_j` | `square-corner-velocity × sqrt(A / max-accel)` at a 90° corner | `lookahead::junction_speed` (`lookahead.rs:221-230`: `v = sqrt(acc r)`, `r` from the deviation the config's `square-corner-velocity` gives at its `max-accel`) |
| band speed `V_i` | evenly from `V_MIN` to `V_MAX` over `BANDS`; refused at the start when `V_MAX` exceeds `printer.motion.velocity` | macro parameters |
| side `S` | at least `V_MAX² / A + 20 mm` (acceleration and deceleration zones plus a 15 mm measuring stretch and margin); refused when the given `SIZE` is smaller | macro arithmetic |

Example, Ender 3 at its config limits (`max-velocity` 50, `max-accel`
500): bands 30/40/50 mm/s, `d_acc` up to 2.5 mm, `S` ≥ 25 mm (default
40). At 40 Hz and 50 mm/s the ripple spacing is 1.25 mm: count 10 crests
over 12.5 mm. The ringing at 500 mm/s² is small (OPEN, section 2.4).

### 2.2 What the user does

1. `print --run RINGING_TOWER` (only as a job: the macro refuses outside
   one, `printer.job.state`, so the job's restore of section 2.3 always
   applies). A single-wall square tower, no shaper, one speed `V_i` per
   band. After the first wall of each band the macro reads
   `printer.motion.last_move.cruise` (the cruise speed the planner gave that
   move, after every per-move cap: velocity, extruder and segment-rate
   limits) and **aborts** with "band 2: the planner allows only 47.3 mm/s
   on this wall; lower V_MAX" when it is below `V_i` by more than 0.5 %.
   So every printed band ran at exactly its `V_i`. The macro ECHOes the
   band table (Z range, `V_i`, notch distance).
2. On each wall, from the notch, the user measures the length `D`
   covering `N` whole ripples (crest to crest).
3. `RINGING_RESULT AXIS=Y BAND=2 N=5 D=12.5 V_MIN=.. V_MAX=.. BANDS=..`
   (the same three as the tower, required; the tower prints the line)
   computes `V_i` from
   the band index with the tower's own formula, never from a typed speed,
   and echoes **`f = V_i N / D`** and the `input-shaper` line. `AXIS=Y`
   means "measured on the wall parallel to X"; the doc and the echo say so.
   Example: 50 mm/s, 10 ripples over 12.5 mm: 40 Hz; a 0.2 mm error on a
   10 to 15 mm span is 1.3 to 2 %. Several bands must agree (they ran at
   different, known speeds): a consistency check that a wrong speed can
   no longer defeat.
4. Optional refinement: `print --run SHAPER_TOWER FREQ_X=40 FREQ_Y=35`
   prints the tower with shaping on, the shaper frequency stepping from 0.7
   to 1.3 times the given value over 7 bands (one `SET_INPUT_SHAPER` per
   band; it waits for queued motion, so the toolhead stops once per band
   boundary, harmless on a test print), first `mzv`, optionally `zv` and
   `zvd`. The user picks the cleanest band per wall.

The ripple seen is the damped frequency `f_d = f_n √(1-ζ²)`, 0.5 % below
`f_n` at ζ 0.1, inside the ruler's error. Damping would need the decay
ratio of successive ripple heights, which a ruler cannot read; R1 leaves
`damping` at its default 0.1.

### 2.3 What it needs (new Rust, slice 1a)

The first design said "no new Rust"; that was wrong (review F1). A macro
can read only the axis limits and two extruder values from the config
(`docs/user/09-macros.md`, "Printer state"), nothing of the limits in
force, the planned speeds or the shapers; and nothing resets a shaper a
job changed (the job resets only the toolhead limits:
`crates/kiseki-gcode/src/job.rs:551,595`, `Machine::reset_toolhead_limits`).

| piece | what | crates |
|---|---|---|
| macro names (read-only) | `printer.motion.velocity` `.accel` `.square_corner_velocity` (limits in force); `printer.config.kinematics.max_velocity` `.max_accel` `.square_corner_velocity`; `printer.motion.last_move.cruise` (the cruise speed limit of the last queued move, `Machine::last_queued_limits().0`; as built: `last_queued_move`, 2.5); `printer.shaper.x` `.y` `.type` `.frequency` `.damping` (`type` `none` when off) | `kiseki-gcode` (macro state), `kiseki-machine` (two public accessors), `docs/user/09-macros.md` |
| shaper restore at job end (decision 9, DECIDED (a)) | the job records the shapers in force at its start and restores them when it ends, on every path: done, cancel, abort, fault | `kiseki-gcode` `job.rs`, `kiseki-machine` |
| `Machine::restore_shaping(saved)` | sets the shaping settings directly under the machine and queue locks when the queue is idle and empty (always true after a cancel, a halt or a fault, and after a finished job's drain), in any machine state, Faulted included; otherwise waits for rest like `set_input_shaper`. It does not go through `begin_drain`, which refuses a Faulted machine and returns a stop left from an abort (`machine.rs:2278-2287`) | `kiseki-machine` |
| tests | a cancelled, an aborted and a faulted `SHAPER_TOWER` job leave the shapers that were in force before it; a band capped by the planner aborts with the message; `RINGING_RESULT` echoes the line for a known band | `kiseki-gcode` tests, sim |

About 350 lines; **landed first as its own slice (1a)**, because it
changes what users see (a shaper set inside a job no longer outlives the
job) and the macros depend on it.

### 2.4 Acceleration of the tower

User decision 3 covers the **accelerometer sweep only**. The tower runs
through the ordinary planner and cannot exceed the config's kinematics
`max-accel` (`SET_VELOCITY_LIMIT` is capped by the code,
`machine.rs:2436-2440`). On the Ender 3 configs (500 mm/s²) the ringing is
small. Whether the tower may ever exceed `max-accel` stays **OPEN**; this
proposal does not change it. The user doc says to raise `max-accel` in the
config for the test when the macro warns.

### 2.5 As built: slice 1a (ksk-w4zz, simulator only)

* **Restore** (decision 9): `Job::run` records `Machine::shapers()` (X and
  Y) at its start and calls `Machine::restore_shaping` at its one end
  point, which every end passes: done (after the drain), cancel
  (`stop_motion`), a G-code error (`stop_motion` when Ready), an abort or
  emergency stop and a fault (queue dropped), a panic, and a job that
  fails before its first line (nothing changed). `restore_shaping`
  replaces the X and Y shapers under both locks when nothing is queued or
  running, in any state, Faulted included, without moving, changing
  state or taking a stop left from an abort; with motion queued it
  flushes and waits (100 ms looks) until a drain, a stop or a fault
  empties the queue. Pressure advance and the toolhead-limit reset are
  unchanged. Details: [host-architecture.md](host-architecture.md),
  "Input shaping and pressure advance".
* **Macro names** ([user/09-macros.md](user/09-macros.md), "Printer
  state"): `printer.motion.velocity` `.accel` `.square_corner_velocity`
  (`Machine::toolhead_limits`); `printer.config.kinematics.max_velocity`
  `.max_accel` `.square_corner_velocity` (constants from the config);
  `printer.shaper.<x|y>.type` (`none` when off) `.frequency` `.damping`
  (an error when off); `printer.motion.last_move.cruise`
  (`Machine::last_queued_move`): the cruise speed limit of the last move
  queued, the feed after every per-move cap (toolhead, axis, shaping,
  extruder, pressure advance, step and segment rate). Lookahead never
  raises it; a move too short to reach it peaks lower and this does not
  show that (the tower's walls are long enough by 2.1's side rule). It is
  an error before any move, after a fault, homing or a single move (the
  queue's tail is forgotten), and inside a job until the job has queued
  a move of its own, so no value of an earlier job or the console is
  read.
* The names are resolved in `kiseki-config` (the macro compiler, as every
  `printer.` name) and read in `kiseki-gcode`.
* Tests: `crates/kiseki-gcode/tests/integration/job_shaper_restore.rs` (done, no-op,
  cancel, abort, emergency stop, fault, failed start; the names; cruise
  scoped to the job), `crates/kiseki-machine/tests/integration/shaping.rs`
  (`restore_shaping_*`: Faulted and idle, motion queued, a fault ending
  the wait).

### 2.6 As built: slice 1b (ksk-di85, simulator only, never printed)

* **Where:** `RINGING_TOWER`, `RINGING_RESULT`, `SHAPER_TOWER` and three
  hidden helpers (`RESONANCE_TOWER_BASE`, `_LAYER`, `_END`) as one block
  of the same text at the end of `configs/printers/ender3-skr-mini-eddy.kdl`
  and `trident-manta-ebb36.kdl` (a test keeps the two equal). Not in an
  included file: many tests copy the Trident config's text to a
  temporary directory, where an `include` beside it does not resolve. No
  Rust changed; user doc [user/09-macros.md](user/09-macros.md) "Ringing
  tower", with the numbers for both printers.
* **Geometry as 2.1**, counter-clockwise from the front-left corner, Z
  raised at that corner; side refused below `V_MAX²/A + 20`; band speeds
  `round(V_MIN + (V_MAX − V_MIN)(i − 1)/(BANDS − 1), 2)`, the same text in
  the tower and in `RINGING_RESULT` (tested). The tower has defaults 30/50/5;
  `RINGING_RESULT` has **none**: `V_MIN`, `V_MAX` and `BANDS` are required
  (a result typed without them for a tower at other values would be wrong
  by a factor, silently). The tower prints the exact `RINGING_RESULT`
  line for its values (placeholders for axis, band, ripples and length)
  right after its band table and as its last line; the doc says to copy it.
* **Notch** (deviation): a 1 mm gap in each wall on the first 2 layers of
  each band only, at `V²/(2A)` from the wall's starting corner, that is
  with `v_j` taken as 0 (the front wall's corner is a full stop for the Z
  lift; the planned junction speeds are 5.00 mm/s at the other corners and
  2.24 (Ender 3) or 1.71 (Trident) at the front one, so the notch lies at
  most `v_j²/2A` (0.03 mm on the Ender, 0.004 mm on the Trident) after the
  true end of the acceleration, always on the safe side). The other
  layers of a band are unbroken walls to measure on.
* **Speed check** (deviation): after **every** wall, two-sided:
  `|cruise − V_i| ≤ 0.5 % V_i`, else `ABORT`. The tower sets `M220 S100`
  at its start; `printer.motion.last_move.cruise` includes the factor, so a
  console `M220` during the tower aborts it at the next wall (one wall at
  the other speed is printed). No macro name for the factor was added.
* **Acceleration** as 2.4: `SET_VELOCITY_LIMIT ACCEL=` (default 3000,
  capped), `A` read back from `printer.motion.accel`; below 2000 mm/s²
  the tower prints with a warning saying what to raise (Ender 3 as
  committed: 500).
* **A real print:** heats bed and hotend itself (`BED` 60, `HOTEND` 200,
  `BED=0` leaves the bed alone), needs X/Y/Z homed (refused, not homed by
  the macro), prime line, `BRIM` 5 loops, first layer at `FIRST_FEED`,
  part fan from layer 2, retraction for the two travels, end: retract,
  lift 10 mm, park rear-left, heaters and fan off.
* **The bed** (finding of the review): no config names the printable bed
  to a macro (`printer.config.axes` has the travel only; the Ender 3 has no
  `bed-mesh`, the Trident's is the probe's area), so both towers take the
  bed as 0 to the axis maximum on X and Y. Brim, prime line (5 mm in
  front), 5 mm of margin and the end park (X 5, Y max − 5) must lie on it;
  otherwise the tower is refused, naming `X=` and `Y=`. The Trident's Y
  travel starts at −65 over the tool docks, so `Y=-20` is refused. A
  bed smaller than that is not known to the macro; a config name for the
  printable area would replace the 0 (open choice).
* **Where to measure:** Y on the **back** wall: before the front wall a Z
  move (0.09 s on the Ender 3, 0.05 s on the Trident) lets the ringing
  decay, about a factor of 10 at 40 Hz and damping 0.1. X on either side
  wall. How many ripples remain readable past the notch is for the
  hwtests (the doc says to count the whole ripples one can see, even 2 or
  3).
* **`HOTEND` at least 180:** `M109` returns within 2 °C of the target, and
  the cold-extrusion guard wants the reading at `min-extrude-temp` (170 in
  both configs) or more, so 170 may fail on hardware too; the macro
  assumes 170 (stated on the parameter and in the user doc) because no
  `printer.config` name gives `min-extrude-temp`.
* **Job-only:** refused outside a job (`printer.job.state`).
* **`RINGING_RESULT`** prints the frequency (`V_i N / D`, 0.1 Hz), the
  child line for inside `axis "x"`/`"y"` (not a whole `axis` node, which
  would be a second node of that name) and a `SET_INPUT_SHAPER` line;
  refuses a missing or non-whole band, a non-whole `N`, `D` out of range,
  a result outside 5 to 500 Hz.
* **`SHAPER_TOWER`:** one `TYPE` per tower (default `mzv`; `zv`/`zvd` by
  running again), factors `FROM` 0.7 to `TO` 1.3 over `BANDS` 7, one
  `SPEED`; table first.
* **Tests:** `crates/kiseki-gcode/tests/integration/resonance_towers.rs` (both
  printers, on the planned moves of the queue's capture hook): among them
  the required layout of `RINGING_RESULT`, the echoed line run for a known
  spacing, towers refused off the bed and every move on the bed at the four
  extreme positions, and whole default towers with the constant-speed
  window (every wall at its band's speed over `(V²/2A, SIZE − V²/2A)`).
  The three whole-tower tests take 8 to 35 s and are on the slow list.

## 3. Route R2: accelerometer measurement

### 3.1 Hardware

| printer | accelerometer | bus | firmware support today |
|---|---|---|---|
| Trident (EBB36 CAN V1.2 toolhead) | ADXL345 on board: `accelerometer "ADXL345" kind="adxl345" spi-bus="SPI2" cs="PB12"` (`configs/boards/btt-ebb36-v1.2.board.kdl:57-58,117`; SPI2 = PB10 SCK AF5, PB2 MISO AF1, PB11 MOSI AF0, checked against DS13560 Rev 6 Table 15 p. 58 in slice 5) | SPI on the G0B1 | **built, never run** (slice 5, section 14): `spi-bus "SPI2"` |
| Trident (Manta M8P V2.0) | none on board; header P6 "SPI" (SPI3 PC10/PC11/PC12, CS PA15) meant for an external ADXL345 | SPI on the H723 | none |
| Ender 3 (SKR Mini E3 V3.0, Eddy USB) | **none** (DECIDED, decision 2: the Ender uses R1 for now). Later options: a breakout on the SKR's `SPI1` header (shares SCK/MISO/MOSI with the SD socket; its own CS on PD9), or a USB accelerometer board with its own RP2040 | SPI on the G0B1, or a new board + RP2040 SPI | none |
| Octopus H723 | none; "SPI" header on SPI3 | SPI on the H723 | none |

On a bed-slinger Y moves the bed: Y must be measured with the sensor on
the bed, X with it on the toolhead. The config may name several
accelerometers; the measurement names the one to use per axis.

**ADXL345 facts used**, verified against the Analog Devices datasheet
**Rev. 0** (2009; `~/proj/kiseki-docs/adxl345_datasheet_rev0.pdf`, never
committed) during slice 3. Rev. 0 is the first revision; the current one
could not be fetched, so **slice 5 checks every value against the current
revision before building the chip driver**. DEVID register 0x00 reads 0xE5
(Table 16 p. 14, p. 15); BW_RATE 0x2C, rate codes 0b1101/0b1110/0b1111 =
800/1600/3200 Hz output data rate, bandwidth half the rate (Table 6 p. 6,
Table 1 note 3 p. 3); POWER_CTL 0x2D, Measure bit 3 (p. 16); DATA_FORMAT 0x31
(FULL_RES bit 3, range bits 1:0; full resolution keeps 3.9 mg/LSB typical,
3.5 to 4.3, at 10/11/12/13 bit for ±2/4/8/16 g: Table 1 p. 3, p. 17, p. 21);
DATAX0..DATAZ1 0x32..0x37 (two's complement, low byte first, p. 18); FIFO_CTL
0x38 (stream mode 0b10 in bits 7:6, Table 19 p. 18), FIFO_STATUS 0x39 (entries
in bits 5:0, p. 18); a 32-entry FIFO, stream mode keeping the newest 32, one
more entry in the output filter (p. 12, p. 18); one six-byte multiple-byte
data read pops one entry, with at least 5 µs before the next FIFO or
FIFO_STATUS read (p. 13); overflow is the INT_SOURCE 0x30 Overrun bit, set in
stream mode "when FIFO is filled" and cleared by reading the data (p. 12,
p. 17); 4-wire SPI up to 5 MHz, CPOL = 1, CPHA = 1 (p. 8), first byte bit 7
R/W, bit 6 multi-byte (p. 8, Figures 5 and 6 p. 9; the text does not spell
out that 1 means read). Not in Rev. 0: the output data rate's
tolerance and the noise above 100 Hz (Table 1 gives < 1 LSB rms at 100 Hz
only); what the chip outputs beyond full scale. The output data rate comes
from the chip's own oscillator: the host never trusts the nominal rate
(3.4). The values live in one place, `kiseki_proto::adxl345`.

### 3.2 Structure and data flow

```
web #/calibration "Resonance"      kiseki-cli resonance ...
            \                         /
          daemon: resonance.measure (queued, long) -> result + config_text
                         |
  kiseki-machine: Machine::resonance_measure(axis, accel, opts)
    1 checks: homed, idle, the schedule's pre-flight (3.5)
    2 accelerometer: configure, start stream (kiseki-host client)
    3 excitation: kiseki-machine::excite emits the sweep's segments
      straight into the print-time queue's device generators
      (lookahead and shaping are not involved)
    4 samples: device ticks -> print time (clock model), orientation fit
    5 analysis (pure, kiseki-machine::resonance): H(f), modes, scores
    6 stop stream, release the queue, report
                         |
  wire: kiseki/accel/cfg, kiseki/accel/stream, topic kiseki/accel/batch
                         |
  fw-core accel module (job hand-off, batch, drop count)
                         |
  board code: SPI driver + ADXL345 task (kiseki-fw-support, generic over
  embedded_hal_async::spi::SpiDevice)
```

### 3.3 Device and firmware

**fw-core** (`kiseki-fw-core`, new module `accel`, modelled on
`eddy_probe`): `kiseki/accel/cfg` queues a configuration job (rate, range)
that board code takes, runs on the bus outside the device lock and
finishes (reply `AccelChipId { devid }` or `AccelError::{NoChip, WrongChip,
Bus, Busy}`); `kiseki/accel/stream { accel, on }` turns the stream on or
off (boots off; off again on halt, fault clear, host-session end and host
loss; as built it also carries a duration and has more stop rules: section
13). Board code pushes raw FIFO entries with the device tick of the read
and the FIFO entries left after it; fw-core packs them into batches
flushed from the housekeeping rotation, drops and counts what does not
fit. No fault code: the accelerometer has no safety role; a bus error
arrives in the batch and the host ends the measurement (section 4).

**Firmware task** (`kiseki-fw-support`, feature `accel-task` (`adxl345-task` before ksk-bthe, section 17),
host-tested against a mock SPI device on embassy-time's mock driver, as
`ldc1612_task`): configure (DEVID, BW_RATE, DATA_FORMAT, FIFO stream mode,
Measure), then every poll period (5 ms at 1600 Hz: about 8 entries, a
quarter of the FIFO, so a poll may be 15 ms late before the FIFO
overflows) read FIFO_STATUS and every entry (one 7-byte transaction per
entry). The FIFO's overflow flag is reported in `dropped`. The INT pins
are not used.

**Bus work per chip (PROPOSED: slice 5 builds the G0B1 only):**

| chip | needed | notes |
|---|---|---|
| STM32G0B1 (EBB36; SKR later) | embassy-stm32 async SPI with DMA, CS as a GPIO; `SpiDevice` wrapper | DMA1 CH1/CH2 are the eddy probe's I2C (`i2c_bus.rs:31-44`), CH3 the neopixel (`neopixel.rs:73`); SPI takes CH4/CH5 (checked free in slice 5, section 14). SPI2 alternate functions PB10 AF5, PB2 AF1, PB11 AF0: DS13560 Rev 6 Table 15 p. 58 (verified in slice 5) |
| STM32H723 (Manta, Octopus) | the same task over the H7 SPI peripheral | **left out of slice 5**: no sensor is fitted to any H7 board, so the code would ship unverified on hardware; added with a hwtest when one is fitted to P6 |
| RP2040 | embassy-rp SPI | only if a USB accelerometer board is chosen later (decision 2) |

**Build option** (DECIDED, decision 5): `accelerometer "<board"
resource>` (or `spi-bus`/`cs` pins), derived by `cargo build-fw` from the
config's `accelerometer` node on that device, in the build hash like the
eddy probe bus. Images without it compile the module and endpoints out
(answer unknown key), as ksk-npum does for the eddy probe. *Superseded
2026-12-08 (user decision, ksk-kery): the option names the board resource
only, and the bus is the declared SPI bus, `spi-bus`; see "As
built: declared bus" in section 14.*

### 3.4 Wire

New endpoints and topic (keys hand-assigned by the builder, checked free
against `kiseki-proto`; PROPOSED names):

| message | kind | body |
|---|---|---|
| `kiseki/accel/cfg` | request -> `Result<AccelChipId, AccelError>` | `AccelConfig { accel, kind, rate_code, range_code }` |
| `kiseki/accel/stream` | request -> `Result<(), AccelError>` | `AccelStream { accel, on }` (as built: `+ seconds`, section 13) |
| `kiseki/accel/batch` | topic device -> host | `AccelBatch { accel: u8, first: u16, dropped: u8, left: u8, status: AccelStatus, tick: u32, count: u8, data: [u8; 48] }` |

* `data`: 8 samples of X, Y, Z as little-endian i16, raw as the chip gives
  them. Raw bytes, not `[[i16; 3]; 8]`: postcard writes an `i16` as a
  zigzag varint of up to 3 bytes (72 B of data in the worst case).
* `first`: wrapping index of the batch's first sample since the stream
  started, so the host sees every gap.
* `tick` and `left` (review F18): `tick` is the device tick at which the
  read of the batch's last sample started; `left` is the number of FIFO
  entries still in the FIFO after that read (0 to 32). A poll drains about
  8 entries and a batch holds 8, so the batch's last sample is often not
  the newest in the FIFO; with `left` the host knows which sample index
  was newest at that read, and fits only on reads that emptied the FIFO
  (`left == 0`), whose lag from sample to read is under one sample period
  plus the read time.
* `status`: a field-less enum (`Ok`, `Bus`, `Overflow`, `NotConfigured`),
  one byte.
* Worst encoding: 3 B header + 1 + 3 (`first`) + 1 + 1 + 1 + 5 (`tick`) +
  1 + 48 = **64 B**, exactly `MIN_LINK_MESSAGE`; about 62 B typical. The
  builder confirms it with a `max_messages_fit` case and drops to 7
  samples per batch (42 B of data) if any field grows.
* Batches are retried like probe batches (not dropped while the outbox
  keeps its reply reserve). A topic has no reply (`docs/protocol.md`,
  "Addressable LED chains": "A topic has no reply and nothing counts it"),
  so no acknowledgement frames go back on the bus (review F17, rejected
  in part: the per-segment CAN model's ack frame is the enqueue reply of a
  host request, `queue.rs:49-51`).

**Timestamps.** The host fits `tick = t0 + k T` over the run (least
squares on the `left == 0` reads, the residual cut one-sided against late
polls) and converts ticks to print time with that device's clock model
(`kiseki-host`). That gives the real sample period, so a sensor 1 % off
its nominal rate does not shift the frequency 1 %. An offset between
sensor time and motion time only rotates the phase of `H(f)`; the analysis
uses its magnitude and coherence, which an offset constant over one Welch
segment does not change. Sizes of that offset (review F17, corrected): the
clock models' uncertainty figure ran 0.65 to 1.1 ms on the Trident, the
measured actual error of the EBB36 model median 92 µs, max 176 µs, round
trips up to 2.2 ms (bean ksk-23tv, 2026-12-06); the model's re-fits make
the offset wander by much less than that over a 1.28 s segment.

**Comparison with the eddy probe.** The eddy stream is 4 samples per
batch, at most one batch per 15 ms (266 samples/s, about 3.5 kB/s). An
accelerometer needs over a thousand samples per second for a minute at a
time, so it gets its own topic with 8 samples per batch and a rate bound
of one batch per 2.5 ms (the 3200 Hz case).

| rate | batches/s | bytes/s (62 B per batch) | CAN frames/s (10 per batch: a START frame carries 5 bytes, each further frame 7) | share of 1 Mbit/s CAN (125 bit per frame, `queue.rs:48`) | USB full speed |
|---|---|---|---|---|---|
| 800 Hz | 100 | 6.2 kB | 1000 | 13 % | < 1 % |
| 1600 Hz (DECIDED default, decision 4) | 200 | 12.4 kB | 2000 | 25 % | 1 % |
| 3200 Hz | 400 | 24.8 kB | 4000 | 50 % | 2 % |

On the Trident the EBB36 carries only the extruder; during a measurement
the X/Y motors stream on the Manta (USB), so the CAN bus carries the
accelerometer and keepalives only. The pre-flight (3.5) adds the stream to
the link model when an X/Y motor shares the sensor's CAN bus.

**`SCHEMA_HASH` changes** (new endpoints, topic, types and error enum):
every image needs one reflash, as for any wire change. `PROTOCOL_VERSION`
is not bumped.

### 3.5 Excitation (fix round 1: a dedicated generator, PROPOSED)

**Why not ordinary moves** (review F3, confirmed against the code). The
first design used back-and-forth moves through the planner. Every motor
the planner turns is budgeted `CORNER_SEGMENTS` = 5 segments per move
(`queue.rs:70`), and a device's segment rate is capped at
`QUEUE_FILL × depth / min_queue_time` = 0.6 × 64 / 0.1 s = **384
segments/s** (`queue.rs:62`, `QueueOptions::min_queue_time` 100 ms
`queue.rs:311`, `QUEUE_DEPTH` 64 `fw/kiseki-fw-stm32/src/motion.rs:92`).
So the planner slows short reversing moves (`Inner::link_limit`,
`machine.rs:4077`); the reviewer's experiment saturates near 37 Hz. Every
board that drives X/Y (SKR G0B1, Manta and Octopus H723; the EBB36 drives
E) runs the STM32 image with depth 64, as does the simulator's default;
the RP2040 image has depth 2 and drives no motor. **384 segments/s per
motor is the binding figure.** The standing decision that the planner
slows down rather than underruns (`docs/decisions.md`, Motion) is kept:
the generator below stays inside it by construction and needs no
exemption.

**Waveform: a chirped triangle wave of acceleration, one cubic per half
period.** The commanded acceleration of the measured axis is piecewise
linear with knots at the half-period boundaries `t_k`, alternating in
sign: `a(t_k) = (-1)^k M_k`, linear in between. Within half period `k`
(length `τ_k = 1 / (2 f_k)`) the acceleration is linear, so the position
is **exactly one cubic**; a half period longer than 20 ms is split into
pieces of at most 20 ms (the same cubic restricted to sub-intervals: the
waveform is unchanged). For a steady part (`M` constant):

* velocity is 0 at every knot and peaks at `M τ / 4 = M / (8 f)`;
* each half period moves the axis by `M τ² / 6`, alternately forward and
  back: **peak-to-peak travel `M / (24 f²)`**;
* the fundamental of the acceleration is `8 / π² ≈ 0.81` of `M`, with
  harmonics at 3f (1/9) and 5f (1/25) of it (a cleaner spectrum than the
  first design's square wave). (Numbers checked numerically: velocity
  coefficient 0.1250, travel 1/24 = 0.04167, fundamental 0.8106.)

The frequency `f_k` follows a linear chirp from `f_min` to `f_max` at
2 Hz/s (5 to 130 Hz: 62.5 s per axis); `M_k = a(f_k)` (law below). Over
the first and the last 3 periods `M` ramps from and to 0. When `M` changes
between knots, the velocity at the knots changes by
`±(M_k - M_{k+1}) τ_k / 2`, with alternating sign, and the position offset
likewise: the alternating terms telescope, so the drift stays within
about one lobe instead of accumulating (the generator computes the exact
positions of every knot anyway and checks them, below).
The end is closed to rest with the existing rest-closing step of the
segment generator (`MotorGen::close_at_rest`), then the axis returns to
its start with an ordinary `move_to`.

**Segment rate and queued time.**

| f | `a(f)` (a_cap 6000) | travel p-p | peak speed | segments/s per motor |
|---|---|---|---|---|
| 5 Hz | 1000 mm/s² | 1.67 mm | 25 mm/s | 50 (20 ms pieces) |
| 10 Hz | 1000 | 0.42 mm | 12.5 mm/s | 50 |
| 40 Hz | 3000 | 0.078 mm | 9.4 mm/s | 80 |
| 100 Hz | 6000 | 0.025 mm | 7.5 mm/s | 200 |
| 130 Hz | 6000 | 0.015 mm | 5.8 mm/s | **260** |
| 150 Hz (upper bound of `f_max`) | 6000 | 0.011 mm | 5.0 mm/s | 300 |

Every motor the axis moves (on CoreXY both belts for X or Y) gets the same
piece boundaries, so the rate per motor is `max(2 f, 50)`. At the top of
the default sweep that is **260 segments/s against the 384 the queue can
carry**; with the host keeping 0.6 × 64 = 38.4 segments queued, that is
38.4 / 260 = **148 ms queued** (≥ the 100 ms guarantee); at the 150 Hz
bound, 128 ms. The guarantee would fail only above 192 Hz, which
`f_max ≤ 150 Hz` excludes. The pre-flight also checks the link model of
`Inner::link_limit` (`model::CAN_*`, `USB_USABLE_BYTES_PER_S`) for every
device the axis' motors are on, plus the accelerometer stream where it
shares a CAN bus.

**Where it sits.** `kiseki-machine::excite` is a second source of
committed motion for the print-time queue, beside the lookahead window:

* it runs only with the machine Ready, homed and the queue idle and empty,
  and holds the queue for itself (`queue_move` and other queue users are
  refused with "resonance measurement running");
* **it bypasses lookahead and the shaping stage**: the shapers in force
  are neither applied nor changed (the measured motion is unshaped by
  construction; nothing is saved or restored);
* its cubic pieces go to the existing per-motor generators (`MotorGen`),
  through a new `MotorGen::add_cubic` with merging and the cubic fit
  off (each piece becomes one segment, or several where the wire's
  per-segment limits need a split); the generator commits at most the
  queue's commit horizon (250 ms) ahead, as the window does;
* streaming, credit, the queued-time accounting, the bit-exact mirror and
  its position checks, halt and the queue stop are the existing ones.

This is new motion code (the first design's "no new motion code" claim is
withdrawn): about 400 lines in `kiseki-machine` (`excite.rs`,
`MotorGen::add_cubic`, the queue's exclusive source), in slice 4.

**Bit-exactness and the analysis input.** `MotorGen` turns each cubic
into integer segment coefficients with its existing anchoring; the device
evaluators and the host mirror run the same integers. The analysis input
`u(t)` is the analytic triangle wave above, mapped through the kinematics.
Its distance from what the devices run is the coefficient rounding:
below 2·10⁻⁴ µstep for pieces up to 2^12 motion ticks and below
8.3·10⁻⁴ µstep up to 2^16 (`kiseki-motion-eval` format table; a 20 ms
piece is 400 ticks at 20 kHz). The motor itself moves in whole microsteps:
that quantisation (±½ µstep) is the physical command's error, treated as
output disturbance by H1; the minimum-amplitude rule below keeps the
lobes at least one microstep.

**Acceleration law** (review F8, fixed):
`a(f) = min(max(k f, a_lo), a_cap)` with `a_lo = min(1000 mm/s², a_cap)`,
`k = 75 mm/s² per Hz` (PROPOSED), `a_cap` = the config's
`resonance-test max-accel`. Defined for every `a_cap > 0` (no `clamp`
with min above max).

**Bounds and what enforces them.** The run's own pre-flight computes the
whole schedule (a finite list of knots) before any motion and refuses with
a message naming the frequency at which a bound is first reached. Every
bound is the generator's own, enforced there; `MotorGen`'s wire checks
stay as a defence (a refusal there ends the run through the queue stop).

| bound | value |
|---|---|
| acceleration | `|a(t)| ≤ M_k ≤ a_cap` by construction (linear interpolation never exceeds the knots); `a_cap` = `resonance-test max-accel`, which **replaces the kinematics `max-accel` for this generator only** (DECIDED, decision 3); the default is the kinematics `max-accel`. A stepper's own `max-accel` still applies to that motor (`|c_m| a_cap`) |
| velocity | peak `≤ M / (8 f) + knot drift`; checked against `max-velocity` and every motor's step rate (less 5 %, as the planner) |
| travel | exact positions of all knots within the axis limits from the start point (the centre of the axis by default) |
| segment rate | `max(2 f, 50)` per motor `≤` the device's `0.6 × depth / 0.1 s` and the link model |
| minimum amplitude | the lobe `a(f) / (24 f²)` at least one microstep of the coarsest motor the axis moves, at every `f` of the band; else refused (below) |
| frequency range | `5 Hz ≤ f_min < f_max ≤ min(150 Hz, sample-rate / 4)` |

Worked numbers for the minimum amplitude (review F8):

* **Ender 3 defaults** (`resonance-test max-accel` unset, so 500; 80
  microsteps/mm, 12.5 µm): `a(f) = 500` everywhere; the lobe is
  `500 / (24 f²) ≥ 0.0125 mm` up to `f = sqrt(500 / 0.3) = 40.8 Hz`. With
  the default `f_max` 130 the run is **refused before moving**: "X would
  move less than one microstep above 40 Hz at resonance-test max-accel
  500: set it to at least 5070 mm/s² to reach 130 Hz (`0.0125 × 24 ×
  130²`), or ask f_max ≤ 40". That is the behaviour decision 3 asked for:
  the config value is raised on purpose. With 6000 the lobe at 130 Hz is
  14.8 µm (1.2 microsteps): accepted.
* **Trident defaults** (`max-accel` 3000, 160 microsteps/mm, 6.25 µm): the
  lobe at 130 Hz is `3000 / (24 × 130²) = 7.4 µm` (1.2 microsteps):
  accepted without a change.

Whether one microstep of excitation is enough on real drivers is a
hardware question (hwtest, slice 4).

### 3.6 Analysis (`kiseki-machine::resonance`, pure, PROPOSED)

1. **Orientation, attachment and scale** (review F6, fixed). The sweep
   starts at 5 Hz, so the band 5 to 8 Hz is far below any printer mode
   the shapers can target. There the measured vector `y(t)` is the
   commanded `u(t)` along an unknown direction `d` plus gravity and noise.
   Least squares of the band-passed `y` on `u` over 5 to 8 Hz gives `d`
   and a gain `g0`, the gain left free in the fit.
   * **Attachment:** refused when `g0 < 0.5` or the residual off `d`
     exceeds 30 % of the band's energy ("the sensor does not follow the
     axis": the bed-slinger case of a toolhead sensor asked for Y gives
     `g0` near 0).
   * **Scale:** after the mode fit (step 3), `g1 = g0 / g_model`, with
     `g_model` the same least-squares gain of the fitted model over the
     same band; refused outside 0.8 to 1.25 (a wrong range setting gives
     8 or 1/8).
   * Arithmetic, single-mode plants, `a(f)` with `a_cap` 6000: `g0` over
     5 to 8 Hz is 1.019 (48 Hz, ζ 0.08), 1.032 (37 Hz, ζ 0.12), 1.050
     (30 Hz), 1.074 (25 Hz), 1.121 (20 Hz), 1.238 (15 Hz); `g1` = 1.00
     for all. The proposal's own test plants pass; the first design's
     10 to 20 Hz band gave 1.235 for the 37 Hz plant (review experiment).
2. **Frequency response.** `y_d(t) = d · y(t)`, `u(t)` sampled at the same
   print times. Welch's method: segments of 2048 samples (1.28 s at
   1600 Hz, 0.78 Hz bins), Hann window, 50 % overlap; `S_uu`, `S_yy`,
   `S_uy`; `H(f) = S_uy / S_uu` (H1) and coherence
   `γ²(f) = |S_uy|² / (S_uu S_yy)`. Bins with `γ² < 0.6` are not used.
   Segments touching a sample gap are skipped.
3. **Modes.** Local maxima of `|H|` above 1.5 in the band, each fitted
   (least squares over the bins within ±30 % of the peak with good
   coherence) to the single-mode model
   `|H(f)|² = (1 + (2ζr)²) / ((1 - r²)² + (2ζr)²)`, `r = f / f_n`, giving
   `f_n` and `ζ`; the half-power bandwidth `ζ ≈ (f_2 - f_1) / 2 f_n` is the
   cross-check, a disagreement over 30 % reported as "poorly resolved".
   Resolution limit: a mode with ζ below about 0.02 has a half-power width
   under 2 bins at 50 Hz; its ζ is reported as "≤ 0.02".
4. **Scoring each shaper.** `R(f, ζ) = shaping::residual(impulses, f, ζ)`
   (the code that runs the shaper, `shaping.rs:115-127`; it includes the
   normalisation `e^{-ζ ω_n t_n}` by the last impulse time, so `R ≤ 1`
   near the design frequency; review F10). The **remaining vibration** of
   a candidate is
   `V = sqrt( Σ_f w(f) R(f, ζ_f)² / Σ_f w(f) )`, `w(f) = max(|H(f)|² - 1, 0)`,
   the resonant excess energy left after shaping, `ζ_f` the fitted damping
   of the nearest mode. For each type the frequency is searched from 0.6
   to 1.5 times the main mode in 0.1 Hz steps, `damping` = the main mode's
   `ζ` clamped to 0.02 to 0.5, keeping the frequency of least `V`.
   **Superseded by decision 10** (section 10): the score as built is the
   predicted remaining vibration from the fitted modes and its worst case
   within a frequency tolerance; see section 12, item 1.
5. **Suggestion** (DECIDED, decision 7): for each axis, the shortest
   shaper (`zv` < `mzv` < `zvd`) whose `V` is at most 10 %; if none
   reaches it, the one with the least `V`, flagged. (As built, with
   decision 10's target: section 12, item 1.)
6. **Garbage data** (review F20): a stuck, saturated or random signal
   fails step 1 (`g0` near 0, or the residual off `d` too large) and ends
   with "accelerometer data do not follow the motion (gain g0, residual
   r %): check the mounting and wiring"; a signal that follows at low
   frequency but has no bin with coherence in the band ends with "no
   usable response above f Hz"; a clean response without a peak above 1.5
   ends with "no resonance found between f_min and f_max". None of these
   gives a suggestion.

**What the user sees** (CLI and web): per axis the modes (`f_n`, `ζ`,
peak gain), a table of the three types with frequency, damping, remaining
vibration, shaper length and the corner cut (review F12: the 90° junction
speed at the config accel, which is `square-corner-velocity`, times the
shaper length; `docs/host-architecture.md` "Planner interaction"), the
suggested line marked, the band measured, and the plot data (`|H(f)|`,
coherence, `|H(f)| R(f)` per candidate; about 160 points per curve). Then
the config text:

```kdl
axis "x" { input-shaper "mzv" frequency=48.6 damping=0.07 }   // measured 2026-..., remaining 4 %
```

It reaches the config only by the user (DECIDED, decision 6): paste the
text; the web page also offers "apply now" through `SET_INPUT_SHAPER` for
a test print without editing the file. When the machine-written overlay
files of `docs/config.md` "Ownership" exist, this result belongs in one
(section 10, note to decision 6).

### 3.7 Config (PROPOSED syntax)

```kdl
accelerometer "toolhead" from="tool:ADXL345"            // a board accelerometer by name
// accelerometer "bed" kind="adxl345" spi-bus="main:SPI1-BUS" cs="main:PD9"   // a breakout on the SKR's SPI1 header
resonance-test {
    accel "toolhead" axes="x y"      // which sensor measures which axis (bed-slinger: "x" here, "y" on the bed's)
    max-accel 6000                   // a_cap, mm/s^2 (DECIDED, decision 3); default: the kinematics max-accel
    frequency-range 5 130            // Hz; 5 <= min < max <= min(150, sample-rate / 4)
    sample-rate 1600                 // 800, 1600 or 3200
}
```

`accelerometer` resolves against the board file like other bus devices
and drives the firmware build option of its device. Several
`accelerometer` nodes are allowed; at most one per device in the first
build. The parser refuses a `frequency-range` outside the bounds and a
`max-accel` that is not positive, with a message; it never panics.

### 3.8 API, CLI, G-code, web

| surface | form |
|---|---|
| daemon | `resonance.measure {axis, accel?, f_min?, f_max?, max_accel?}` (queued, long; progress events with the current frequency; ends with `{axis, band, modes[], candidates[], suggestion, plot, config_text, output}`). The per-run values **only narrow the config** (review F7): `max_accel` at most `resonance-test max-accel`, `f_min`/`f_max` inside `frequency-range` and the bounds of 3.5; anything else is refused with a message. `resonance.check {accel?}` (queued, short: configure, stream 1 s at rest, report chip id, measured rate, noise in mg, gravity vector). `resonance.last` (read): the last result |
| CLI | `kiseki-cli resonance check [ACCEL]`, `kiseki-cli resonance measure X|Y [...]` |
| G-code | none (DECIDED, decision 8) |
| web | a "Resonance" section on `#/calibration`: check, measure X, measure Y, the plot (uPlot), the candidate table, copy config text, "apply now" |

`machine.abort` and the emergency stop end a measurement (section 4): the
emergency stop sets the abort flag before taking any lock, and the
generator checks it before each commit (at most every 20 ms).

## 4. Behaviour on fault, stop, host loss and restart (rewritten, fix round 1)

Shaping: **R2 never changes the shapers** (3.5), so no R2 exit path has
anything to restore; the run-scoped state is the queue's exclusive flag,
released on every exit by the run's guard (drop), and the generator.
R1's restore is the job's (2.3).

The generator's stop (PROPOSED): from the next knot (at most half a
period away: 100 ms at 5 Hz, 4 ms at 130 Hz), `M` falls to 0 over one
period, then the closing to rest. Motion left after a stop request is
therefore at most the committed lead (250 ms horizon) plus half a period
plus one period: **550 ms at 5 Hz, 262 ms at 130 Hz**, under the 1 s of
the standing rule. (The first design's "at most the lookahead window,
under 1 s" was wrong: the window holds up to `MAX_PLANNED_AHEAD` = 2 s,
`queue.rs:229`, review F9; the generator does not use the window.)

| event during a measurement | devices | host / result |
|---|---|---|
| emergency stop | halted at once as for any motion (the halt discards device queues) | run ends `aborted`, no result; the exclusive flag released; position as after any emergency stop (recover) |
| `machine.abort` | the generator's stop (above), ≤ 550 ms of motion, ends at rest | run ends `aborted`, no result; the axis returns to its start |
| device fault (any) | the machine faults as today (devices halt) | run ends with the fault; no shaper was touched; flag released; `recover` as usual |
| accelerometer bus error, chip gone | batch `status`; fw-core stops the stream | the generator's stop (≤ 550 ms, ends at rest at reduced amplitude); "accelerometer: bus error at 63 Hz"; no machine fault |
| garbage data (stuck, saturated, random) | none | detected after the sweep by the analysis (3.6.6); no result |
| samples dropped (link or FIFO) | counted in `dropped` / `first` gaps | up to 1 % tolerated (Welch segments touching a gap skipped); above that "too many lost samples (n %)", advising a lower `sample-rate` |
| client disconnects | none | the run continues (daemon-owned); result kept for `resonance.last` |
| host loss (daemon killed, link down) | the device host-loss timeout halts motion (5 s default) as today; the stream stops with the host session or on host loss, and in any case at its own time limit (at most 120 s, section 13), even with the host-loss timeout off | nothing to resume; shapers were never changed |
| daemon restart | none | no measurement resumes; the log says it was interrupted |
| skipped steps from too high `a_cap` | not detectable on the device | the attachment and scale checks catch a gross loss of following at low frequency; the user doc says to re-home after the first run at a new `a_cap` |

The movement is small (at most 1.7 mm peak-to-peak at 5 Hz, 25 mm/s), so
a stop of up to 0.55 s is not a hazard.

## 5. Testing on the simulator in virtual time

**Plant** (`kiseki-machine::sim`, PROPOSED). Today the simulated toolhead
is where the emitted microsteps put it (`Phys::toolhead`, computed on
demand from all devices' step counts through the kinematics,
`crates/kiseki-machine/src/sim.rs:340-344`). Added: a **plant event
handler** of the virtual-time `World`, owned by `SimPrinter`, at a fixed
20 kHz of world time. Each event reads every device's step counts from
their shared `SimOutputs` (so CoreXY belts on different devices with
different drifting clocks are combined in physical time), computes the
commanded toolhead `x_c`, and advances the plant one step with each
mode's exact discrete solution. The plant only exists in virtual time
(the tests); a config without modes behaves exactly as now. Plant models:

* **single mode** per axis: `x_t'' = ω² (x_c - x_t) + 2 ζ ω (x_c' - x_t')`;
* **two coupled masses** (review F19): motor-belt spring to a carriage,
  a second spring and damper from the carriage to the toolhead (where the
  sensor sits); its two modes and its response are not of the fit's
  single-mode family, and its modal frequencies and damping are computed
  from the eigenvalues of its matrices, not from the fit's model;
* **cross-axis term** on CoreXY: a fraction of X motion appears at the
  sensor in Y (frame skew), so the projection onto `d` is exercised.

**Simulated accelerometer** (`kiseki-sim::accel`, like `SimEddyProbe`):
reads the plant acceleration of its attachment (toolhead or bed) through
a mounting rotation, adds gravity, Gaussian noise (4 mg rms) and 3.9 mg
quantisation, samples at its own rate with an error (default +0.7 %),
fills a 32-entry FIFO, and hands entries to fw-core with the poll's tick
and `left`; faults: missing, bus error mid-run, stuck, FIFO overflow from
late polls.

**What is independent of the analysis' own model** (review F19): the
two-mass plant (truth from eigenvalues, not from the fitted family), the
cross-axis term, and above all `suggestion_reduces_ringing`, which judges
the result by the plant's state in the time domain on an ordinary print
through the queue with the suggested shapers, not by the analysis' `V`.
The hwtests (section 7) cover the method on real frames.

**Tests (virtual time, end to end through the daemon core):**

| test | asserts |
|---|---|
| `measure_finds_two_axis_modes` | single modes X 48 Hz ζ 0.08, Y 37 Hz ζ 0.12: `f_n` within 2 %, `ζ` within 0.03; the scale check passes (`g1` within 0.95 to 1.05) |
| `measure_two_mass_plant` | two-mass X plant (modes from its eigenvalues, about 45 and 90 Hz): both found within 3 %, the stronger one first |
| `measure_low_damping` | 48 Hz, ζ 0.03: `f_n` within 1 %, `ζ` reported within +0.02 / -0.01 of the truth |
| `measure_low_mode` | 25 Hz ζ 0.1: found within 2 %; attachment and scale checks pass |
| `suggestion_reduces_ringing` | with the suggested shapers, the ordinary corner test (the hwtest 064 path) gives a plant residual vibration after corners at least 5 times lower than unshaped, and `V` predicted within a factor 2 of it |
| `rotated_sensor_and_rate_error` | sensor at 30° about Z and upside down, rate 1 % off: frequencies within 2 % |
| `bed_slinger_y_on_the_toolhead_is_refused` | the attachment check refuses Y from a toolhead sensor on a bed-slinger |
| `excitation_runs_at_its_frequency` (review F3) | the commanded acceleration, read back from the host mirror's segments, has its zero crossings at the chirp's planned instants within one motion tick at 10, 40, 100 and 130 Hz into the sweep; its local frequency at those instants within 0.5 %; peak `|a|` ≤ `a_cap`; no device below 100 ms queued during the sweep (`motion_stats`) |
| `excitation_limits_checked_before_moving` | Ender defaults refused with the 40.8 Hz / 5070 mm/s² message before any move; a too-high `a_cap` for a motor's step rate, a too-short axis and `f_max` above 150 refused likewise |
| `measurement_leaves_shapers_untouched` | shapers before = after on success, abort, bus error, device fault and estop; the queue accepts moves again afterwards |
| `stop_mid_sweep` | abort and sensor bus error at 5 Hz and at 130 Hz: motion ends at rest within 0.55 s and 0.27 s of virtual time |
| `estop_and_host_loss_mid_sweep` | halt within the existing bounds; stream off; no result |
| `dropped_samples`, `garbage_data` | 0.5 % loss: result unchanged within tolerance; 3 % loss refused; stuck and random data refused with the 3.6.6 messages |
| unit (pure) | H1 and coherence against analytic plants with noise; the mode fit; scoring against `shaping::residual`; the tick regression with `left` and late polls; the triangle-wave cubic pieces (continuity of position and velocity, travel `M/(24 f²)`) |
| fw-support | `adxl345_task` against a mock SPI device: configure, wrong DEVID, FIFO drain with `left`, overflow, bus error recovery, timeouts |
| R1 (slice 1a/1b) | listed in 2.3; each macro runs in `--sim print` on the Ender 3 and Trident configs within bed and limits |

The slice 4 end-to-end tests also cover what slice 2 could not: the
chirp's Welch coherence and used-bin coverage with noise that is not
white (a fan line, driver chopping noise), the tick regression's
timestamps against section 12's item 8, and the modal-sum plants of
section 12's item 2 through the queue.

Duration: a 62.5 s sweep per axis in virtual time, about 100 k samples and
1.25 M motion ticks; if an end-to-end test exceeds 10 s it goes on the slow
list (`docs/development.md`, area "resonance") and a shortened sweep (20 to
70 Hz, 4 Hz/s) runs in `test-quick`.

## 6. Costs

| cost | figure | basis |
|---|---|---|
| EBB36 CAN flash | **unmeasured; estimate 6 to 10 KiB.** Default CAN image: 88 668 of 104 448 bytes (85 % budget), 15 780 left. Timed-step CAN image: 93 652, **10 796 left** (tight for the upper estimate) | `fw/README.md` sizes 2026-12-05. The eddy probe costs 15 524 bytes on the same image (104 192 − 88 668); SPI has no bus recovery and the ADXL345 task is simpler. The probe image fits the budget with logging off by 256 bytes and runs under its listed exception (bean ksk-k1u0); an EBB36 with both the probe and the accelerometer would not fit |
| device RAM | about 300 B (two batch buffers, DMA buffers, task and fw-core state) | estimate |
| device CPU | 1600 entries/s × one 7-byte SPI transaction: about 3 to 6 % of thread-mode time on the 64 MHz G0B1; the motion tick is an interrupt and unaffected | unmeasured (hwtest) |
| wire, sensor | 12.4 kB/s at 1600 Hz, 25 % of a 1 Mbit/s CAN bus (3.4) | computed |
| wire, excitation | at most 260 segments/s per motor at 130 Hz (300 at the 150 Hz bound) against 384 | computed (3.5) |
| host RAM | 62.5 s × 1600 × 16 B ≈ 1.6 MB per axis, freed after the analysis | computed |
| host CPU | about 95 Welch segments of 2048 points × 4 channels per axis: tens of ms on a Pi-class host | estimate |
| host code | excitation about 400 lines, analysis about 800, run and surfaces about 700, sim plant and sensor about 600 | estimate |
| FFT | `rustfft` (MIT/Apache) or an own radix-2; OPEN, builder's choice with the reviewer | |

## 7. Build plan (revised, fix round 1)

Each slice lands on its own.

| # | slice | crates / files | size | depends on | bean |
|---|---|---|---|---|---|
| 1a | **R1 host support**: macro names for the limits in force, the config's kinematics limits, the last move's cruise speed and the shapers; job-scoped shaper restore (decision 9) with `Machine::restore_shaping`; tests | `kiseki-gcode`, `kiseki-machine`, `docs/user/09-macros.md` | about 350 | decision 9 | ksk-w4zz |
| 1b | **R1 towers**: `RINGING_TOWER`, `SHAPER_TOWER`, `RINGING_RESULT` macros in the Ender 3 and Trident configs (section 2.1 geometry, speed check, band formula); user doc; sim runs | `configs/printers/`, `docs/user/09-macros.md`, `kiseki-gcode` tests, `docs/config.md` | about 350 | 1a | new |
| 2 | **Analysis library**: H1, coherence, orientation and scale, mode fit, shaper scoring, suggestion, config text; synthetic-data unit tests | `kiseki-machine` (`resonance.rs`, pure) | about 800 | none | ksk-uxk2 |
| 3 | **Wire, device core, simulator**: proto types and keys (`SCHEMA_HASH` changes), fw-core `accel`, `kiseki-host` client, the sim plant event handler (single, two-mass, cross-axis), `kiseki-sim::accel`, config `accelerometer` and `resonance-test` nodes | `kiseki-proto`, `kiseki-fw-core`, `kiseki-host`, `kiseki-sim`, `kiseki-machine::sim`, `kiseki-config` | about 1300 | none | ksk-qrcv |
| 4 | **Excitation generator and measurement run**: `excite.rs` (chirped triangle, pre-flight, stop), `MotorGen::add_cubic`, the queue's exclusive source; `Machine::resonance_measure`; `resonance.check` / `.measure` / `.last`, CLI; end-to-end virtual-time tests of section 5 | `kiseki-machine`, `kiseki-api`, `kiseki-printer`, `kiseki-cli` | about 1500 | 2, 3 | later |
| 5 | **Firmware (G0B1)**: async SPI, `adxl345_task` with mock tests, `KISEKI_ACCELEROMETER` and its `cargo build-fw` derivation, EBB36 image sizes | `fw/kiseki-fw-stm32`, `fw/kiseki-fw-support`, `kiseki-board`, `kiseki-config::firmware_options`, `fw/README.md` | about 800 | 3 | later |
| 6 | **Web section** on `#/calibration` | `web/` | about 600 | 4 | later |
| 7 | (only if decided later) H723 SPI with a sensor on the Manta's P6; an Ender 3 sensor (SKR `SPI1` breakout or an RP2040 USB board) | `fw/*`, `configs/boards/` | about 400 each | 5 | later |

Slices 2 and 3 can run in parallel; 5 can start once 3's wire types are
on `main`; 1a and 1b need nothing from R2.

**hwtest beans the slices will need** (listed only; created when a slice
is built):

| slice | hwtest |
|---|---|
| 1b | ringing tower on the Ender 3: the speed check passes or aborts as designed; frequencies from several bands agree within 5 %; shaper tower picks a band; compared with hwtest 177; the shapers after the job (finished and cancelled) are those before it |
| 1b | the same on the Trident |
| 5 | EBB36: ADXL345 DEVID over SPI2, gravity vector at rest, noise at 1600 and 3200 Hz |
| 5 | EBB36 over CAN: measured sample rate against nominal, no FIFO overflow and no lost batch for 120 s at 1600 and 3200 Hz, CAN load, tick cost with the SPI task (motion tick unaffected) |
| 5 | EBB36 image with the accelerometer: size and boot at the 85 % budget |
| 4 | Trident: the excitation runs (motor noise and travel as computed at 10, 40, 100, 130 Hz), no underrun, queued time ≥ 100 ms on the Manta during the sweep (`motion_stats`) |
| 4 | Trident X and Y measured three times: frequencies repeat within 2 %, agree with the ringing tower within 5 %; one-microstep excitation at the top of the band is visible above noise; used-bin coverage and coherence reported (the chirp's Welch coherence with real noise from fans and drivers is untested: only 2 or 3 segments carry signal at each bin while every segment adds noise) |
| 4 | Trident: a print with the suggested shapers shows less ringing than without (photographs), corner rounding acceptable |
| 4 | estop, `machine.abort` and an unplugged sensor cable mid-sweep: motion stops as specified (≤ 0.55 s), shapers untouched |
| 7 | H723 SPI: only when a sensor is fitted to a P6 header (not verified on hardware until then) |

## 8. Where this differs from older text

* `docs/config.md` "Input shaping" says "There is no measurement tool
  yet: the frequency comes from a ringing test print (hwtest 177)". True
  until slice 1b lands; 1b updates it. A pointer to this proposal is there.
* hwtest 177 (ksk-mdbh) reads the frequency from one spacing after a
  corner with `f = v / d` on "the X faces and the Y faces"; R1 measures `N`
  ripples over `D` past the acceleration zone, maps each wall to the axis
  perpendicular to it, and checks several speeds. The bean is left as it
  is; slice 1b's hwtest supersedes its first step.
* Today a `SET_INPUT_SHAPER` inside a job outlives the job; with decision
  9 (a), DECIDED, it does not (slice 1a).
* `docs/protocol.md` lists `kiseki/sensor/batch` (8 samples, dummy
  sensors) as the generic sensor topic; the accelerometer does not reuse
  it (fixed 3-axis layout, sample index, `left`, own rate bound).

## 9. OPEN points (not user decisions unless raised)

* ADXL345 datasheet: only Rev. 0 is at hand (the vendor's site failed
  again in slice 5); what rests on Rev. 0 alone is listed in 14.2. Fetch the
  current revision when the site answers and re-check 14.2.
* EBB36 INT1/INT2 wiring (not in the board file; polling needs neither).
* Whether the tower may ever exceed the kinematics `max-accel` (2.4).
* Whether one microstep of excitation is enough on real drivers (3.5;
  hwtest).
* Coherence bias with a chirp, where each 0.78 Hz bin is swept in about
  0.4 s, less than one Welch segment: coherence is a quality flag only;
  a slower sweep (1 Hz/s) is the fallback if hardware shows it noisy.
* FFT implementation (6).
* Whether pressure advance set inside a job should follow the same
  job-scoped restore as the shapers (`PA_TOWER` leaves its last value);
  not part of decision 9.
* A maximum-acceleration recommendation from the measured smoothing: not
  designed.
* Sovol Zero: which accelerometer it carries is not established.

## 10. Decisions (user, 2026-12-06)

DECIDED: option (a), the recommendation, on items 1 to 8. The options and
reasons are kept as they were put to the user; notes after the list
correct their wording where the review found it wrong. Item 9 is new in
fix round 1; the user took option (a), the recommendation, on 2026-12-06:
**DECIDED**.

1. **Routes and order.** (a) Both, ringing tower first, accelerometer
   second; (b) accelerometer only; (c) ringing tower only for now.
   **Recommend (a):** the tower is about 300 lines and helps the Ender 3
   now; the accelerometer is the real tool and the Trident has one.
2. **Accelerometer for the Ender 3.** (a) None for now: the Ender uses the
   ringing tower; (b) an ADXL345 breakout on the SKR's `SPI1` header;
   (c) a USB accelerometer board with its own RP2040 (new board file, RP2040
   SPI). **Recommend (a) until you say what hardware you have:** (b) and
   (c) are each a slice 7 of their own, and only you know what you own.
3. **Excitation acceleration above the config's `max-accel`.** (a) A
   separate `resonance-test max-accel` in the config, default the axis
   limit, which you raise on purpose; (b) never above `max-accel`;
   (c) a per-run parameter only. **Recommend (a):** the Ender's 500 mm/s²
   gives a 3 µm excitation at 100 Hz, useless, and a config value is a
   deliberate, reviewable choice.
4. **Sample rate.** (a) 1600 Hz default, 3200 available; (b) 3200 always;
   (c) 800. **Recommend (a):** 800 Hz bandwidth covers every printer mode
   with margin at 25 % of the CAN bus; 3200 doubles the load for nothing
   below 400 Hz.
5. **Accelerometer code in the firmware image.** (a) Built into a device's
   image whenever the config declares an accelerometer on it; (b) only in
   a separate measurement image flashed for tuning; (c) in every image of
   a board that has one. **Recommend (a):** the EBB36 has room (estimate
   6 to 10 KiB of 15.7 KiB), and reflashing a CAN toolhead to tune is
   friction; (c) would spend the room on printers that never measure.
6. **How the result reaches the config.** (a) Config text to paste, plus
   "apply now" at run time; (b) the daemon writes it into the printer
   config or an include file; (c) run time only. **Recommend (a):** as
   `heater.calibrate` does; the config stays the user's file
   (`docs/config.md` "Ownership").
7. **Which shaper is suggested.** (a) The shortest shaper whose predicted
   remaining vibration is at most 10 %; (b) always the least remaining
   vibration; (c) show all three, suggest none. **Recommend (a):** a
   longer shaper rounds corners more; (b) picks `zvd` nearly every time.
8. **A G-code command for the measurement.** (a) No: daemon method, CLI
   and web only, as eddy calibration; (b) also a G-code command usable in
   macros and the console. **Recommend (a):** a 60 s unattended sweep at
   raised acceleration is not something a print file or macro should start;
   it can be added later.
9. **(DECIDED (a), user, 2026-12-06; new in fix round 1) What happens to
   shapers a job changes.**
   (a) The job records the shapers in force at its start and restores them
   when it ends, on every path (done, cancel, abort, fault); a shaper set
   outside a job (console, "apply now") is untouched; (b) shapers reset to
   the config at job start and end, as `SET_VELOCITY_LIMIT` overrides do;
   (c) no change, the tower macros restore what they changed themselves.
   **Recommend (a):** it undoes the towers' changes on every path without
   discarding an "apply now" value before a test print, which (b) would do
   at job start; (c) cannot restore on a cancel or a fault.

10. **(DECIDED, user, 2026-12-06; asked after the slice 2 review, finding
    3) What the 10 % of decision 7 measures.** (a) The predicted ringing
    a shaper leaves on the fitted modes, as a fraction of the unshaped
    ringing, required to hold within a frequency tolerance (the modes'
    frequencies moved together by up to the tolerance, worst case also at
    most 10 %); (b) the ±30 % band average of slice 2 as first built (the
    residual averaged over each mode's flanks, a robustness measure that
    rejects shorter shapers which really leave less). **DECIDED (a).** The
    tolerance: **±5 %, PROPOSED** (the coordinator's recommendation; the
    user chose the direction and did not name a value). As built: section
    12, item 1.
11. **(DECIDED neither, user, 2026-12-06; asked after the review of
    ksk-dq4h) A stream that fills its CAN path and motion.** While it does,
    every queued move on the machine is refused with a machine fault
    ("clock model too poor"; 13.1). (b) Refuse on CAN the rates above the
    known fit; (c) timestamp clock samples at transmission; or neither.
    **DECIDED neither.** Both are filed as beans (ksk-aohv, ksk-3lkv). The fault is
    acceptable and is fixed in the config, by a rate that fits (1600 Hz at
    1 Mbit/s is the CAN rate known to fit). Record: bean ksk-52un.

Notes on the wording (fix round 1):

* Decision 3: `max-accel` is a kinematics (toolhead) value, not a per-axis
  one (review F11; `docs/config.md` "Kinematics and steppers"). "Default
  the axis limit" reads "default the kinematics `max-accel`". It governs
  the accelerometer sweep's generator only (3.5); the tower stays under
  `max-accel` (2.4).
* Decision 6: the "Ownership" rule (`docs/config.md`, "Ownership: user
  files vs overlays", design, not built) says in full: the host never
  rewrites user config files; machine-written overlay files hold
  calibration results, runtime changes and front-end changes; overlays win
  over user files and each entry records the base value it was made
  against; a later edit of that base warns and the user deletes or updates
  the entry; every effective value carries provenance. So the rule plans
  exactly an overlay for a result like this one. Decision 6 (a) is
  consistent with its first clause and is the interim while overlays are
  not built; when they are, the result moves to an overlay entry (review
  F14). The decision stands.

## 11. Not designed here

Maximum acceleration suggestions, belt-tension comparison of the two
CoreXY belts, Z resonances, continuous vibration logging, chips other
than the ADXL345.

## 12. As built: slice 2 (analysis library, ksk-uxk2)

`crates/kiseki-machine/src/resonance/` (pure: no I/O, clock, threads,
device or wire types). Nothing drives it yet: the sensor, the excitation
generator and the daemon method are slices 3 to 6. Tested on synthetic
plants only (`resonance/tests.rs`).

**Surface.** `analyse(axis, &Recording { times, accel, commanded },
&Options::new(f_min, f_max)) -> Result<AxisResult, Refusal>`. `times` are
the sample instants (s), `accel` the sensor's three channels (mm/s²,
gravity included), `commanded` the commanded acceleration of the axis at
the same instants (mm/s², the analytic waveform of 3.5 evaluated by the
caller). `AxisResult` carries the orientation (`direction`, `g0`,
residual, `g1`), the modes strongest first (`f_n`, ζ, peak gain,
half-power ζ, "poorly resolved", `damping_unresolved()` for ζ < 0.02), the
three candidates (`ShaperConfig` at the precision of the config text,
`remaining` (nominal predicted vibration), `worst` (within the tolerance),
`passes`, length, `corner_cut(square_corner_velocity)`), the suggestion
(index, copy, `flagged`, `unresolved`), `tolerance` (0.05), the plot arrays per bin of the band
(frequency, `|H|`, coherence, used, `|H| R` per candidate; 160 points at
1600 Hz) and `config_line()` / `config_text(note)`. `Options::new` holds
the values of 3.6; only the band is the caller's (the other fields are
private, so no caller can pass a limit the checks do not expect; review
finding 7). The scoring helpers and constants are crate-internal.

**FFT:** an own iterative radix-2 (`resonance/fft.rs`, about 100 lines
with its test against the direct DFT); no new dependency.

**Where it differs from 3.6:**

1. **Score: predicted remaining vibration, robust within ±5 %**
   (steps 4 and 5; decision 10, the tolerance PROPOSED; `score.rs`).
   * **Nominal.** The position ringing a shaper leaves after a corner
     (one acceleration edge) on the fitted modes, as a fraction of the
     unshaped ringing: `V = sqrt(Σ w_i R_i² / Σ w_i)`, `R_i =
     shaping::residual(impulses, f_i, ζ_i)` (the shaper as applied, at the
     rounded frequency and damping of the config text), `w_i =
     (c_i / ω_i²)² / (ζ_i ω_i)`: an acceleration edge leaves mode `i`
     ringing in position with amplitude `c_i a / ω_i²`, decaying at
     `ζ_i ω_i`, so `w_i` is its share of the unshaped ringing's energy
     (`c_i` the participation of the joint fit; modes at different
     frequencies do not interfere in the energy). For one mode `V = R`.
   * **Worst case.** `V` with every mode's frequency times a common factor
     `s`, the maximum over `|s - 1| ≤ 0.05`. A common factor scales every
     `w_i` alike, so the weights stay the fit's. Evaluated on an even grid
     with a bound between points: each term of `residual` has magnitude at
     most its impulse's share (all positive, summing to 1) and its
     derivative in `ω` is at most `t_n (ζ + sqrt(1 - ζ²))` times that, so
     `|dV/ds| ≤ L = max_i 2π f_i 1.05 t_n (ζ_i + sqrt(1 - ζ_i²))` (`V` is a
     weighted rms of the `R_i`, no faster than the fastest); the grid
     spacing `h` is chosen so `L h / 2 ≤ 0.001`, and that bound is added
     to the grid's maximum, so the reported worst case is never below the
     true one and at most 0.001 above (test against 20 001 points).
   * **Passes** when both the nominal and the worst case are at most 10 %.
     **Suggestion** (decision 7): the shortest shaper (by length) that
     passes; if none does, the one of least worst case, flagged.
   * **Frequency of each type**: searched over 0.6 to 1.5 times the main
     mode in 0.1 Hz steps, minimising the worst case within the tolerance
     on a 21-point grid (ties to the lower nominal value): the worst case
     is what a shaper must pass, and minimising it centres the shaper's
     low-residual band on the modes. Damping: the main mode's, clamped to
     0.02 to 0.5 and rounded to 0.01 (unchanged).
   * **Reference** for "real ringing": the position error rms over 1 s
     after one acceleration edge of 3000 mm/s² on the plant (steady
     deflection removed), shaped over unshaped, with the shaper applied
     by `shaping::impulses`. Averaging over the durations of the
     accelerations between corners gives the same weights. On a single
     mode the reference equals `residual` at the true mode (within 3.5 %
     of it).
   * **What other moves show** (review finding 3's metrics, reported, not
     asserted). The ratio for a move made of two edges (10 to 100 ms
     acceleration steps released again) depends on the move's timing:
     when a step lasts about one period of the main mode, the main mode's
     own unshaped ringing cancels and the ratio rises towards the weaker
     modes' residuals (antiresonance plant, suggested `zv`: 0.051 to 0.297
     over the four steps against a score of 0.053, worst 0.090; 40+56 Hz
     `mzv`: up to 0.098; 38/55/85 `mzv`: up to 0.095). The acceleration
     after a 30 ms doublet weights higher modes by `ω⁴` against position
     and reads much higher on modal sums (35+90 Hz `zv`: 0.49; 38/55/85
     `mzv`: 0.31), though those modes barely move the nozzle. The score
     predicts the corner, in position.
   * **The ±30 % band average** of slice 2 as first built is gone (the
     plot's `|H| R` curves stay; nothing user-visible is a band average).
     It was a flank average, a robustness measure that rejected shorter
     shapers which really left less (48 Hz, ζ 0.08: `zv` band average
     0.141, real 0.012; `mzv` suggested) and could under-predict (38/50/62
     Hz: 0.092 against a real 0.133 in the review's worst move).
   * **Results on the test plants** (4 mg noise; "real" is the reference
     above, nominal plant):

     | plant | before (band average) | after | nominal | worst ±5 % | real | real at -5 % / +5 % | length |
     |---|---|---|---|---|---|---|---|
     | 48 Hz ζ 0.08 | `mzv` 45.5, 0.080, real 0.042, 16.5 ms | `zv` 48.0 | 0.002 | 0.070 | 0.001 | 0.067 / 0.069 | 10.5 ms |
     | 37 Hz ζ 0.12 | `mzv` 33.9, 0.079, real 0.059, 22.3 ms | `zv` 37.0 | 0.002 | 0.066 | 0.000 | 0.063 / 0.062 | 13.6 ms |
     | 25 Hz ζ 0.1 | `mzv` 23.2, 0.081, real 0.054, 32.5 ms | `zv` 25.0 | 0.005 | 0.069 | 0.000 | 0.065 / 0.066 | 20.1 ms |
     | 15 Hz ζ 0.1 | `mzv` 13.9, 0.081, real 0.055, 54.3 ms | `zv` 15.0 | 0.003 | 0.070 | 0.013 | 0.067 / 0.065 | 33.5 ms |
     | 112 Hz ζ 0.05 | `mzv` 108.2, 0.071, real 0.030, 6.9 ms | `zv` 112.0 | 0.001 | 0.074 | 0.004 | 0.075 / 0.068 | 4.5 ms |
     | 48 Hz ζ 0.03 | `mzv` 47.1, 0.064, real 0.018, 15.9 ms | `zv` 48.0 | 0.004 | 0.076 | 0.002 | 0.076 / 0.073 | 10.4 ms |
     | series two-mass | `mzv` 46.0, 0.092, real 0.012, 16.3 ms | `zv` 45.7 | 0.031 | 0.081 | 0.032 | 0.074 / 0.084 | 11.0 ms |
     | 40 + 56 Hz | `mzv` 36.2, 0.082, real 0.073, 20.8 ms | `mzv` 39.7 | 0.037 | 0.055 | 0.035 | 0.054 / 0.049 | 18.9 ms |
     | 35 + 90 Hz | `zvd` 30.4, 0.069, real 0.043, 33.0 ms | `zv` 34.9 | 0.032 | 0.079 | 0.030 | 0.078 / 0.077 | 14.4 ms |
     | 38/55/85 Hz | `mzv` 43.1, 0.203 flagged, real 0.119, 17.4 ms | `mzv` 37.8 | 0.045 | 0.061 | 0.049 | 0.063 / 0.063 | 19.9 ms |
     | 38/50/62 Hz | `mzv` 35.1, 0.092, real 0.066, 21.4 ms | `mzv` 37.9 | 0.038 | 0.056 | 0.037 | 0.056 / 0.051 | 19.8 ms |
     | antiresonance 40/60 | `mzv` 38.8, 0.080, real 0.028, 19.4 ms | `zv` 40.1 | 0.053 | 0.090 | 0.053 | 0.085 / 0.095 | 12.5 ms |

     The real ringing exceeds the nominal score by at most 0.010 (15 Hz:
     fitted ζ 0.109 for 0.1) and the worst case by at most 0.005 (the
     antiresonance plant at +5 %); the tests allow 0.02 (a damping error
     of 0.01 leaves about 0.016 of a `zv`). `zv` now passes on every
     single mode: at the mode it leaves almost nothing, and within ±5 %
     at most 7 to 8 %.
2. **Modes fitted jointly with the composite modal model on the complex
   H1** (step 3; review finding 1). The model is modal superposition,
   `H = e^{-j2πfτ} (a0 + Σ c_i (H_i - 1))`, `H_i` the single-mode
   transmissibility, `c_i` real participations, `a0` the sensor's scale
   (free; the scale check judges it), `τ` a delay between the commanded
   and the sensed signal (sensor filter, timestamp offset; free within
   ±10 ms: the phase is used, so a delay must be modelled). For given
   frequencies, dampings and delay, `a0` and `c_i` are solved exactly
   (separable least squares); the rest by Levenberg-Marquardt with a
   finite-difference Jacobian, bounded (each `f_n` within ±30 % of its
   peak, ζ 0.002 to 0.5) and capped at 100 iterations; a step is taken
   only if it lowers the cost, so the result is never worse than its
   start, the single-mode fits. The fit runs over the usable bins of the
   union of the modes' windows and the orientation band (which pins
   `a0`). It replaces the divide-out refit as first built, which assumed
   the sensor sees the product of the modes (a series chain) and on
   modal-sum plants pulled the fits further off than no deflation (three
   modes 38/55/85 Hz: 35.1 Hz ζ 0.39 and an unflagged `mzv` 25.6 Hz
   "remaining 10 %" that really left 26 to 56 %). Now, with 4 mg noise:

   | plant (truth) | fitted |
   |---|---|
   | series two-mass (45.77/0.049, 89.67/0.075) | 45.75/0.051, 89.91/0.076 |
   | 40/0.06 (0.6) + 56/0.06 (0.4) | 39.98/0.062, 56.00/0.061 |
   | 40/0.06 (0.6) + 50/0.06 (0.4) | 39.98/0.063, 50.00/0.061 |
   | 35/0.06 (0.6) + 90/0.06 (0.4) | 34.98/0.063, 90.00/0.060 |
   | 38/0.06 (0.5) + 55/0.05 (0.3) + 85/0.05 (0.2) | 37.98/0.062, 54.99/0.051, 85.00/0.050 |
   | 38/0.06 (0.6) + 50/0.05 (0.3) + 62/0.05 (0.1) | 37.98/0.062, 49.99/0.051, 62.00/0.050 |
   | antiresonance 40/0.05 (1.3) + 60/0.05 (-0.3) | 40.00/0.053, 60.01/0.052 (`c` negative) |
   | single 48/0.3, 48/0.45 | 47.98/0.301, 47.94/0.452 |

   The additive model fits the series chain within section 5's 3 % (its
   damping is not proportional, so the model is close rather than
   exact), so no product model is offered. The three-mode plant's
   suggestion: item 1's table.

   Each mode starts from its single-mode fit of `|H|` when that lies
   within 5 % + ζ² of its peak (a broad mode peaks below `f_n`), else from
   the peak (a strong neighbour pulls a weak mode's fit onto itself).
   When the first joint fit is poor, it is repeated from those
   frequencies and from the peaks with every damping at 0.03, 0.1 and 0.3
   (at most seven starts) and the lowest misfit is kept. A mode the fit
   puts on a bound is dropped and the rest refitted; so is the weaker of
   two modes whose half-power bands overlap (collapsed onto one; review
   finding 6).
3. **Poorly resolved, unresolved, flagged** (review finding 2). A mode is
   poorly resolved when the half-power damping of its isolated response
   (the data with the delay, `a0` and the other modes removed, divided by
   its `c_i`) disagrees with the fitted ζ by over 30 %, or when the joint
   fit is poor: residual rms over the fitted bins above 6 % of the data's
   rms (the test plants fit to 1.5 to 3 %; the misfits of the review's
   failed cases were 10 to 40 %). The result is **unresolved** when a mode
   is poorly resolved, two modes collapsed, or a peak merged into a
   stronger one (within its ±30 %, so not started from) is still not
   explained by the model (`|H|` over 1.1 times the model there; such a
   peak is first tried as an added mode and kept if the fit keeps it and
   improves). An unresolved result is `flagged`, and its config text gives
   no remaining vibration: `// measured; the resonances are poorly
   resolved, the remaining vibration is not known: check with a test
   print`. Two modes 10 % apart with overlapping peaks, and a sensor
   clipping at the peak, are unresolved (tests).
4. **Orientation band** `[f_min, f_min + 3 Hz]`: 5 to 8 Hz for the
   default sweep, as 3.6; a run narrowed to a higher `f_min` (3.8) is
   still measured. Changed in review finding 4: as first built, the
   direction came from the in-phase part of `S_uy` only, so the phase lag
   near a mode counted as "not following" (`f_min` 20 with a 24 Hz mode:
   refused, residual 42 %, with a perfect sensor). Now the direction is
   the principal eigenvector of the explained matrix
   `C = Σ Re(S_uy^* S_uy^T) / S_uu` over the band (phase-free; its sign
   set in phase with `u`), `g0 = sqrt(dᵀ C d / Σ S_uu)` (the
   energy-weighted rms `|H|` along `d`), and the residual
   `1 - dᵀ C d / tr S_yy` (energy off the direction or not explained by
   `u`, so a still or noise-only sensor stays near 100 %). `g1 = g0 /
   g_model`, `g_model` the same rms gain of the fitted composite model at
   unit scale. `f_min` 20 with a 24 Hz mode: residual 1.5 %, `g1` 1.03;
   a 9 Hz mode with the default sweep: residual 7 % (as first built 23 %).
5. **Peaks:** a local maximum is the highest usable bin within ±2 bins,
   not the first or last usable bin; a peak within ±30 % of a stronger
   accepted one is not started from (but see 3); at most four modes.
6. **Refusals** (each a `Refusal` with an actionable message; nothing
   panics): axis Z; band not `0 < f_min < f_max`, narrower than the
   orientation band, or `f_max` above a quarter of the sample rate;
   lengths differ; fewer than 2.5 segments of samples; a non-finite time,
   sample or commanded value (with its index); timestamps not increasing
   or closer than half the median interval; more than 1 % lost (an
   interval over 1.5 nominal is a gap); fewer than 4 gap-free segments;
   **lost samples left no gap-free stretch where the sweep covers the
   orientation band** (review finding 5: the commanded motion over the
   whole recording, gaps ignored, reaches the band, but no kept segment
   does; as first built this read "the sweep must start at the lowest
   frequency"); no commanded energy in the orientation band; "do not
   follow the motion" (residual over 30 %, or nothing left after the
   segment means: stuck, saturated, overflowing); **low gain** (`g0 <
   0.5` with a clear direction: split from the attachment message, it
   names the range setting and the mounting); "no usable response above
   f" also when no mode is found and the usable bins end more than 10 %
   of the band below `f_max`; **scale** also when no mode is found and
   `g0` is outside 0.8 to 1.25 (a range error of 8 leaves a response no
   mode fits, and "no resonance found" would mislead); "no resonance
   found" otherwise. Every limit compares so that NaN refuses.
7. **Config text:** `axis "x" { input-shaper "zv" frequency=48.0
   damping=0.08 }   // measured, remaining vibration under 1 %, at most
   7 % if the resonances are up to 5 % off`; when nothing passes, `;
   above the 10 % target` is appended; unresolved: see 3. The
   date comes from the caller (`config_text(Some(date))`), there being no
   clock here. The candidates are scored at the printed precision (0.1 Hz,
   0.01), so the pasted line is what was scored; the line loads with
   `kiseki-config` and gives the same `ShaperConfig` (test).
8. **Timing:** the rate is the median sample interval and the analysis
   trusts the timestamps; the sensor's rate error is the tick regression's
   business (slice 3/4). Wrong timestamps do not shift the result by
   their error, they refuse it (review note 10): stamps 1 % off, with the
   commanded acceleration evaluated at them, give "no usable response
   above 33.3 Hz" (the commanded and the measured chirp drift apart and
   coherence is lost); raw batch stamps (8 samples per tick, not fitted)
   give "too many lost samples (60 %)". Slice 4's tick regression test
   should check against these. Segments touching a gap are skipped as
   written; with a chirp each gap costs about two segments, about 2.5 Hz of
   the sweep. **"Up to 1 % tolerated" (section 4) holds for a few long
   bursts, not for scattered losses:** 0.5 % in four bursts leaves the
   mode within 1 %; random lost CAN batches of 8 samples on the 48 Hz plant
   leave 66 segments at 0.2 %, 38 at 0.5 % (147 of 160 bins used, mode
   within 1 %), and at 0.9 % no stretch covering 5 to 8 Hz (refused, with
   the lost-samples message). Bean ksk-mmgc (gap handling).

**Tests** (`cargo nextest run -p kiseki-machine -E 'test(/resonance::/)'`,
42 tests, about 3.5 s together): the FFT against the direct DFT; timing
and Welch on a scaled copy; the single-mode fit on exact model data; the
joint fit on exact composite data (two modes, scale 1.1, 2 ms delay) and
on bad input; the predicted vibration equal to `shaping::residual` for one
mode and the weighted rms for two; the worst case never below a
20 001-point maximum and at most 0.001 above; the suggestion rule at its
boundaries (exactly 10 % passes, a nominal pass with a failing worst case
does not, the shortest passing wins over a longer one that leaves less,
none passing gives the least worst case flagged); X 48 Hz ζ 0.08 and Y
37 Hz ζ 0.12; H1 against the analytic response (within 6 %); the series
two-mass plant (truth from the roots of `det(M s² + C s + K)`); the
modal-sum plants of 2 (`f_n` within 1 %, ζ within 0.01: errors seen at
most 0.05 % and 0.003); broad modes; ζ 0.03; a 25 Hz mode (`g0` 1.08,
`g1` 1.00); modes at 9, 12, 15 Hz and 24 Hz with `f_min` 20; the sensor
rotated 30° about Z and upside down with gravity; a 1.9 ms sensor delay;
scale 8, 1/8 and 1.1; 0.5 % and 3 % lost in bursts, 0.5 % and 0.9 % in
random batches; every refusal, NaN limits included; the half-power flag;
collapsed modes; unresolved results and their config text; nothing
passing flagged; on the 48 Hz plant `zv` suggested over the longer shapers
that leave less, with both numbers in the config comment; the suggested
shaper applied with `shaping::impulses` to a corner on every plant (the
real ringing at most the nominal score + 0.02, and with the plant's
frequencies moved by -5 % and +5 % at most the worst case + 0.02; at most
0.2 of unshaped; on a single mode equal to `residual` at the true mode
within 0.002 + 5 %); the config line through the loader. All with 4 mg
rms noise and 3.9 mg quantisation, seeded.

## 13. As built: slice 3 (ksk-qrcv, ksk-maqx, ksk-po2c; simulator and host only)

Built: the wire, the device core, the host client, the config nodes, the
simulated ADXL345 and the device's accelerometer task, the mechanical plant
of the simulated printer and the end-to-end acceptance tests. No firmware
reads a sensor (slice 5); nothing here has run on hardware.

* **Wire** (`kiseki-proto`): keys 0x3c `kiseki/accel/cfg`, 0x3d
  `kiseki/accel/stream`, topic 0x50 `kiseki/accel/batch`, as 3.4 with two
  changes: `AccelConfig` carries enums (`AccelRate`, `AccelRange`) instead
  of chip register codes, so the ADXL345 codes stay in one place
  (`kiseki_proto::adxl345`, read by slice 5); `AccelError` gained
  `NoSuchAccel`, `NotConfigured`, `Streaming` and `Faulted`. `data` is
  `[[u8; 6]; 8]` (serde has no 48-byte array; the 48 bytes on the wire are
  the same). Worst 64 B (tested), typical 63 B (a tick above 2^28 takes 5
  bytes; 3.4 said 62). Fix round 1 (review F1 to F3, section 13.1):
  `AccelStream` gained `seconds: u16` (the stream's duration; 0 refused,
  clamped to `ACCEL_STREAM_MAX_S` = 120); `AccelError` gained `BusShare`,
  `NoDuration` and `TriggerArmed`; `AccelStatus` gained `TimeLimit` and
  `TriggerArmed` (both terminal); constants `ACCEL_CAN_BATCH_BITS` (1250),
  `ACCEL_CAN_SHARE_PCT` (50) and the functions `accel_batch_min_us`,
  `accel_rate_fits`. The batch is unchanged (8 samples, 64 B worst).
  Delta review (D4, ksk-dq4h): `AccelStream` gained `stream: u8`, the
  stream's id the host chooses at every start, and `AccelBatch` carries
  it; the batch's `tick` became four raw little-endian bytes
  (`AccelBatch::read_tick`), so the batch is still 64 B worst and 63 B
  typical. `SCHEMA_HASH` changed again.
* **ADXL345 facts: verified against the datasheet Rev. 0 only** (Analog
  Devices, 2009; the vendor would not serve the current revision). Every
  fact used is in `kiseki_proto::adxl345` with its page, and 3.1 lists them;
  Rev. 0 corrects nothing the design assumed. Not in Rev. 0, so still
  unverified: the output data rate's tolerance, the noise above 100 Hz,
  what the chip outputs beyond full scale. **Slice 5 checks every value
  against the current revision before building the chip driver.**
* **Device core** (`kiseki-fw-core::accel`, L's, thread mode; nothing in
  the motion interrupt): a configuration job as the eddy probe's; **five**
  batch buffers (a late poll that drains a whole FIFO, 32 entries, on top of
  a partly filled batch, up to 7, loses nothing provided no complete batch
  is still waiting to be sent: the simulator found that four dropped up to
  7 samples there; with batches held back by the bucket or a full outbox a
  late poll can still drop), samples beyond them dropped and counted
  (`dropped`, and the `first` gap); a token bucket of one batch per 2 ms
  (USB) or per the interval at which batches take 50 % of the device's CAN
  bus (2.5 ms at 1 Mbit/s, 5 ms at 500 kbit/s), with a burst of 4; a FIFO
  overflow flagged in the next batch; a bus error or lost configuration ends
  the stream with a last batch carrying the status. Flushed by `LinkCtx::flush_accel_batches` from the L chore
  slot (the eddy flush slot; the rotation is unchanged). The stream state is
  the board's: an `AccelPort` the board's HAL holds and lends through
  `Accelerometers::accel_port`, as the LED buffers live in the board's
  `LedPort`; every accelerometer entry point of `LinkCtx` takes the HAL.
* **Cost on an image without the sensor** (decision 5, ksk-po2c; fix round
  1's changes cost such an image nothing: section 13.2): the EBB36
  CAN image (`cargo build-fw configs/printers/trident-manta-ebb36.kdl
  --device tool`) is 88 772 / 168 / 13 224 bytes (text / data / bss)
  against 88 684 / 168 / 13 224 at the branch's base: RAM unchanged, flash
  +88 bytes, all read-only data: the two new rows of the shared wire table
  `ENDPOINTS` (key, path, schema keys, liveness), which `host_liveness`
  scans on every device. Removing them from images without the sensor would
  need a change to the protocol framework; not done.
* **Stop rules** (section 4): the device stops a stream on `kiseki/halt`,
  `kiseki/fault/clear`, a latched fault and the host-loss timeout (both seen
  at the next flush, at most one chore rotation later), a host link loss
  (at once) and a bus error; it ends it at its time limit and when a
  trigger is armed (section 13.1); a reboot boots it off with no
  configuration (RAM only). A start is refused while a fault is latched,
  while a trigger is armed and without a duration. The configuration
  survives every stop. A stop drops what is still on the device (up to the
  five buffers). So a stream never outlives its host by more than the
  host-loss timeout plus one flush, nor by more than its time limit (at
  most 120 s) whatever that timeout is (it may be `off`), and never loads a
  link above about 500 batches/s nor a CAN bus above 50 %.
* **Host** (`kiseki-host`): `Client::configure_accel`, `accel_start(accel,
  seconds)`, `accel_stop`, `take_accel` (batches kept apart from events, at
  most 2048; a start drops every batch of that accelerometer still queued or
  received before its reply, review F4, so a restarted stream never sees
  an old one); `accel::AccelStream` extends indices, records gaps (with
  the device's share), refuses duplicates and older batches (never
  reorders), keeps the overflow flags, and ends with `AccelEnd::Device`
  (the terminal status) or `AccelEnd::NewStream` (a batch of another
  stream id whose tick is newer: a stream the host did not start, or one
  started on a rebooted device; nothing of it is spliced on, at any point of
  the index space; an older-ticked one is refused as `OtherStream`). The
  id is the one `accel_start` returned (`AccelStream::with_stream`) or the
  first batch's. Before the delta review the assembler told streams apart
  by index and tick alone and spliced a new stream on once the old one had
  passed half the index space (10.2 s into a 3200 Hz stream, and every
  20.5 s after); `fit()`
  gives the real period from the `left == 0` reads (least squares, late
  reads left out, line moved down to the earliest read) with an error bound
  of one period plus the residual spread of the reads it used, uncapped
  (review F10; host time adds the clock model's uncertainty). A
  chip FIFO overflow loses samples before any index is given, so the
  indices after it no longer map to time through one line: slice 4 skips
  the Welch segments touching a flagged batch (3.6), as it does gaps.
* **Config**: section 3.7's syntax with `from=` only; bounds and refusals
  in `docs/config.md` "Accelerometer and resonance test". The CAN share is
  checked on average (125-bit frames) and summed over every accelerometer
  on one CAN interface (review F8).
* **Wire cost as built**: 63 B typical, 10 CAN frames per batch; 1600 Hz:
  200 batches/s, 12.6 kB/s, 25 % of a 1 Mbit/s CAN bus; 3200 Hz: 400/s,
  25.2 kB/s, 50 %. The table in 3.4 stands; its shares are averages (125
  bits per frame). With worst-case bit stuffing a 64 B batch is 9 x 135 +
  95 = 1310 bits, 52.4 % at 3200 Hz on 1 Mbit/s (measured on the simulated
  link's actual frames, 63 B batches: 52.0 %). No acknowledgement frames: a
  topic has no reply.
* **Simulated ADXL345** (`kiseki-sim::accel`, `SimConfig::accel`,
  `SimOptions::accel_spec`): its oscillator runs from the configuration in
  world time at the nominal rate times `1 + rate_error` (default +0.7 %);
  sample `k` is the mean acceleration of the attachment over the period
  ending at its instant (`(v(t) - v(t - T)) / T` from the plant's velocity
  history), through the mounting rotation, plus gravity (+1 g up at rest),
  Gaussian noise (4 mg rms, seeded; a test choice: Rev. 0 gives noise at
  100 Hz only), quantised at 3.9 mg/LSB and clamped at the range's
  full-resolution full scale (10 to 13 bit); a 32-entry FIFO keeps the
  newest; a poll that finds it full reports the overflow (the chip's
  Overrun bit, set when the FIFO is filled). Faults: missing (`NoChip`),
  wrong id, bus error (configuration refused, a running stream's next poll
  reports `Bus`), stuck. A truth log per sample of the run (instant, true
  value, raw, read or lost) and the map from pushed entries to samples.
  **Device task** (`kiseki-sim` `accel_task`): takes the configuration job,
  empties the FIFO at every new run, polls every 8 nominal periods (entries
  20 µs apart, `left` after each), reports overflow and bus errors; batches
  flushed in the eddy flush slot. A device without a sensor holds no
  `AccelPort` and runs neither.
* **Plant** (`kiseki_machine::sim::plant`, `SimOptions::plant`): an event of
  the virtual-time world every 50 µs (20 kHz) reads every device's emitted
  steps, takes the commanded toolhead through the kinematics, and advances
  X and Y by the exact one-step solution of their linear systems: in
  coordinates relative to the command, which is linear within a step, the
  motion is free (`z(t + h) = exp(A h) z(t)`, the exponential by scaling and
  squaring once); a step boundary changes only the command's velocity.
  Forms: one mode per axis (default X 48 Hz zeta 0.08, Y 37 Hz zeta 0.12),
  two masses in a chain (carriage on the belt, toolhead on the carriage;
  true modes from the eigenvalues of `A`: Faddeev-LeVerrier and
  Durand-Kerner), and a CoreXY cross term (a fraction of X at the sensor in
  Y). Z is rigid. It is built from textbook linear dynamics in the time
  domain, shares no code with the analysis of slice 2 and uses no frequency
  response: it is the independent reference slice 4's end-to-end test
  holds the analysis against. It runs only in virtual time and only for a
  config with an accelerometer; it stops with the `SimPrinter`. Unit tests:
  the single mode's eigenvalues are its parameters; two equal masses give
  the textbook `w^2 = (k/m)(3 -+ sqrt 5)/2`; a free decay matches the closed
  form to 1e-9; a ramp start rings at the damped frequency.
* **`SimHandle::reboot`**: a simulated chip reset (fresh fw-core contexts
  on the same link; the tick counter keeps counting and the peripheral
  chips keep their state, a simplification).
* **End-to-end tests** (`crates/kiseki-machine/tests/integration/accel.rs`, virtual
  time, `configs/sim/corexy-accel-ebb36.kdl` brought up and homed, ordinary
  queued moves at 250 mm/s): each plant form (single mode with the sensor
  turned 30° and upside down; two masses, sensor at -75°, rate error -1 %;
  the cross term 0.05 with the sensor at 90°) checks every sample the host
  assembles against the chip's truth (value within 6 sigma + LSB/2, RMS of
  the difference within 10 % of the noise model), its host timestamp
  against the truth instant (inside `AccelFit::error` plus the clock
  model's uncertainty: about 1.25 ms; the largest seen 204 to 269 µs), the
  value against the plant at the host timestamp (the value tolerance plus
  how much the plant's mean acceleration moves within the timestamp's
  bound), and the fitted rate within 0.1 % of the real one. Fix round 1
  (review F6, whose mutations passed before): the mean signed timestamp
  error lies in [-period/8, period/2] (seen 178 to 195 µs at 1600 Hz, period
  625 µs: the newest sample of a poll is read after the poll's earlier
  entries, about 7 x 20 µs, plus the clock model's offset), and the world
  value against the plant at the sample's true instant is within the value
  tolerance per sample and its RMS within 10 % of the noise model (seen
  equal to the value-against-truth RMS, 4.14 to 4.17 mg). Shifting every
  host timestamp by one period now fails all three plant tests, and
  scaling the world value by 1.05 fails the single-mode test, which it
  passed before (checked by applying those mutations; the other two
  already caught the scale); the cross term
  shows as a 0.05 slope of world Y on world X. The fault test: a 40 ms late
  poll (one overflow, the lost samples exactly the gaps in the chip's
  numbering, no index gap, the flag on the batch with the first sample
  after the loss), a stop (nothing read after it) and a new start (indices
  from 0, no sample from before it), a bus error (terminal `Bus`, nothing
  after it, configuration refused until repaired), a reboot with the
  stream running (nothing after it, the stream unconfigured; started again,
  its batches end the old assembler with `AccelEnd::NewStream` and none is
  taken). Host loss: a link loss stops it at once, a silent host at the
  host-loss timeout (5 s) plus one flush. Each test runs in under 2 s.

### 13.1 Bus load and safety traffic (fix round 1, review F1 to F3)

The standing rule: safety reaction times up to about 1 s are fine; an
unbounded or silent delay, or a device kept busy with no host, is not. The
figures below come from the code as built and the simulated CAN link
(`crates/kiseki-host/tests/accel_can.rs`, `accel_can_share.rs`,
`crates/kiseki-machine/tests/integration/accel_share.rs`). Those tests drain the
transmit queue as the firmware's CAN path does
(`kiseki_sim::SimTx::can_bit_rate`: 135 bits per frame, two frame times per
frame for the one frame in flight and its completion poll, and, since the
delta review (D2), the two datagrams the path holds outside the queue:
`tx_loop`'s `held` one and the one the port frames) on an otherwise idle
bus, or at a lower bit rate than the device's own to stand for other nodes
taking part of it.

* **A stream holds at most one datagram of the outbox (delta review D1,
  ksk-dq4h).** Before, a stream the link drained more slowly than it was
  made took every transmit slot as it freed: the device's thermal reports
  stopped for the whole stream (gaps of 8.7 s at 3200 Hz on 1 Mbit/s and
  61 s at 1600 Hz on 500 kbit/s in a 120 s stream, with the simulator's
  path holding two datagrams as the firmware's does), Credits waited (one
  gap of 2.85 s; the host's streamer had to probe) and a non-latching
  fault record waited 25 to 44 ms. Now a batch is granted only into an
  empty queue (`Outbox::grant_stream`, `STREAM_QUEUED_MAX` = 0; the
  firmware's `ChannelOutbox` and the simulator's outbox implement it; a
  refused batch waits in its buffer and is not counted in `tx_dropped`).
  So every other producer finds a free slot at each drain whatever the
  link's speed, and nothing else is reordered. Every figure here is from
  the simulator's CAN model, which is deliberately pessimistic (two frame
  times per frame); they are not measurements, and the real figures need
  slice 5's hardware test. Over 120 s streams
  with the path slower than the stream (3200 Hz on 1 Mbit/s, 1600 Hz on
  500 kbit/s, 1600 Hz on 1 Mbit/s drained at 500 kbit/s; the sensor
  nominal and 10 % fast): **the longest gap between two thermal reports
  252 ms** (period 250 ms; the bound tested is 300 ms), 480 reports; a
  `HeaterDeadline` warning out 8.6 ms (1 Mbit/s) and 14.3 ms (500 kbit/s)
  after its deadline; a motor queue on the streaming device streamed for
  3 s without a probe or an underrun, though with fewer Credits than
  without a stream: at best (3200 Hz on 1 Mbit/s) 38 Credits with a
  longest gap of 141 ms, against 80 and 44 ms; at worst (a 500 kbit/s
  path) **11 Credits with a longest gap of 838 ms**, against 67 and 52 ms
  (the host's enqueue requests each wait for a reply that sits behind the
  stream's batches, so fewer Credits are produced; no slot is refused);
  a hotend held at 200 °C (197.5 to
  201 °C) through a 120 s stream; the host's and the device's supervision
  of it reacting to a fault injected during a stream by the same rule as
  without one, at most 19 ms later (the test allows 50 ms; sensor open or
  short 230 ms, sensor detached and heater disconnected 5.5 s, heater
  stuck on 29.5 s; a silent toolhead's hotend last on 1.7 s
  after its last answered report). The stream loses no throughput: it
  still fills the path (3688 of 3704 frames/s at 1 Mbit/s, 1836 of 1852 at
  500 kbit/s; the rest is the other messages' frames).
* **What the device does about its heaters if no report gets out at all.**
  Nothing of the device's heater safety depends on the host seeing reports
  (`docs/thermal.md` "Safety argument"; `kiseki-fw-core` `house.rs`, the
  thermal chore): every heater command expires at its deadline (duty 0
  2 s after the report the host answered, device cap 3 s), so a host that
  hears no report sends nothing and the heater goes off; the range, jump,
  stale, frozen-ADC, `OverTemp` and `HeatingStalled` checks run in the
  thermal slot of every fourth motion tick and turn every heater off in
  that tick (`OverTemp` also calls the power cut-off hook) before any
  message is queued. Only the host's own rules ("stuck on", "falling
  while heating", the model checks) need the reports, and they now get
  them.
* **A filled CAN path and motion: DECIDED (user, 2026-12-06): accepted
  behaviour (section 10, item 11; bean ksk-52un).** A reply also waits
  behind what the CAN path holds: up to three batches, 8.1 ms at 1 Mbit/s
  and 16.2 ms at 500 kbit/s in the drain model. While a stream fills its
  CAN path, the streaming device's clock uncertainty reaches 1.5 to 9.7 ms
  against the 350 µs limit, and **any queued move on the machine is
  refused** before anything is sent, X/Y on another board included: the
  queue (`queue.rs` `start_run`) checks the clock of every device that has
  a motor, not only of those that move. That refusal is a machine fault:
  everything halts, heaters off, nothing left energised or half-queued
  (homing is lost and a job ends). A direct move involving the streaming
  device checks it too. The check is made when the queue starts moving from
  rest, so the first moves after a stream starts can still run while the
  model holds (X-only moves on the mainboard 1.5 s apart: the fifth
  faulted, at 3200 Hz on 1 Mbit/s and at 1600 Hz on 500 kbit/s). Seen both
  before and after the D1 fix. At 1600 Hz on 1 Mbit/s it does not happen:
  moves run (110 mm extruded on the toolhead's own motor) and no sample is
  lost.
  * **Consequence.** A resonance sweep is itself motion, so at 3200 Hz on a
    1 Mbit/s bus, or 1600 Hz on a 500 kbit/s bus, a measurement cannot run
    at all. Keeping the sweep off the streaming device's motors does not
    avoid it.
  * Heater control and the stream's own timing fit (device ticks, stamped
    at read) do not use the clock model. Lining the samples up with motion
    on other boards does, and inherits a few milliseconds of offset
    (whether it stays steady within an analysis segment was not looked at).
  * **The decision.** Neither a refusal on CAN of the rates above the known
    fit (ksk-aohv) nor a protocol change that timestamps clock samples at
    transmission (ksk-3lkv) is built now. The fault is acceptable: it is clean,
    and the user fixes it in the config by choosing a rate that fits
    (1600 Hz at 1 Mbit/s is the CAN rate known to fit).

* **A stream and an armed trigger exclude each other (F1).** A stream
  start is refused while a trigger is armed on the device
  (`TriggerArmed`). A `kiseki/trigger/arm` ends a running stream with a
  last, empty batch of status `TriggerArmed`; its unsent batches are
  dropped. The arm ends the stream rather than being refused because a
  refusal would need a new error in the existing `kiseki/trigger/arm`
  reply (outside this slice), and a homing or probing move must never fail
  because a measurement stream was running. The host asked for two things
  that do not go together and learns which one won from the stream's last
  batch. If M takes in an arm after L has accepted a start, the next flush
  catches it. So `Triggered` and `TriggerAlive` never queue behind a
  running stream. What the arm finds already queued or in the CAN path (at
  most 3 batches since the delta review) plus the 3-frame terminal batch
  leaves within 33 frames, about 8.9 ms at 1 Mbit/s and 17.8 ms at
  500 kbit/s, before a trigger's first message.
* **The bound for the device's own `Fault` (F1; delta review D1, D2).**
  Ahead of a fault are at most the stream's one queued batch and the two
  the firmware's CAN path holds outside its queue (`can_link.rs` `tx_loop`:
  the datagram the port frames, `queue_message` answering `Busy` for the
  next, and the one taken into `held` meanwhile): **3 batches, 30 frames**,
  plus whatever small topics are queued. At 135 bits per frame that is
  4.05 ms at 1 Mbit/s and 8.1 ms at 500 kbit/s back to back; with the
  one-frame-in-flight completion gap up to **8.1 ms at 1 Mbit/s and
  16.2 ms at 500 kbit/s**. Computed from the firmware's code path, not
  measured on hardware (slice 5). The simulator now models the held
  datagram, so the test bound covers it:
  `a_fault_waits_behind_at_most_three_batches_of_a_stream_on_can` measures
  30 frames ahead and 7.9 ms at 1 Mbit/s with 3200 Hz, 13.9 ms at
  500 kbit/s with 1600 Hz. Before the delta review the bound was 6 batches
  in the model and 7 (70 frames, 18.9 and 37.8 ms) on the firmware's path,
  which the model did not hold. Frames of other nodes that win
  arbitration add to this, as for any message; that is not the stream's
  doing. The device acts on its fault at once; only the report waits.
* **The stream's own time limit (F2).** A start carries `seconds`. 0 is
  refused (`NoDuration`); more than `ACCEL_STREAM_MAX_S` is clamped to it.
  The maximum is **120 s**, about twice the 62.5 s sweep, leaving room for
  settling and margins. The device counts the stream's time at each flush
  and ends it with a last batch of status `TimeLimit` (not a fault). The
  host-loss rules are unchanged; this bound holds whatever the host-loss
  timeout is (off, or up to 24 h). Test:
  `a_silent_host_with_no_host_loss_timeout_leaves_a_stream_that_ends_at_its_limit`.
  With the host-loss timeout off, a 3 s stream and the host silent for
  10 s, the last batch comes 3.000 s after the start in the device's clock
  and nothing at all comes from the device after it; the host later finds
  every sample and `TimeLimit`.
* **The device's own bus-share bound (F3).** The device refuses a
  configuration whose rate needs more than 50 % of its own CAN bus
  (`BusShare`), whoever asks. It uses the config's model (1250 bits per
  batch) and the bit rate its board gives
  (`Accelerometers::accel_bus_bit_rate`: the image's `can-bitrate`;
  on a CAN link 0 refuses every rate). Its token bucket never sends faster
  than that share. Refused: 3200 Hz at 500 kbit/s, 1600 Hz at 250 kbit/s.
  Accepted: 3200 Hz at 1 Mbit/s (exactly 50 %), 1600 Hz at 500 kbit/s,
  800 Hz at 250 kbit/s. Measured over 2 s on the simulated link at each
  accepted rate, and with the sensor 10 % fast: 50.0 % with 125-bit
  frames, 52.0 % counting each frame's worst-case stuffing. A sensor faster
  than nominal at a rate exactly at the share loses its excess to the
  bucket, counted as dropped samples. The config's own check stays (it
  names the sensor and the bus). The interval rounds up to the next µs and
  the next device tick (delta review D3: a cap errs towards sending less;
  3000.0012 µs at 833 333 bit/s is 3001 µs). **The device bounds only its
  own stream**: two devices driven past the config's summed-share check
  (a client that bypasses the config) can together fill the bus. That is
  outside the supported path.
* **Priority on CAN (F3).** Batches go out on the node's device -> host id
  `0x101 + 2N` (`docs/protocol.md` "CAN identifier map"). They lose
  arbitration to host -> node traffic for node ids up to `N` and to
  device -> host traffic of lower node ids. They win against host -> node
  traffic (motion segments, heater commands, group alives) for higher node
  ids, and against those nodes' device -> host traffic. Two things bound
  the delay to that traffic. Over any window longer than the stream's
  queued run, the 50 % share leaves the other nodes at least half the bus.
  A single frame of a higher node waits at most for the stream's queued
  run: 30 frames since the delta review (4.05 ms at 1 Mbit/s, 8.1 ms at
  500 kbit/s) if the stream's frames went back to back. In the firmware as
  built it waits about one stream frame (135 µs at 1 Mbit/s, 270 µs at
  500 kbit/s), because the one frame in flight leaves an idle gap after
  each frame, in which a waiting frame wins. **Closed as not urgent (delta
  review): no framing change is made.** A lower-priority identifier for
  batches would need one (the identifier map has one id per node and
  direction, and the CAN framing is part of the frozen identify surface),
  and both delays are far inside the 1 s rule. Worth asking again if the
  transmit path is ever pipelined, or when slice 4 measures whether the
  other nodes' motion traffic fits in the other half during a sweep.
* **The rates on CAN: 1600 Hz at 1 Mbit/s is the CAN rate known to fit.**
  In the drain model the firmware's CAN path, with one frame in flight,
  carries about 3700 frames/s at 1 Mbit/s and 1850 at 500 kbit/s, less
  than a stream at the 50 % share needs (4000 and 2000). The stream then
  fills the path and loses samples, every one counted and reported (the
  host's assembler finds exactly the samples the chip gave the device,
  taken or in a gap of the device's own dropping). The figures below, and
  those two frame rates, come from the simulator's CAN model, which is
  deliberately pessimistic (two frame times per frame); they are not
  measurements, and the real figures need slice 5's hardware test. Over
  120 s (after the delta review; before it in brackets, same model with
  the held datagram):

  | rate, bus | sensor nominal | sensor 10 % fast |
  |---|---|---|
  | 3200 Hz, 1 Mbit/s | 7.8 % lost (7.4 %) | 16.2 % (15.8 %) |
  | 1600 Hz, 500 kbit/s | 8.2 % (7.4 %) | 16.5 % (15.8 %) |
  | 1600 Hz, 1 Mbit/s bus drained at 500 kbit/s | 8.2 % (7.4 %) | 16.5 % (15.8 %) |
  | 1600 Hz, 1 Mbit/s | 0 | 0 |

  The fix costs about 0.4 to 0.8 points: the other messages now get their
  frames. Without the drain model (frames leave at once), 3200 Hz at
  1 Mbit/s still loses whatever a fast sensor adds above the share (33 of
  12 889 samples in 4 s at +0.7 %, the review's figure; unchanged). So
  3200 Hz is offered on CAN (user decision 4) but expected to lose samples
  until slice 5's hardware test says otherwise; 1600 Hz at 500 kbit/s is
  the same case. The device accepts both (its share check is at exactly
  50 %); the config says so in its message.

### 13.2 Flash margin (fix round 1)

Built with `DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small`.
Text / data / bss before and after fix round 1:

| image | before | after |
|---|---|---|
| CAN | 88 436 / 168 / 13 224 | 88 428 / 168 / 13 224 |
| USB (`link "usb"`) | 85 500 / 80 / 12 120 | 85 492 / 80 / 12 120 |
| eddy probe (`i2c-bus "I2C.3,I2C.4"`) | 103 896 / 168 / 14 064 | 103 888 / 168 / 14 064 |

After the delta review (ksk-dq4h): CAN 88 436 / 168 / 13 224, USB
85 500 / 80 / 12 120, eddy 103 896 / 168 / 14 064, 8 bytes of text more in
each. D1 to D3 cost nothing (with `main`'s `AccelBatch` and every other
change the CAN image is `main`'s 88 428 bytes); the 8 bytes follow the new
`SCHEMA_HASH` value: a schema change that only renames a field (no layout,
no code) gives the same +8 bytes (the CAN receive loop's stack frame grows
by 8 bytes; the constant changes the register allocation there).

The eddy image has **392 bytes left** of its 104 448-byte budget (480
before slice 3; each endpoint row costs 44 B). The bit rate the bus share
needs comes from the board through the `Accelerometers` trait. A new
`kiseki_fw_core::Config` field was tried first and cost the eddy image
124 bytes (a larger `Config` copied at start, and a layout change in the
receive loop). Against that 85 % figure an EBB36 image with both the eddy
probe and the accelerometer would not fit (slice 5's driver is estimated at
6 to 10 KiB); the user raised the EBB36 budget to 95 % (116 736 bytes) on
2026-12-06, which leaves the eddy image about 12.4 KiB (`fw/README.md`).

### 13.3 Notes for slice 4 (the measurement)

* A chip FIFO overflow loses samples before any index is given, so the
  samples after a flagged batch cannot be timed from the same line. Start
  a new fit segment, or skip what touches a flagged batch (review N2).
* The plant runs only in virtual time: a real-time `--sim` printer's
  sensor sees gravity and noise only. A measurement there must be refused,
  or end with "no response" when the signal does not rise above the noise.
  It must never fit noise and report a confident shaper (review N7).
* The plant's command is the microstep staircase sampled at 20 kHz, so its
  damper term sees a velocity jump of a whole microstep per 50 µs step.
  Before trusting amplitudes from the simulator, check that the microstep
  rate does not alias into the band at the sweep's speeds (review N3).
* Ask for a duration: the sweep plus its settling, at most 120 s. The
  stream's last batch says why it ended (`TimeLimit` is not a fault). Do
  not arm a trigger (home, probe) during a measurement: that ends the
  stream.
* The host timestamps carry a bias of about (entries per poll - 1) x the
  read time per entry: about 0.3 of a period at 1600 Hz in the simulator,
  within the stated error. It only rotates phase; if a phase is ever used,
  subtract it.
* Start each stream with `Client::accel_start` and a fresh `AccelStream`
  given the id it returned (`with_stream`). Treat `AccelEnd::NewStream` as
  an interrupted measurement.
* Measure at 1600 Hz on a 1 Mbit/s bus unless slice 5 shows more fits.
* **DECIDED (user, 2026-12-06; 13.1, section 10 item 11).** While a stream
  fills its CAN path (3200 Hz on 1 Mbit/s, 1600 Hz on 500 kbit/s in the
  simulator) any queued move on the machine, on any board, is refused with
  a clean machine fault (nothing sent, everything halts, heaters off), so
  the sweep itself cannot run at those rates. This is accepted; neither
  option (b) nor (c) is built.
* So slice 4 adds no pre-flight refusal for these rates (that would be
  option (b)): a measurement started at such a rate faults as any other
  move would, and the user guide for the measurement must say which rates
  fit on CAN and what the fault means. A slice 4 test must cover this
  fault, so that its message is the one a user sees.
* The fit holds at ±2 % rate error and over a 120 s stream with a 20 ppm
  rate drift (`kiseki-host` `accel` tests: worst error 0.43 period, stated
  bound 2.4 periods). With drift the fitted line can pass before a sample's
  true instant (by up to the bend), still inside the stated error. A step
  of the host clock model is not the fit's concern: device ticks do not
  step, and the conversion's uncertainty belongs to the clock model.

### 13.4 Notes for slice 5 (the firmware)

* Implement `Accelerometers` with `ACCEL = cfg!(...)`, hold the
  `AccelPort` in the link half's HAL, and on CAN return the image's
  `can-bitrate` from `accel_bus_bit_rate` (0 there refuses every
  rate).
* Read FIFO_STATUS and allow 33 entries (32 in the FIFO, one in the output
  register). The overflow is flagged when a poll finds the FIFO full, even
  when nothing was lost (conservative; review N1).
* Check every `kiseki_proto::adxl345` fact against the current datasheet
  revision first.
* Hardware tests to write then: the CAN throughput of a stream at 1600 and
  3200 Hz with one frame in flight, and the samples lost at 3200 Hz on
  1 Mbit/s (and 1600 Hz on 500 kbit/s) with the sensor's real rate (13.1:
  expected to lose samples; decides whether 3200 Hz is recommended on
  CAN); the stop latency on CAN with a stream running; the delay of a
  `Fault` and of a thermal report behind a stream that fills the path
  (computed: at most 3 batches, 30 frames, including the CAN path's `held`
  datagram; delta review D2); the thermal report period during such a
  stream; whether the toolhead's clock model holds during a 1600 Hz
  stream on 1 Mbit/s.
* Call `LinkCtx::flush_accel_batches` with the `ChannelOutbox`: its
  `grant_stream` is what keeps the stream to one queued batch.
* Flash: see 13.2.

## 14. As built: slice 5 (ksk-wwyf; firmware, never run on hardware)

Built: the STM32G0B1 SPI bus and the ADXL345 task, the build option and
its derivation. No hardware has read the sensor; every claim that needs it
is an hwtest (14.6). Handoff: `docs/handoff/ksk-2xzs-slice5.md`.

### 14.1 What and where

* **Task** (`fw/kiseki-fw-support`, `adxl345` pure, `adxl345_task` async
  over `embedded_hal_async::spi::SpiDevice`, host-tested on embassy-time's
  mock driver; since ksk-bthe the task is the chip-independent
  `accel_task` and `adxl345::Adxl345` its chip description, section 17). It drives fw-core's `accel` module exactly as the
  simulator's task does (13: `take_accel_job` / `finish_accel_job`,
  `accel_run`, `accel_push` with the read tick and `left`, `accel_event`):
  * at boot one write puts the chip into standby;
  * configuration: DEVID (0xE5; 0x00 or 0xFF is `NoChip`, nothing drives
    MISO; another value `WrongChip`), then POWER_CTL 0 (standby),
    INT_ENABLE 0, BW_RATE, DATA_FORMAT (full resolution, 4-wire, right
    justified), FIFO_CTL bypass (empties the FIFO); BW_RATE and DATA_FORMAT
    read back (a mismatch is `Bus`: a chip that did not take the writes).
    The chip stays in standby;
  * stream start (a new `AccelRun::run`): the run's whole configuration
    again (the chip may have reset since the job and be back at 100 Hz,
    10-bit, ±2 g): the configuration writes above, stream mode, Measure;
    then INT_ENABLE, BW_RATE, DATA_FORMAT, FIFO_CTL and POWER_CTL read back
    (a mismatch ends the stream as `NotConfigured`); then a poll every 8 nominal sample periods (as the simulator):
    FIFO_STATUS, then each counted entry in one 7-byte multiple-byte read
    (DATAX0..DATAZ1), pushed with the tick read before its transfer and
    `left` = the entries the status counted after it. A status of 32 or
    more reports `Overflow` first (conservative, 13.4);
  * stream end (fw-core's stop rules; the task only follows `accel_run`):
    one standby write; idle costs no bus traffic, the task looks for work
    every 1 ms;
  * faults: a failed or timed-out transfer (1 ms bound each), or a
    FIFO_STATUS no chip sends (bit 6 set, more than 33 entries: a floating
    or stuck-high MISO) report `Bus`; fewer than 16 samples (half the
    configured rate) in 4 polls make the task check the chip: DEVID wrong
    is `Bus`, POWER_CTL or BW_RATE not as written (a chip that reset) is
    `NotConfigured`, else `Bus`. A reset during a stream is so reported
    within 8 poll periods (80 / 40 / 20 ms at 800 / 1600 / 3200 Hz),
    whether the chip then delivers nothing or samples at 100 Hz. fw-core
    ends the stream on either; the task then waits for its next poll time,
    never retrying the bus in a loop.
* **Chip crate** (`fw/kiseki-fw-stm32`): `spi_bus.rs` (embassy async SPI
  master, mode 3, 4 MHz, DMA1 CH4/CH5, CS as a push-pull GPIO raised by a
  drop guard), `adxl345.rs` (since ksk-bthe `accel.rs`; the hand-off under the link lock, site
  `other`), `BoardLink` implements `Accelerometers` under
  `cfg(accelerometer)` (`AccelPort` in a static, `accel_bus_bit_rate` the
  image's `can-bitrate` on CAN, 0 on USB), the batch flush in
  `link_work` with the `ChannelOutbox` (its `grant_stream` keeps the
  stream to one queued batch). Pins, DMA, sizes, timing: `fw/README.md`
  "Accelerometer".
* **Build option** (decision 5): `accelerometer "<board" accelerometer
  resource>` (`accelerometer` in an options file), checked by build.rs
  (`kind="adxl345"`, a board `spi-bus` a G0B1 SPI serves; G0 only).
  `kiseki-config::firmware_options::derive` sets it for the device whose
  `accelerometer` node it is, and for no other device; a device without one
  gets no option, so its build hash is unchanged. An accelerometer on an
  H723 or RP2040 device is refused (`derive` and both build scripts) with
  "the accelerometer is read by the STM32G0 firmware only so far" (since
  ksk-iwoq "... STM32G0 and STM32F103 ...": section 18). The
  firmware view now reads `accelerometer` nodes (`FirmwareView::accelerometers`).
  Board mode takes `--config-node 'accelerometer "a" from="main:ADXL345"'`.
* **As built: declared bus** (ksk-kery, user decision 2026-12-08; replaces
  the build option above): an image opens an SPI bus only when the printer
  config declares it, so the sensor's bus is declared and named:
  `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead"
  from="tool:ADXL345" bus="accel"` (`bus=` required; the declared bus must
  be the board bus the resource is on, by `from=`, on its device, and not
  the bus of the board's SPI drivers). The declaration is the device's
  `spi-bus` build option (`spi-bus "SPI2"`); the `accelerometer` node
  gives `accelerometer "ADXL345"`, the resource and no bus detail.
  build.rs builds the same ADXL345 task as before only with the latter, and
  only on its bus (`kiseki_fw_support::tables::spi_bus_accelerometer`); the
  bus alone is opened and not read. One SPI bus per image: drivers and an accelerometer
  on one device are refused (bean ksk-lcxp). The EBB36 image with the
  sensor is the same code as before (114 492 B text with the eddy probe as
  well); its build hash changed (option text). Board mode:
  `--config-node 'spi-bus "accel" from="main:SPI2"' --config-node
  'accelerometer "a" from="main:ADXL345" bus="accel"'`.
* **Trident config**: left without the `accelerometer` node. Declaring it
  would put the plant and the simulated sensor into every Trident
  simulator test (and their recorded results); slice 4, which needs it for
  the measurement, or the user adds it. The option is exercised through
  board mode instead (AGENTS.md "Checks").

### 14.2 Datasheet facts the driver uses (ADXL345 Rev. 0 only)

The current revision could not be fetched (the vendor's server reset the
connection, then timed out, 2026-12-06). Every fact below is from **Rev. 0
alone**; the driver decisions resting on each are named.

| fact | Rev. 0 | driver decision |
|---|---|---|
| 4-wire SPI, at most 5 MHz, CPOL = 1, CPHA = 1 | p. 8 "SPI", Table 9 p. 8 | mode 3, 4 MHz |
| first byte: bit 7 R/W, bit 6 MB, bits 5:0 address; 1 = read only by the figures' order | Figures 5 to 7 p. 9 | read = 0x80, multi-byte = 0x40 |
| CS low for a transfer; > 1.6 MHz CS must go high between FIFO reads; tCS,DIS 250 ns | p. 8, p. 13, Table 9 | one transaction per entry, CS high between |
| at least 5 µs from the end of a data read to the next FIFO or FIFO_STATUS read | p. 13 "Retrieving Data from FIFO" | 6 µs timer gap |
| a single-byte data read loses the rest of the entry; read all axes in one burst | p. 13, p. 18 | one 7-byte read per entry |
| DEVID 0xE5 | Table 16 p. 14 | identification |
| powers up in standby; configure in standby, then Measure (POWER_CTL bit 3) | p. 6 "Power Sequencing", p. 16 | config writes in standby; standby when idle |
| turn-on about `1/rate + 1.1 ms` | Table 1 note 5 p. 3 | first poll one poll period after Measure; stall check: under 16 samples in 4 polls |
| BW_RATE codes 0xD/0xE/0xF, LOW_POWER bit 4 (higher noise) | Table 6 p. 6, p. 16 | LOW_POWER 0 |
| DATA_FORMAT: SPI bit 6 (0 = 4-wire), FULL_RES bit 3, Justify bit 2, range bits 1:0 | p. 17, Table 18 | 0x08 to 0x0B |
| FIFO_CTL stream mode 0b10 in bits 7:6; bypass clears the FIFO | Table 19 p. 18, p. 13 | start: bypass (in the configuration writes), then stream |
| FIFO_STATUS entries bits 5:0, bit 6 reads 0; at most 33 entries available (32 + the output filter) | p. 18 | a status of more than 33 or with bit 6 set is `Bus` |
| Overrun set "when FIFO is filled" in stream mode | p. 12 | overflow reported when the status is 32 or more |
| INT_ENABLE 0 turns every interrupt output off | p. 17 | written 0; INT pins unused |

Still not in Rev. 0 (unchanged from 13): the output data rate's
tolerance, the noise above 100 Hz, what the chip outputs beyond full
scale. The driver does not depend on them (the host fits the rate; the
data is passed on raw).

### 14.3 Timing

The task runs in thread mode (joined with the eddy probe task); nothing of
it runs in or delays the motion interrupt beyond the two instructions of
the flush-slot wake-up an eddy image already has (`fw/README.md`). Per
poll: 2 + 7 n bytes at 4 MHz (n <= 33) with a 6 µs gap per entry, about
0.17 ms of bus time for 8 entries, 0.7 ms for a full FIFO, plus embassy's
per-transfer set-up (unmeasured).

**Timestamp jitter added.** A `left == 0` read's tick lags its sample by
less than one sample period plus the earlier entries of its poll (about
`(n - 1) x (14 + 6 + set-up) µs`, roughly 0.15 to 0.3 ms for 8 entries).
The host's fit moves its line down to the earliest read and states one
period plus the residual spread as its error (13); the constant part only
rotates phase. That estimate assumes nothing else runs between two entry
reads. The task awaits the pop-gap timer there, so other thread-mode work
(a request, the CAN loops, the eddy task) can run in between, and the
`left == 0` tick then lags by that too; the code gives no bound on it.
What bounds the harm is the host fit, which drops reads more than two
nominal periods above its line: late reads cost fit points, not accuracy.
In the host assembler's terms (about 1.25 ms with the clock model's share,
13) it stays inside at 1600 and 3200 Hz by this estimate; the hwtests
measure it.

### 14.4 Sizes (EBB36, 95 % budget 116 736 bytes)

| image | without | with the accelerometer | left |
|---|---|---|---|
| CAN | 88 740 | 99 684 (+10 944) | 17 052 |
| USB | 85 732 | 97 380 (+11 648) | 19 356 |
| CAN + eddy probe | 104 136 | 114 420 (+10 284), at `9393620a` before the rebase | 2 136 bytes left (114 600 of 116 736) when slice 5 landed |

(text + data, `DEFMT_LOG=off ... cargo build-small`, 2026-12-07, built in
one directory; the `cargo build-fw` images are 99 684 and 114 420; the columns "without" and "with" were measured at `9393620a`, before slice 5's rebase.) The estimate
of section 6 (6 to 10 KiB) was low by about 0.9 KiB on the CAN image. The
images without the option are byte for byte those of the base, built in the
same directory.

### 14.5 Deviations from 3.1 and 3.3

* The proposal's "one 7-byte transaction per entry" is kept; the status is
  one more 2-byte transaction per poll. INT_SOURCE is not read: a full FIFO
  stands for the Overrun bit (same condition, Rev. 0 p. 12).
* Added: the read-back of BW_RATE and DATA_FORMAT at configuration, the
  re-configuration and read-back at every stream start, the stall check,
  the boot standby write.
* The option's value is the board resource only (not `spi-bus`/`cs` pins):
  no board without a declared accelerometer is supported yet.

### 14.6 Hardware tests

Listed in `docs/handoff/ksk-2xzs-slice5.md` with their numbers: DEVID,
gravity and noise; rate, loss and CAN load at 1600 and 3200 Hz over CAN;
what waits ahead of a fault and of a thermal report; the toolhead's clock
model during a stream; tick cost with the task running; the two images'
size and boot.

## 15. As built: slice 4 (ksk-wrp4, simulator only)

The excitation generator, the measurement run, the daemon methods and the
CLI words. Nothing has run on hardware; the firmware that reads the
accelerometer is slice 5 (section 14), never run on hardware either. Where
this section differs from 3.5, 3.8, 4 or 5, this section describes the code.

Fix round 1 (review `ksk-wrp4-review.md`) changed: the CLI word works
(ksk-bc92); the pre-flight covers a stop begun at any moment; the stop's
velocity zeroing never exceeds its acceleration limit; the machine leaving
Ready during the run ends it at once; the planner forgets its tail when the
excitation runs; `resonance.check` contacts the sensor; `resonance.apply`
takes the latest run only; kept results end with the machine; the messages
listed under "Exit paths". This section describes the code after it.

### Where the generator sits

| piece | what it does |
|---|---|
| `kiseki-machine/src/excite.rs` | pure: the schedule (a list of knots), the bounds (`preflight`) and the emission (`emit_interval`) |
| `MotorGen::add_cubic` (`trajectory.rs`) | takes one exact cubic per piece, merging and fit off, anchored like every segment |
| `queue.rs` (`ExciteSource`, `step_excite`, `commit_excite`) | the excitation as the print-time queue's exclusive source, committed in whole knot intervals up to the 250 ms horizon |
| `measure.rs` (`resonance_check`, `resonance_measure`) | pre-flight, accelerometer stream, run, recording, analysis |

The excitation feeds the per-motor segment generators directly. It does
**not** pass through lookahead or the shaping stage: the shapers are never
read or written, on any path. Streaming, credit, the host mirror with its
position check at the end of the run, and the halt paths are those of any
run. A motor that the axis does not move holds through the ordinary merged
path.

The run: pre-flight; configure the ADXL345 (±16 g; the device checks its
chip id) and start a stream of
sweep + 1 s + 5 s (at most 120 s); 1 s at rest; the excitation; 100 ms for
the last batches; stop the stream; one timing fit per stretch between chip
FIFO overflows (`AccelStream::fit_range`; the flagged batch is dropped);
the alignment check; `resonance::analyse`. The commanded signal given to
the analysis is the analytic schedule as executed (a stop included).

The state, the measured axis' homing, a requested halt and an abort are
checked again when the excitation is installed, under the lock that
installs it, and every 50 ms poll of the rest and of the sweep ends the run
at once if the machine left Ready (fault, emergency halt, motors disabled
by a direct caller, shutdown): within one poll of the change (seen 2 to
5 ms on the simulator), with what happened and whether anything moved; the
exclusive flag is cleared on every return. No wait of the run is
unbounded: the polls are capped at the schedule plus 30 s, the device
round trips have their own time limits.

When the excitation is installed the planner forgets its tail (the last
move, where the next one starts): the next ordinary move plans from where
the excitation leaves the motors. Before fix round 1 a stop that left the
head displaced, after a move queued before the measurement, gave the next
move a first segment that jumped by the stop's travel (a segment-generation
fault; `the_next_move_after_a_stop_plans_from_the_motors`,
`a_move_sent_during_a_measurement_runs_after_it`). The machine's position,
the planner's start and the devices agree after any stop (to the closing
segment's rounding, below 10⁻³ microstep), asserted at every phase of the
stop tests below.

### The waveform

* The acceleration is a chirped triangle wave: linear between knots at the
  half periods of a chirp of 2 Hz/s. Each half period is one cubic, cut
  into equal pieces of at most 20 ms.
* Even knots carry `env · a(f)`, with `a(f) = min(max(75 f, min(1000,
  a_cap)), a_cap)` and `env` ramping from and to 0 over 6 half periods.
  Each odd knot is the mean of its two even neighbours, weighted by the
  half-period lengths. So the velocity is exactly 0 at every even knot.
* **1 s at rest** under the running stream comes before the sweep.
* **Closing:** four linear pieces end at velocity 0 and displacement 0:
  the axis is back at its start (tested on the motor positions).
* **Drift during the sweep:** the head does not oscillate about the start.
  On the default 5 to 130 Hz sweep at 6000 mm/s² it stays between −2.60 mm
  and 0 mm of the start (the ramp-up at 5 Hz leaves the offset), peak
  velocity 22.8 mm/s, 62.7 s. A 20 to 70 Hz sweep stays within −0.42 mm.
* **The stop** (`stop_after`, from the first knot not yet committed): the
  amplitude goes to 0 over one period at the local frequency (knots
  `a_k, −a_k/2, 0`: the velocity changes by exactly 0), then two pieces
  `0 → A → 0` of length `t = max(25 ms, τ, |v_k| / lim)`, `A = −v_k / t`,
  zero the velocity, with `lim = min(1000, a_cap) / 2`. So the stop's
  acceleration never exceeds `max(|a_k|, lim) ≤ a_cap` from any knot
  (before fix round 1, `t` stopped growing at 1 s, so a very low cap could
  have been exceeded; not reachable with the committed configs). From a
  knot of the ramp-up the velocity `v_k` is not 0, and the stop travels
  further than the sweep: `2 v_k τ + a_k τ² / 3 + v_k t` beyond the knot,
  with a peak velocity up to `|v_k| + |a_k| τ / 3` (4/3 of the sweep's
  `M τ / 4` in the steady part). On the default sweep: **−5.013 mm and
  30.45 mm/s** (the sweep alone −2.602 mm, 22.76 mm/s), from the knot
  0.46 s into the ramp-up (5.9 Hz). The longest tail after its knot is 0.40 s (at 5
  Hz; 0.06 s at 150 Hz). An abort on the simulator 0.3 s into the sweep
  (`a_stop_in_the_ramp_up_and_low_band_stays_inside_the_checked_travel`)
  left the head at −5.012 mm, the computed worst case.
* **Error against the ideal:** under 3·10⁻⁴ µstep for the executed
  segments at the committed X/Y resolutions (seen 1.3·10⁻⁴ at 80
  microsteps/mm), under 10⁻³ beyond them (9.2·10⁻⁴ at 3200/mm), and the end
  position within 10⁻³ µstep of its target
  (`emitted_segments_follow_the_ideal_within_the_rounding_bound`,
  `the_extremes_fit_the_wire_and_the_mirror_is_bit_exact`).

### Bounds

All are checked by `preflight` (and `resonance_plan`) before anything is
sent, on the whole schedule **and on the stop begun at every one of its
knots** (`Schedule::stop_bounds`: each tail computed on its own from its
knot, O(1) per knot). A stop request is applied from a knot (the first not
yet committed), so this covers a stop requested at any instant. Velocity,
acceleration, travel and segment rate in the table are the worst case of
the two; `resonance.check` reports them (travel and peak velocity "a stop
at any moment included"). `every_stop_stays_inside_the_preflight_figures`
checks this independently: the stop built from every knot of the ramp-up
and the first second, every third knot elsewhere and every knot of the last
lobes and the closing, sampled every 0.2 ms, for six bands and caps (5 to
130 Hz at 6000 and 300, 5 to 30 at 50 000, 100 to 150 at 50 000, 20 to 70
at 3000, 5 to 40 at 60); the three `..._stays_inside_the_checked_travel`
tests abort the simulated printer at the rest, the first lobes, 10 and 30
Hz, the top of a band, its last lobes and its closing, and sample the
devices' toolhead every millisecond.

Margins: the figures are exact and the executed position is within
10⁻³ microstep of them, so velocity, acceleration and the stepper's
`max-accel` are checked without a margin, as the planner checks ordinary
moves. The step rate keeps the planner's 0.995 (`STEP_MARGIN`): it covers
the wire's rounding and the estimate of the device's clock rate, which
apply to steps per tick and not to mm/s. The travel keeps 1 mm (below).

| bound | figure and enforcement | test |
|---|---|---|
| acceleration | `|a| ≤ a_cap` by construction; a peak above the cap is refused as a bug. `a_cap` = `resonance-test max-accel` (default the kinematics `max-accel`), or the run's lower `max_accel` | `the_acceleration_law_is_defined_for_every_cap`, `excitation_runs_at_its_frequency` (executed peak ≤ 6000 + 0.1 %) |
| stepper `max-accel` | the motor's share of the peak (sweep and stops) must not exceed it (no margin) | `every_bound_refuses_before_moving` |
| minimum movement | one half period at the top of the band, `a(f_max) / (24 f_max²)`, at least one microstep of the coarsest moving motor. Ender figures (500 mm/s², 80 µsteps/mm): refused, "above 40.8 Hz … at least 5070 mm/s² … or measure up to 40 Hz"; 6000 gives 1.18 µsteps. Trident figures (3000, 160): 1.18, accepted | `the_minimum_amplitude_refuses_the_ender_defaults` (unit test on those figures; no simulated Ender has a sensor) |
| velocity | exact peak of the sweep and of every stop (30.45 mm/s on the default sweep) ≤ min(kinematics, axis `max-velocity`) (no margin); a printer whose limit sits between the sweep's 22.76 and the stop's 30.45 mm/s is now refused. The low end of the sweep sets this figure (it is the same at every cap from 1000 mm/s² up), so the refusal names the lowest whole starting frequency that fits ("start the sweep at 7 Hz or higher" for a limit of 25 mm/s), or, if none does, the limit the band needs | `every_bound_refuses_before_moving`, `the_stop_is_checked_against_the_limits`, `the_refusals_name_a_remedy_that_works`, daemon `the_velocity_refusal_names_a_frequency_that_passes` |
| step rate | ≤ 0.995 (`STEP_MARGIN`) of the device's cap × tick rate, at the peak velocity above. The cap (at most 120 steps per tick) is below the wire's 127 microsteps per sample, so a rate the check passes is one the wire carries | `every_bound_refuses_before_moving`, `the_extremes_fit_the_wire_and_the_mirror_is_bit_exact` (25 600/mm refused here) |
| travel | exact extent of the sweep and of every stop (−5.013 to 0 mm on the default sweep) + 1 mm (`TRAVEL_MARGIN`) inside the axis limits, from where the toolhead is. The margin is for the head itself, which rings about the motors at a resonance by up to the commanded lobe times `1 / (2ζ)` (0.04 mm × 17 = 0.7 mm at 48 Hz, 3600 mm/s², ζ 0.03); a stop's end rounding is at most half a microstep. The refusal says how far to move ("move X at least 2.02 mm towards its maximum first (to 6.02 or above)" from X = 4 on the default sweep; rounded so that going there passes), or that the axis is too short, with the lowest starting frequency that fits or the travel the band needs | `every_bound_refuses_before_moving`, `the_stop_is_checked_against_the_limits`, `excitation_limits_checked_before_moving` (X = 1) |
| frequency | `5 ≤ f_min < f_max ≤ min(150, sample-rate / 4)`; a run may only narrow the config's `frequency-range` | `every_bound_refuses_before_moving`, `excitation_limits_checked_before_moving`; the executed frequency is within 0.5 % of the chirp at 10, 40, 100 and 130 Hz |
| segment rate | the most pieces starting in any 100 ms, of the sweep and of every stop with the sweep's pieces before it (no stop exceeded the sweep's own figure on the tested bands), at most `2 f + 50` per second: 260/s at 130 Hz, 300/s at 150 Hz, against 384 (0.6 × 64 / 0.1 s, and the link model less the stream's share on a shared CAN bus). 38.4 queued segments are then 148 ms and 128 ms | `segment_rate_is_max_2f_50`; end to end, `min_buffered ≥ 0.1` and no time below the guarantee over the full sweep |
| stream length | sweep + 6 s ≤ 120 s | not tested (no allowed band reaches it) |
| alignment | after the sweep: the stream fit's error plus the sensor's and the motors' clock uncertainty must be under 3 ms (`ALIGN_MAX_MS`), else no result. Seen on normal simulator runs: 1.45 to 1.7 ms here, from 0.8 ms in the builder's runs. See "Alignment: a delay, not a drift" below for what it guards | `the_result_is_insensitive_to_the_alignment_bound` (samples shifted ±3 ms leave the mode within 3 %), `a_rate_that_fills_the_can_path_ends_with_the_remedy`, `the_alignment_error_is_a_delay_at_the_rates_that_fit` |
| lost samples | during the sweep, index gaps plus 8 per FIFO overflow above 1 % of the sweep's samples stop the excitation; after it, the analysis refuses above 1 % (counting what overflows lost from the time between stretches). The early stop counts 8 per overflow, not the time an overflow lost, so long chip stalls (two of 200 ms in the review) are refused only after the sweep | `a_rate_that_fills_the_can_path_ends_with_the_remedy`, `dropped_samples` |
| fixed point | every segment of the sweep and of the worst stop valid on the wire, and the device's tick-by-tick evaluator equal to the host mirror at every sample, at `resonance-test max-accel` 50 000 (the config maximum), 5 to 150 Hz, 80 and 3200 microsteps/mm (the coarsest X/Y and the finest combination of the committed configs: 16 microsteps on 40 mm, 64 on a 4 mm lead), Cartesian X and CoreXY Y (motors of both signs); 25 600/mm is refused by the step rate. Largest d1 3.6 microsteps per sample in the sweep, 4.8 in a stop | `the_extremes_fit_the_wire_and_the_mirror_is_bit_exact` |

The CAN link model is only in the pre-flight's figure: no simulated printer
drives X/Y over CAN.

### Deviations from the design

| design | as built | reason |
|---|---|---|
| stop: at most 550 ms of motion at 5 Hz, 262 ms at 130 Hz | **0.75 s at 5 Hz, 0.31 s at 130 Hz**: the 250 ms horizon, the half period under way, one period of ramp-down, then two pieces of `max(τ, 25 ms, |v|/lim)` (the third term never decides on the tested bands: the longest tail is 0.40 s at 5 Hz) | the stop also brings the velocity to zero |
| the stop within the sweep's own travel ("one lobe more") | up to 2.41 mm more and 1.34 × the velocity, from a knot of the ramp-up; checked by the pre-flight | the ramp-up's knots are not at rest |
| segment rate `max(2 f, 50)` | at most `2 f + 50`; the pre-flight uses the schedule's exact figure | a half period longer than 20 ms is a whole number of pieces |
| every knot at `M_k` | odd knots are the weighted mean of the even ones | with plain `M_k` the amplitude ramp left a constant velocity and the head drifted (the builder measured about 48 mm over the sweep) |
| `close_at_rest`, then `move_to` back | four pieces ending exactly at the start | no second move |
| rounding below 8.3·10⁻⁴ µstep | below 3·10⁻⁴ µstep at the committed X/Y resolutions, below 10⁻³ at 3200/mm | pieces are short |
| velocity and step rate "less 5 %" | step rate 0.5 % below the cap (the planner's `STEP_MARGIN`); velocity and stepper `max-accel` without a margin | the planner's margin |
| start at the centre of the axis by default | starts where the toolhead is; refused if too close to an end | the smaller option |
| machine homed | only the measured axis must be homed | |
| `resonance.check {accel?}`: stream 1 s, report chip id, rate, noise, gravity | `resonance.check {axis, …}` is the pre-flight and the sensor's configuration (one round trip: the device checks the chip id and sets rate and range; no stream, no motion): a missing, unplugged or absent sensor is refused, and the output names the chip id. Gravity and noise are not measured | the cheapest real check the host client offers without a stream |
| `machine.abort`: the axis returns to its start | it rests where the stop left it (position kept and reported) | no further motion after a stop |
| after a daemon restart "the log says it was interrupted" | nothing is logged | the new daemon cannot know |
| config comment with a date | `// measured, …` without one | |
| section 5 tests | `excitation_limits_checked_before_moving`'s Ender case is a unit test; `rotated_sensor_and_rate_error` is inside `measure_finds_two_axis_modes`; no bed-slinger test (the plant has no sensor attachment) | simulator limits |

### Exit paths

"Stream" is the accelerometer stream. On every return of the run the host
sends a stream stop (best effort) and releases the exclusive flag; if the
request does not arrive the device ends the stream at its own time limit.

| event | motion that remains | stream | the user is told | machine afterwards |
|---|---|---|---|---|
| success | the sweep ends at its start | stopped | the result | Ready, homed, position as before, shapers unchanged |
| `machine.abort` during the 1 s at rest | none | stopped | "aborted before the excitation started; nothing moved" | Ready |
| `machine.abort` during the sweep | the stop: ≤ 0.75 s at 5 Hz, ≤ 0.31 s at 130 Hz, within the travel and velocity the pre-flight checked | stopped | "aborted; the excitation stopped at N Hz and is at rest ±x mm from where it started (position kept, no result)" | Ready, homed, no fault; the next move plans from there |
| any stop request (abort, sensor, lost samples) after the whole sweep was committed (its last ~0.25 s, or the closing) | none different: the sweep and its closing run to their end | stopped | "<reason>, after the sweep had completed: the excitation ran to its end and the head is back where it started (position kept, no result)"; the recording is not analysed | Ready |
| emergency stop | none: devices halt | ended by the device on the halt | a fault: "the machine faulted during the measurement (during the sweep): …", or "(before the excitation started; nothing moved)" during the rest | Faulted; `recover` |
| a device or machine fault | none: the machine faults as for any motion | ended by the halt | the same, with the CAN remedy when the rate is above the known fit, during the rest as during the sweep | Faulted |
| motors disabled by a direct caller of the machine layer, or shutdown (not reachable through the daemon, which queues them behind the measurement) | none: the motion thread drops the excitation on a machine that is not Ready | stopped | "the machine left Ready during the measurement (…): it is configured (motors released); the run ended and nothing more moves (no result)", within one 50 ms poll | as left |
| sensor bus error, or the stream ends on its own (time limit, trigger armed, not configured, another stream) | the stop | stopped or already ended | that reason, then "; the excitation stopped at …" | Ready |
| sensor silent 500 ms | the stop, after the 500 ms | stopped | "the accelerometer sent nothing for 500 ms (check its cable); …" | Ready |
| lost samples above 1 % | the stop | stopped | "too many lost samples (n, more than 1 % of the sweep): lower the sample-rate or check the link" (plus the CAN remedy), then "; the excitation stopped at …" | Ready |
| stuck, random or motionless sensor | the sweep runs to its end | stopped | the analysis's refusal | Ready |
| host loss (daemon killed, links gone) | the device queues run dry: 0.2 s on the simulator (not the 5 s host-loss timeout) | ends at the host-loss timeout, else at its time limit | nothing (there is no host) | the devices halt at the timeout |
| client disconnects | unchanged: the daemon owns the run | unchanged | the result is kept for `resonance.last` | as for success |
| daemon restart | as host loss | as host loss | nothing is kept or resumed | a new session |

A stop request after the whole sweep was committed discards a complete
recording rather than analysing it: the simpler of the two choices (the
reason stands: an abort is the user's, a stream end or loss may have
spoiled the data), and the message says what is true.

**The daemon and other commands.** The daemon runs one queued command at a
time, so a motion command sent during a measurement (`gcode.run`,
`machine.home`, a `job.start` queued before the measurement began, …)
waits in its command queue and runs when the measurement has ended, an
abort included, from where the measurement left the head; only a
`job.start` sent while the measurement runs is refused. `queue.clear` drops
the waiting commands, an `estop` cancels them. A `machine.abort` is the
running measurement's: the daemon clears the machine's abort flag when the
measurement returns (`an_aborted_measurement_leaves_no_abort_behind`).
Without that clear the flag stays raised until an operation that starts
afresh drops it (a move or dwell from rest, homing, probing, enable, a heat
wait, a measurement, a job), so moves are not affected; but a console or
batch `TEMPERATURE_WAIT` sent before any of those is refused ("wait for …
aborted; every heater turned off") and turns the heaters off. A second
`machine.abort`, sent when a command queued behind the measurement is
already running, is that command's: a waiting `G4` ends at once, as
intended. Direct callers of the machine layer get
the refusals of the exclusive flag (`a_measurement_is_exclusive`).

### Decision 11 as built

The queue's "clock model too poor" fault **cannot be reached inside a
measurement on the simulator**. The sweep is one queue run that starts 1 s
into the stream, before the clock model has degraded, and the queue checks
the model only when a run starts. At a rate that fills the CAN path (3200
Hz on 1 Mbit/s) the run therefore starts, and then is refused: by lost
samples during the sweep, or after it by the alignment limit or by the
analysis (a sensor 8 % slow once read as a scale error of 1.86 before the
alignment limit existed). Every refusal of the lost-sample stop and every
refusal after the sweep, and a fault seen during the sweep, ends with:

> the accelerometer stream at 3200 Hz is more than device `tool`'s 1000
> kbit/s CAN bus is known to carry: it fills the bus, so samples are lost
> or arrive too late to be lined up with the motion; set resonance-test
> sample-rate to 1600 (the highest rate known to fit a 1000 kbit/s bus)

`a_rate_that_fills_the_can_path_ends_with_the_remedy` holds the two refusal
ends and a fault (an emergency stop); `the_known_can_rate_measures` holds
1600 Hz. **The path through the queue's clock fault inside a measurement is
untested.** The rate the remedy names is the highest of 3200, 1600 and 800
whose share of the bus's bit rate fits the known share (25 %): 800 on a
500 kbit/s bus (`the_can_remedy_names_the_rate_that_fits_the_bus`); when
none fits it says to use a faster bus or USB.

### Alignment: a delay, not a drift

`the_alignment_error_is_a_delay_at_the_rates_that_fit` compares the host's
time of every analysed sample with the simulated chip's true instant:

| rate, bus, sensor | error across the sweep | computed bound | result |
|---|---|---|---|
| 1600 Hz, 1 Mbit/s, +0.7 % | 0.42 ms, varying by 0.011 ms | 1.51 ms | measured |
| 800 Hz, 500 kbit/s, +0.7 % | 0.68 ms, varying by 0.017 ms | 2.65 ms | measured |
| 3200 Hz, 1 Mbit/s, −8 % (fills the path) | 2.3 ms at the start to 2.8 ms at the end | 5.6 ms | refused by `ALIGN_MAX_MS` |

At the rates that fit, the error is a pure delay, which the analysis's
delay term absorbs (±10 ms). In the filling case a drift appears (0.5 ms
over the sweep, 13° at 70 Hz) while the clock model's own uncertainty puts
the bound at 5.6 ms. So the 3 ms limit applies to the bound the host can
vouch for, not to a measured error: it refuses a run whose clock model
cannot vouch for its timing, before such a drift could bias the fit.

### Microsteps and the ringing a shaper cannot remove

On the simulated plant the microstep staircase itself rings the 48 Hz mode:
at 16 microsteps about 1.5 µm rms whatever the shaper, which is 0.27 of the
unshaped ringing of the test move (X 20 mm at 200 mm/s).

| command given to the plant | ringing left, as a fraction of unshaped |
|---|---|
| smooth (continuous) | 0.0000 |
| through the whole machine, 16 microsteps | 0.270 |
| 64 microsteps | 0.074 |
| 256 microsteps | 0.018 |

(These four are the builder's scratch experiment, ksk-qtza; no test holds
the first three.)
So the shaping code, the analysis and the plant are consistent, and
`suggestion_reduces_ringing` runs its belts at 256 microsteps: 0.017
measured, 0.002 predicted, 0.070 worst case.

This is a property of the **simulated** plant driven by ideal position
steps. The predicted remaining vibration is for the commanded motion and
does not include a floor from step granularity. On the simulated plant
that floor was about 27 % of a small move's ringing at 16 microsteps (7 %
at 64, 2 % at 256). Whether real motors show it is not known: hwtest 310
measures it.

### A band that does not contain the mode

On the simulated 48 Hz plant a 20 to 40 Hz sweep is refused with "measured
scale is 1.26 times what the fitted resonance explains (accepted 0.8 to
1.25): check the accelerometer's range setting". Nothing is wrong with the
range setting: no mode is in the band, and the plant's real gain at 20 to
23 Hz is taken for a scale error (slice 2's code; bean ksk-9mu5). The
trigger is narrowing the band to below the mode. Bands that contain the
mode are not affected.

### API

| method | parameters | result |
|---|---|---|
| `resonance.check` (queued) | `{axis: "x"\|"y", accel?, f_min?, f_max?, max_accel?}` (unknown fields refused) | `axis, accel, device, sample_rate, band, max_accel, peak_velocity, travel, start, duration_s, segment_rate, segment_capacity, min_lobe_usteps, stream_s, chip_id?` (peak velocity and travel include a stop at any moment) |
| `resonance.measure` (queued; `machine.abort` ends it) | the same | `axis, t_s, check, modes, candidates, suggested, flagged, unresolved, tolerance, config_text, direction, gain, scale, samples, lost, overflows, alignment_ms, plot, output` |
| `resonance.last` (read) | none | `{x, y}`, each `{result?, error?, cleared}` |
| `resonance.apply` (queued) | `{axis, shaper?}`: `zv`, `mzv` or `zvd` of the last result, default the suggested one | `{axis, shaper, output}` |

* **Progress** events (`resonance`): the pre-flight figures, one line per
  10 Hz, "analysing N samples (n lost)", and "ended: …" for a run that
  started and gave no result.
* **`resonance.last`** keeps, per axis, the last result and the refusal of
  a later run, in memory. A pre-flight refusal is not kept. A config
  reload that changes the config, a reconnect, any bring-up of a new
  machine and a daemon restart clear them (an unchanged reload keeps
  them). An axis whose results were cleared with its machine says
  `cleared`, so `resonance last` and `apply` tell "cleared by a config
  reload or reconnect: measure again" from "no measurement since the daemon
  started".
* **`resonance.apply`** is its own method (not `gcode.run
  SET_INPUT_SHAPER`). It takes the latest run of the axis: if that run gave
  no result (refused after the sweep, stopped, faulted) apply is refused
  and says so, without falling back to an older result. An unresolved
  result (no figure backs it) is refused, the config line being left for
  the user to judge and paste by hand (`resonance last`). A flagged but
  resolved result (no candidate reaches the 10 % target; the best is
  suggested) is applied, and the reply says it is above the target with
  its predicted and worst figures. The shaper lasts until the session ends
  (restart, reload, reconnect), apply is refused during a job and never
  writes the config.
* **Jobs.** `resonance.measure` and `.apply` are refused while a job
  prints or is paused (`state`), as is `.check` by the general rule for
  queued methods. `job.start` is **refused**, not queued, while a
  measurement runs: "job.start: a resonance measurement is running
  (machine.abort ends it)".
* **Other queued methods** (`gcode.run`, `machine.home`, …) sent during a
  measurement are **not refused by the daemon**: they wait in its command
  queue and run when the measurement has ended, an abort included, from
  where it left the head (`a_move_sent_during_a_measurement_runs_after_it`;
  `queue.clear` drops them). A `job.start` queued before the measurement
  began also runs after it. The refusals of the exclusive flag are seen
  only by direct callers of the machine layer
  ([host-architecture.md](host-architecture.md), "Resonance excitation").
* There is **no state-document field**: a running measurement shows as the
  queue's running command (`queue.running`).

### CLI

`kiseki-cli resonance check|measure X|Y [--from HZ] [--to HZ] [--max-accel
MM/S2] [--accel NAME]`, `resonance last [X|Y]`, `resonance apply X|Y
[zv|mzv|zvd]`, in the console as well (the lower-case word is the client
command; `RESONANCE …` is G-code and is refused like any unknown command,
so no G-code file or macro starts a measurement). The examples are the
daemon's own strings from simulator runs
(`configs/sim/corexy-accel-ebb36.kdl`), which these commands print as they
are.

`resonance check x`:

```text
X: sweep 5 to 130 Hz in 62.7 s at up to 6000 mm/s², accelerometer `toolhead` on `tool` at 1600 Hz (answered, chip id 0xe5)
travel -5.01 to +0.00 mm from 150.00 and peak 30.5 mm/s (a stop at any moment included), 260 of 384 segments/s, smallest lobe 1.18 microsteps
```

`resonance measure x` prints "measuring X (about a minute, the axis shakes;
abort stops it at rest)", progress lines such as `[resonance] resonance: X:
40 Hz`, then (here from `--from 20 --to 70`):

```text
X: resonance 48.0 Hz, damping 0.081, peak gain 6.3
type       Hz  damping  remaining  worst ±5%    length    corner
zv       47.9     0.08       <1 %        7 %   10.5 ms  0.052 mm  <- suggested
mzv      47.8     0.08       <1 %        4 %   15.7 ms  0.079 mm
zvd      47.9     0.08       <1 %       <1 %   20.9 ms  0.105 mm
40971 samples, 0 lost, 0 FIFO overflows, alignment within 1.6 ms, scale 1.00
put this in the config (or `resonance apply` to try it until restart):
axis "x" { input-shaper "zv" frequency=47.9 damping=0.08 }   // measured, remaining vibration under 1 %, at most 7 % if the resonances are up to 5 % off
```

`resonance last` prints "X: measured at N s" (seconds since the daemon
started) and the same lines, or "Y: no measurement since the daemon
started", and "…: the latest run gave no result: …".

`resonance apply x` after a run that gave no result: "refused: resonance.apply:
the latest measurement of X gave no result (…); measure again (an older
result is not applied)". With a flagged result it adds "X: above the 10 %
target: this shaper leaves N % of the vibration predicted (M % at worst
within ±5 % of the frequency); no candidate reaches the target, this is
the best".

`resonance apply x`:

```text
X: input-shaper "zv" frequency=47.9 damping=0.08 in force now, until restart or config reload; it is not in the config: paste `input-shaper "zv" frequency=47.9 damping=0.08` into axis "x" to keep it
```

### Tests, and what is untested

`excite/tests.rs` (13), `kiseki-machine` `tests/resonance.rs` (29),
`kiseki-printer` `tests/resonance.rs` (7), `kiseki-cli`
`resonance_commands`, `the_usage_and_the_command_list_agree` and the
binary test `resonance_through_the_binary_and_the_console` (the real
`kiseki-cli` against a `--sim` daemon: exit codes, live progress, the
console's routing). In the machine and daemon areas' gate run the slowest
took 5.4 s (`a_stop_in_the_ramp_up_and_low_band_…`, alone) and 5.8 s; none
is on the slow list.

Untested:

* a real-time `--sim` measurement in the test suite (a sensor without a
  motion source stands in; one manual `--sim --realtime` run while writing
  this ended in "accelerometer data do not follow the motion");
* a bed-slinger;
* the queue's clock fault inside a measurement;
* daemon restart beyond "nothing is kept";
* everything on hardware: hwtests 308 to 311.

## 16. As built: slice 6 (ksk-qgcu, simulator only)

The "Resonance" section of the web calibration page (`#/calibration`, a
second tab beside the eddy probe): a front end to `resonance.check`,
`.measure`, `.last` and `.apply` as section 15 describes them. No daemon,
API or machine change.

| piece | what it does |
|---|---|
| `web/src/lib/calibration/resonance.svelte.ts` | the view: one request per click, never re-sent; the state is the objects `daemon`, `machine` and `toolhead`; a running measurement is `daemon.queue_running == "resonance.measure"` from any client; progress is the `resonance` progress events, shown verbatim; `resonance.last` read on every connection, when a measurement or other command ends, when the session, machine state or summary changes, on a reload or session-end event and after a refused apply |
| `Resonance.svelte` | the section: sweep form, check and measure per axis, the running card with its stops, one result card per axis, config text with copy, apply now per candidate |
| `ResonancePlot.svelte`, `resonance-plot.ts` | uPlot: the measured gain, the predicted gain after each candidate (`plot.shaped`), the coherence on its own axis, the fitted modes as labelled lines; a text legend |
| `scripts/record-resonance.mjs`, `resonance-recorded.json` | the exchanges the tests replay, recorded from `--sim` daemons (`corexy-accel-ebb36.kdl`, and `corexy-4z-ebb36.kdl` for the no-accelerometer refusal) |

Rules the page keeps:

* **Measure** is offered only after a passing check of the same axis and
  values; the page then states the check's duration and acceleration
  before the button. Nothing starts on load, reconnect or a changed value;
  every start button waits while a request is in flight, and after a new
  connection until a state has arrived.
* **A check is a snapshot.** It is discarded after 60 s, on a new
  connection, a reload or session-end event, a state without a ready
  machine, a print, any other queued command, a changed position or homing,
  a `console` entry, or results newly `cleared`. A check answered across
  one of these is discarded too. `resonance.apply` is the exception (user,
  2026-12-07): it discards the check of its own axis only, read from the
  daemon's `resonance.apply: X ...` event (any client's) and from this
  page's own click; a refused apply from another client has no event and
  discards nothing.
* **Measure sends the check's range and acceleration** (`f_min`, `f_max`,
  `max_accel`), so a config that now allows more still runs what was
  announced and one that allows less refuses. The daemon computes travel
  and duration again: where its pre-flight progress line or its reply
  differ from the check, the page says so in an alert.
* **Parameters** only narrow: From, To, Acceleration; empty fields are the
  config's values. They are text fields: digits with an optional dot, and
  anything else (a comma, an exponent) is an error that blocks Check. The
  config's cap and range, from a check sent without those values, are shown
  and the form refuses what is outside them; before they are known the
  daemon's refusal is shown.
* **The daemon's text is shown in full**: every refusal (check, measure,
  apply), the stop message, the progress lines, apply's output (applied,
  above the target). The page's own words explain the numbers, from the
  user guide.
* **Latest run only is applied**: when `resonance.last` holds an error for
  an axis, the card shows it first, in the CLI's words, and below it the
  earlier result the daemon still holds (labelled, config text copyable,
  no apply). `cleared` and "never measured" are told apart; a cleared
  result shows no table, config text or apply.
* **Copy** says "Copied." only when the browser reports success; else the
  text is left selected with "press Ctrl+C to copy".
* **Unresolved** results show no remaining, worst or target figures ("not
  known") and no apply button; **flagged** results are stated and can be
  applied.
* **Blocked states**: disconnected, no machine, a job running or paused,
  a measurement running: nothing that would be refused is offered and the
  reason is shown. A machine that is not ready blocks check and measure
  only.

**Not in the API, not drawn:** the fitted model's curve. The result's plot
carries the measured response, the coherence, the bins used and the
response after each candidate (section 3.6); the page marks the fitted
modes' frequencies and does not compute a model curve itself (bean
ksk-s1bm).

**Not built:** an end-to-end test of the built page against a `--sim`
daemon in the suite (the repo has no such path; the section was walked
through by hand against `--sim --pace 2`, handoff
`docs/handoff/ksk-2xzs-slice6.md`).

## 17. As built: LIS2DW12 (ksk-bthe; never run on hardware)

A driver for the ST LIS2DW12 beside the ADXL345, end to end: firmware
(G0 image only, on a fixture board), wire, config, host client, simulator.
Its first user is the Sovol Zero toolhead (STM32F103, SPI2); wiring it
there (the F1 SPI2 accelerometer build) is ksk-iwoq, section 18. Every fact is from the ST datasheet **DS11811 Rev 9**
(September 2024, `~/proj/kiseki-docs/lis2dw12_datasheet_rev9.pdf`), page
cited where used. Handoff: `docs/handoff/ksk-bthe.md`.

### 17.1 What is shared, what is per chip

* **One task for every chip** (`fw/kiseki-fw-support/src/accel_task.rs`,
  feature `accel-task`, renamed from `adxl345-task`, also built by
  `ldc1612-task`): the slice 5 task unchanged in behaviour, generic over an
  `AccelChip` (`accel_chip.rs`, pure): the SPI frames, the id register, the
  write lists of a configuration and of a stream start, the read-backs, the
  stall check, the FIFO count decoding, the pop gap, the samples dropped
  after a start. `adxl345::Adxl345` and `lis2dw12::Lis2dw12` implement it;
  `adxl345_task::run` is `accel_task::run::<Adxl345, ..>`, and its 18
  tests pass unchanged against their register-level ADXL345; 10 new ones
  run the same task against a register-level LIS2DW12
  (`lis2dw12_task_tests.rs`).
* **Added to the task for both chips:** a configuration of another kind
  than the image reads is refused with `WrongChip(<id read>)`, and a rate
  the chip lacks with `NoSuchAccel`, both after the id read and before any
  write.
* **Firmware chip choice:** the board resource's `kind=` (`adxl345`,
  `lis2dw12`) picks the type: build.rs writes `board::AccelChip` (a type
  alias) next to the bus parts; `fw/kiseki-fw-stm32/src/accel.rs` (was
  `adxl345.rs`) runs `accel_task::run::<board::AccelChip, ..>`; `spi_bus.rs`
  takes the chip's mode and clock and checks the clock against its
  maximum at compile time. The build option is unchanged
  (`accelerometer "<board resource>"`).
* **Wire:** `AccelKind::Lis2dw12` (SCHEMA_HASH changes; nothing else on the
  wire). The batch is the same: raw X, Y, Z little-endian 16-bit words as
  the chip gives them. `AccelKind` carries the per-chip facts the host and
  the simulator share: `chip_id`, `has_rate`, `fifo_depth`, `g_per_lsb`
  (`kiseki_proto::lis2dw12` holds the LIS2DW12's).
* **Host:** `kiseki_host::accel::raw_to_g(kind, range, raw)`; the
  measurement configures the config's chip (`AccelerometerConfig::kind`)
  at ±16 g and scales its samples by it.
* **Config:** the board's `kind="lis2dw12"` is accepted
  (`accelerometer ... from="<dev>:<resource>"`); `resonance-test
  sample-rate 3200` is refused when a LIS2DW12 is declared ("whose highest
  rate is 1600 Hz"). There is no axis mapping: the measurement fits the
  sensor's orientation (3.6), so a sensor mounted with its axes as x, z, y
  (the Zero's stock setup) measures without one; the simulator test
  `a_lis2dw12_measures_both_axes_with_the_zero_axis_mapping` runs that
  mounting.
* **Simulator:** `SimAccelSpec::chip` (the board's kind, set by the
  simulated printer from the config): the id, the rates, the quantisation
  (14 bits at the range's sensitivity, left justified) and the 3 samples
  dropped at a start follow the chip.

### 17.2 Datasheet facts the driver uses (DS11811 Rev 9)

| fact | Rev 9 | driver decision |
|---|---|---|
| SPI mode 3 (SPC idle high, data captured on the rising edge), at most 10 MHz | 6.2 p. 29, Table 6 p. 9 | mode 3, 4 MHz (the ADXL345's clock) |
| first byte: bit 7 RW (1 = read), bits 6:0 address; more bytes go to the next addresses with CTRL2 IF_ADD_INC | 6.2 p. 29, Figures 13 to 16 | read = 0x80 \| address; no multi-byte bit |
| WHO_AM_I (0x0F) = 0x44 | 8.3 p. 35 | identification; 0x00 or 0xFF is `NoChip` |
| register map, reset values (CTRL1 0x00 power-down, CTRL2 0x04) | Table 21 p. 33 | stall check: CTRL1 and FIFO_CTRL back at 0 is a reset chip |
| CTRL1 ODR 0b1000 / 0b1001 = 800 / 1600 Hz in high-performance mode; MODE 01 = high performance, 14 bits; no 3200 Hz | Tables 29, 30 p. 36; Table 10 p. 14 | 0x84 / 0x94; 3200 Hz refused |
| CTRL2: BDU bit 3, IF_ADD_INC bit 2, I2C_DISABLE bit 1, SIM bit 0 (0 = 4-wire), bit 5 must be 0 | Table 32 p. 37 | 0x0E |
| CTRL6: BW_FILT bits 7:6 (00 = ODR/2, 400 Hz at 1600 Hz), FS bits 5:4, FDS bit 3, LOW_NOISE bit 2 | Tables 40 to 42 p. 41 | FS by range, low-noise on, low-pass path at ODR/2 |
| low noise: 90 against 110 µg/√Hz in high-performance mode | Tables 10, 11 pp. 14-15 | LOW_NOISE on |
| CTRL3, CTRL4, CTRL5, CTRL7 at 0: self-test, interrupt pads and functions off | 8.6 to 8.8, 8.35 | written 0; INT pins unused |
| sensitivity 0.244 / 0.488 / 0.976 / 1.952 mg per digit at ±2 / 4 / 8 / 16 g, high performance | Table 3 p. 6 | host scale per range, over 4 (left-justified word) |
| OUT_X_L..OUT_Z_H: two's complement, left justified, bits 1:0 of the L byte 0 in 14 bits | 8.12 to 8.17 pp. 43-44 | the raw word on the wire |
| FIFO 32 samples; continuous mode (FMode 110) keeps the newest; bypass (000) resets it; reading 0x28..0x2D in FIFO mode gives the oldest sample, the address rolls back to 0x28 after 0x2D | 5.3 pp. 23-24, Table 55 p. 44 | bypass in the configuration, continuous at a start; one 7-byte read per entry |
| FIFO_SAMPLES: Diff bits 5:0 (0 to 32), FIFO_OVR bit 6, FIFO_FTH bit 7 (0 with FTH 0) | Table 57 p. 45, 5.3 p. 23 | more than 32 is `Bus`; OVR or 32 is `Overflow`; FTH not looked at |
| samples to discard after an ODR change in high performance with BW_FILT 00: 1 (100 to 800 Hz), 2 (1600 Hz); the first sample after switching into the FIFO | Table 13 p. 22, 5.3 p. 23 | 3 entries read and dropped at every stream start |

Not in Rev 9, so not relied on: an output data rate tolerance (the host
fits the rate), a soft-reset or boot time (the driver uses neither), a
gap between FIFO reads (none is kept), how FIFO_OVR clears (the overflow
is also reported on a full FIFO, as for the ADXL345). Whether BDU delays
the FIFO's advance when OUT_X_L..OUT_Z_H are read in one burst is not
stated; the driver always reads all six bytes, so BDU's condition (both
bytes of each axis read) holds; hwtest 349 checks the order.

### 17.3 Rate and traffic

The LIS2DW12's highest rate is 1600 Hz. Its batches are the ADXL345's:
8 samples of 6 bytes, so at 1600 Hz the same 200 batches/s, 10 classic
CAN frames each, 250 kbit/s in the bus-share model: 25 % of a 1 Mbit/s
bus, the rate hwtest 303 measures for the ADXL345 on the EBB36 and the
one `KNOWN_CAN_SHARE` names as known to fit. 3200 Hz (50 %, the ADXL345
case of hwtest 304) cannot be asked of it. On the SPI side a poll at
1600 Hz is 2 + 7 x 8 bytes, as for the ADXL345 but without the 6 µs gap
per entry (the LIS2DW12 needs none), about 0.12 ms of bus time at 4 MHz
plus embassy's per-transfer set-up. The Zero toolhead's CAN traffic
reaches the host through the H750 main board's bridge when the host uses
it (ksk-px0s); what the bridge adds is hwtest 350's to record.

### 17.4 Sizes (G0B1, release-small, `DEFMT_LOG=off`, 2026-12-09)

| image | base (`bfb33a09`) | this branch |
|---|---|---|
| EBB36 CAN + ADXL345 | 99 880 + 168 | 100 480 + 168 (+600) |
| EBB36 CAN + eddy probe + ADXL345 (95 % budget 116 736) | 114 412 + 168 | 115 036 + 168 (+624; 1 532 bytes left) |
| fixture `stm32g0b1-lis2dw-check` CAN + LIS2DW12 | none | 100 264 + 168 |

The ADXL345 images grow by about 0.6 KiB with the shared task (the
register lists built at run time, the kind and rate checks, the start
discard); images without an accelerometer are unchanged in code.

### 17.5 Hardware tests

None has run. Under the Sovol Zero toolhead epic, blocked by ksk-iwoq:
hwtest 349 (WHO_AM_I, gravity and noise at 800 and 1600 Hz, FIFO order,
3200 Hz refused), hwtest 350 (1600 Hz for 120 s over CAN: rate, no
overflow, no lost batch, CAN load, clock model; through the bridge),
hwtest 351 (axis signs and mapping, a measurement of X and Y with g1
near 1). The fixture board (`fw/test-configs/boards/stm32g0b1-lis2dw-check.board.kdl`)
is no board and is never flashed.

## 18. As built: the LIS2DW12 on the Sovol Zero toolhead (ksk-iwoq; never run on hardware)

The STM32F103 image reads the toolhead's LIS2DW12 on SPI2 (SCK PB13, MISO
PB14, MOSI PB15, CS PB12; the stock setup's pins, board file
`configs/boards/sovol-zero-toolhead.board.kdl`, resource `LIS2DW`). The
driver and the sampling task are section 17's, unchanged: what is per chip
family is only the bus glue. Handoff: `docs/handoff/ksk-iwoq.md`.

* **Config:** `spi-bus "accel" from="tool:SPI2"` and `accelerometer "a"
  from="tool:LIS2DW" bus="accel"` on the toolhead's device, as on the
  EBB36. `kiseki-config::firmware_options` and `cargo build-fw` accept an
  accelerometer on an F103 device; an H7 or RP2040 one stays refused
  ("read by the STM32G0 and STM32F103 firmware only so far").
* **Build:** `kiseki_fw_support::tables::accelerometer` takes the chip
  family: the pins must be an SPI of the family's table (`STM32F103_SPI`
  on the F1), the F1 accelerometer must be on SPI2 (the only DMA mapping
  wired up), the H7 is refused. `accelerometer_render` writes the F1's
  DMA channels and interrupt lines into `board.rs`; build.rs's
  "STM32G0 only" check is gone (the H7 refusal moved into `accelerometer`).
* **DMA:** fixed on the F1 (no DMAMUX): SPI2 RX on DMA1 channel 4, TX on
  channel 5 (RM0008 Rev 21, section 13.3.7, Table 78, p. 282), the lines
  `DMA1_CHANNEL4` and `DMA1_CHANNEL5`. I2C2 and USART1 have the same two
  channels (Table 78): the toolhead's eddy probe on I2C2 shares them with
  the accelerometer, one sensor at a time (K-553, user decision
  2026-12-09; `docs/eddy-probe.md` "DMA shared with the accelerometer"):
  an accelerometer configuration or stream start while the eddy probe is
  in use is refused (`AccelError::EddyProbeActive`).
* **SPI clock:** SPI2 is on APB1 (DS5792 Rev 13, Table 20, p. 56; RM0008
  section 7.3.8 RCC_APB1ENR SPI2EN, p. 116), 36 MHz on the crystal tree
  (its maximum: DS5792 Table 10 "General operating conditions", p. 44,
  `fPCLK1`). The divider is a power of
  two from 2 to 256 (RM0008 section 25.5.1, SPI_CR1 BR, pp. 742-743).
  `spi_bus.rs` now asks for the fastest divider at or below the chip's
  `SPI_HZ` (4 MHz; `accel_chip::spi_clock_at_most`) from the SPI's real
  kernel clock, because embassy-stm32 0.6.0's `compute_baud_rate` rounds
  to the nearest divider and would give 4.5 MHz from 36 MHz: **2.25 MHz**
  (/16) on the F1, 4 MHz (32 / 8) on its 64 MHz fallback tree, and still
  4 MHz (64 / 16) on the G0. The chip allows 10 MHz (DS11811 Rev 9,
  Table 6 p. 9), the F103 18 MHz (DS5792 Table 53, p. 98). A poll at
  1600 Hz (2 + 7 x 8 bytes) is about 0.21 ms of bus time at 2.25 MHz. The
  image logs the clock at start ("lis2dw12: SPI clock 2250000 Hz").
* **Mode 3, pins:** embassy-stm32's F1 SPI takes the AFIO remap as a type
  parameter of the three pins (SPI2 has one pin set); chip select is a
  GPIO as on the G0.
* **Size** (CAN, logging on, motor E unused, `release`, 2026-12-09):
  125 508 + 188 bytes, 24 % of the 504 KiB window; +17.8 KiB over the
  same image with SPI2 only opened (107 692). G0: the eddy + ADXL345
  EBB36 image 115 136 + 168 (95 % budget 116 736: 1 432 bytes left), the
  LIS2DW fixture 100 352 + 168 (+100 and +88 bytes from the clock
  choice; sizes of section 17.4 were 115 036 and 100 264).
* **Checks:** AGENTS.md has the toolhead's `cargo build-fw --print` line
  with the accelerometer and its `build-f1` (with the tick-code check)
  and `clippy-f1` lines.

Hardware tests: hwtests 349 to 351 (section 17.5) are this image's; 349
also checks the SPI clock and mode on the F1. The exact F103 part
(hwtest 333) gates them all.


## 19. As built: a raw recording at rest (K-635, simulator only)

`kiseki-cli accel record NAME [--rate HZ] [--range G] [--seconds S]
[FILE]` streams one accelerometer without moving anything, for the
hardware tests of a sensor and its link (hwtests 349 and 350, the
EBB36's ADXL345) and for telling why an alignment fails (a chip
oscillator that drifts against polls that do not empty the FIFO). User
guide: `docs/user/06-running-kiseki.md` "Recording an accelerometer at
rest".

* **Machine:** `Machine::accel_record` (`kiseki-machine/src/accel_record.rs`)
  configures the chip at the rate and range asked (800, 1600, 3200 Hz;
  ±2, 4, 8, 16 g), starts the stream with a device limit of the time
  asked plus 1 s (at most `ACCEL_STREAM_MAX_S`, 120 s), takes the batches
  every 50 ms into an `AccelStream`, reads every device's clock model
  uncertainty at each pass, and stops the stream after the time asked
  (then takes what still arrives for 100 ms). Allowed while Connected,
  Configured (motors released) or Ready; refused during a resonance
  measurement or with motion queued; from the stream's start to its stop
  `Inner::recording` is set, and every motion command and a measurement
  are refused (as during a measurement; `job.start` is refused by the
  daemon). A configuration or start the device
  refuses is a `Refused` error with the device's reason (a LIS2DW12 asked
  for 3200 Hz also says it lacks the rate). Once streaming, every end
  returns the recording with how it ended: the time asked, an abort, the
  device ending the stream (time limit, bus error, lost configuration, a
  trigger armed), a new stream, the machine leaving its state, or 2 s
  without a batch.
* **Summary:** batches by status, refused batches, gaps with lost and
  device-dropped counts, overflows; per axis the mean and the RMS about
  the mean in g, the raw minimum and maximum, the low bits zero in every
  raw word; the fit over the whole stream and per stretch between
  overflows (as `recording` splits them for a measurement), each with
  its period, rate, reads used and left out as late, spread above the
  line and stated error. `AccelFit` gained `spread` and `late` for this,
  and `AccelStream::fit_range_reads` gives every read with its residual
  from the line and whether it was left out (the fit itself is
  unchanged).
* **Clock figures:** the clock uncertainty (start, end, largest) is the
  live model's, read every 50 ms.
* **Alignment bound (K-642):** `align_bound` (`measure.rs`) is the one
  function both `resonance.measure` and `accel.record` use: the worst
  sample's fit error (`fit.error / tick_rate`) plus the accelerometer
  device's final-model clock uncertainty at the sample, plus the largest
  motion device uncertainty, returned as `AlignBound` (bound, `fit_ms`,
  `clock_ms`, `motion_ms`, the motion device, the worst sample's stretch).
  `accel record` prints it after the clock lines from the final models
  once the stream has ended (all samples of the stream, motion devices at
  the stop; `accel.record`'s result carries it as `align`, no device wire
  change). The refusal of a measurement names the largest term: the timing
  fit (read times bend away from one line), or the clock model of the
  accelerometer's or a motion device, and gives all three in ms.
  Tests: `accel_record::a_recording_at_rest_summarises_the_stream`,
  `resonance::the_alignment_refusal_names_the_larger_term`,
  `measure::align_tests`. The fit term is the largest in every accepted
  simulated run (about two sample periods: one period plus the poll
  phase's spread; 2.65 ms of the 3 ms limit at 800 Hz), and the at-rest
  test asserts it. No simulator knob pushes it past the limit, so the
  fit-dominant refusal text is covered by the unit test only. On a
  tie the clock terms are named before the fit. `accel record` counts
  the batch after a FIFO overflow, which a measurement skips.
* **API:** `accel.record` (queued, abortable, refused during a job;
  `job.start` refused while it runs;
  progress events `accel` every 10 s) answers the summary and keeps the
  recording; `accel.data` (read) gives its rows by id, part (`samples` or
  `reads`) and range, at most 4096 rows per call (a 120 s recording at
  3200 Hz is 384 000 samples, beyond what one answer may carry on the
  daemon's connection; `id` 0 reads the latest recording, for an answer
  that was lost). The CLI fetches every row and writes the CSV
  (`kind,index,tick,x,y,z,residual,late`).
* **Not built:** a `kiseki-device` variant (a recording needs the device's
  clock model and the stream assembler, which the daemon has; the
  hardware tests run with the daemon), a web view.

Tests (virtual time, `configs/sim/corexy-accel-ebb36.kdl`):
`kiseki-machine` `accel_record::*` (the summary at rest against the
simulated chip, a LIS2DW12's low bits and its refused 3200 Hz, overflows
splitting the fit, device-dropped samples on a full CAN path as gaps,
the refusals, an abort, the refusals during a recording and a
measurement, a device lost mid-recording, the stream stopped) and `kiseki-cli`
`tests_client::accel_record_writes_the_csv` (the command through the
in-process daemon, the CSV parsed back, `accel.data`'s refusals).
