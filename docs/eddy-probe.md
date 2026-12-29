# Eddy-current Z probe (LDC1612)

The reference for the LDC1612 eddy probe: chip facts, wire, device and
firmware behaviour, calibration, Z homing and its safety bounds. Scope
(user decision 2026-11-27): Z homing by a frequency threshold, a
calibration that records the frequency to height map, and static readings
for bed measurements; no tap detection or temperature compensation. The
bed mesh can also be scanned while the toolhead moves (user decision
2026-12-22). The user procedure is in
[user/13a-eddy-probe.md](user/13a-eddy-probe.md) "Calibrating the
eddy probe", the config keys in [config.md](config.md) "Eddy-current
probe". The probe runs on an I2C bus of any device: a header of the
mainboard or toolhead, or a probe board that is its own device: the BTT
Eddy USB ([rp2040.md](rp2040.md)) or the Cartographer V3 ("Sensor-only
devices" below).

Sources: TI LDC1612/LDC1614 datasheet SNOSCY9A (December 2014, revised
March 2018) for every chip fact; the user's eddy-ng read as a behavioural
reference only (calibration procedure, fit model, defaults, homing
checks). No code was ported; the driver is written from the datasheet.

## Device/host split

As in thermal: **raw values and raw limits on the device, maths on the
host.**

- Device (fw-core and board code): configures the chip with register
  values the host computed, polls it in a thread-mode task, timestamps
  every conversion, streams raw samples on request, and runs the trigger
  "raw DATA at or above (or at or below) a raw threshold for N consecutive
  samples". It never converts to frequency or height.
- Host: computes the register values from the config, converts DATA to
  frequency (Eq. 6) and frequency to height (the calibrated map), picks
  the raw threshold, runs calibration and homing.

## Chip facts used (SNOSCY9A)

- I2C, 400 kbit/s max, 16-bit registers, no clock stretching; address 0x2A
  (ADDR low) / 0x2B (§7.5.1, Fig. 11/12). Early STOP terminations are
  unsupported (§7.5.2).
- Registers (Fig. 14): DATA0_MSB 0x00, DATA0_LSB 0x01, DATA1 0x02/0x03,
  RCOUNT0/1 0x08/0x09, SETTLECOUNT0/1 0x10/0x11, CLOCK_DIVIDERS0/1
  0x14/0x15, STATUS 0x18, ERROR_CONFIG 0x19, CONFIG 0x1A (reset 0x2801),
  MUX_CONFIG 0x1B (reset 0x020F), RESET_DEV 0x1C, DRIVE_CURRENT0/1
  0x1E/0x1F, MANUFACTURER_ID 0x7E = 0x5449, DEVICE_ID 0x7F = 0x3055.
- DATAx_MSB bits 15:12 = ERR_UR, ERR_OR, ERR_WD, ERR_AE, 11:0 = DATA
  27:16 (Table 1); read MSB then LSB for a coherent value (§7.5.3).
- `f_SENSOR = FIN_DIVIDER x f_REF x DATA / 2^28` (Eq. 6, OFFSET 0),
  `f_REF = f_CLK / FREF_DIVIDER` (Table 21). FIN_DIVIDER >= 1, >= 2 at or
  above 8.75 MHz; bits 11:10 zero.
- Conversion `t_C = (RCOUNT x 16 + 4) / f_REF` (Eq. 7); RCOUNT > 8 (Table
  43). Settle `t_S = SETTLECOUNT x 16 / f_REF` (Eq. 9), SETTLECOUNT > 3,
  `>= Q f_REF / (16 f_SENSOR)` (Eq. 10).
- Single channel: f_REF <= 35 MHz, f_IN = f_SENSOR / FIN_DIVIDER < f_REF /
  4 (Table 43). Sensor 1 kHz to 10 MHz (§3). CLKIN 2..40 MHz, duty
  40..60 % (§6.5).
- Internal oscillator 43.4 MHz typical, 35 to 55 MHz, -13 ppm/°C (§6.5);
  CONFIG.REF_CLK_SRC selects (Table 27).
- Configure in sleep mode (CONFIG.SLEEP_MODE_EN = 1), then clear it;
  conversions start 16384 / f_INT later (§7.4). CONFIG reserved bits 5:0
  = 000001, bit 8 = 0 (Table 27). MUX_CONFIG reserved 12:3 = 00 0100 0001
  (Table 28). DEGLITCH codes 1 = 1 MHz, 4 = 3.3 MHz, 5 = 10 MHz, 7 =
  33 MHz (Table 28; Table 45 prints 33 MHz as b011, a datasheet
  inconsistency: Kiseki accepts 7 only).
- IDRIVE in DRIVE_CURRENTx 15:11 (needs CONFIG.RP_OVERRIDE_EN),
  INIT_IDRIVE 10:6 written 0 (Table 30). Amplitude should be 1.2 to 1.8 V
  (§7.3.5); outside it ERR_AHE/ERR_ALE.
- STATUS (Table 25): 15:14 ERR_CHAN, 13 ERR_UR, 12 ERR_OR, 11 ERR_WD, 10
  ERR_AHE, 9 ERR_ALE, 8 ERR_ZC, 6 DRDY, 3:0 UNREADCONV0..3. Error bits
  update only when unmasked in ERROR_CONFIG (Table 26); reading STATUS
  clears them (§8.1.8). Watchdog recovery 5.2 ms (§6.5).
- ERROR_CONFIG (Table 26): bits 15:11 UR/OR/WD/AH/AL_ERR2OUT route errors
  into the DATA word's flags (one shared ERR_AE bit for both amplitude
  errors); bits 7:2 unmask them in STATUS; bit 0 DRDY_2INT.

## Chip error flags

| flag | meaning | Kiseki |
|---|---|---|
| ERR_UR (13) | conversion under range, value invalid | fatal (also DATA bit 31) |
| ERR_OR (12) | conversion over range, value invalid | fatal (DATA bit 30) |
| ERR_WD (11) | the sensor stopped oscillating | fatal (DATA bit 29) |
| ERR_AHE (10) | amplitude above ~1.8 V; a frequency is still measured | **tolerated as "far" by default** (`far-flags "amplitude-high"`) |
| ERR_ALE (9) | amplitude below ~1.2 V: strong damping, near metal or a failing coil | fatal |
| ERR_ZC (8) | no zero crossings counted | fatal |

**Why amplitude-high may pass as far.** With a fixed drive current
(`AUTO_AMP_DIS`, `RP_OVERRIDE_EN`) the amplitude rises as eddy losses fall,
i.e. as the coil moves away from metal; the chip still counts the
oscillation. Without the tolerance, Z homing from a normal height would
refuse on a real coil (eddy-ng's homing check ignores it the same way). An
open or shorted coil should stop the oscillation (ERR_WD, ERR_ZC, under
range, or ERR_ALE as the amplitude collapses), never ERR_AHE alone; that
is an inference from the flag meanings.

How it is tolerated, and only as far:

- ERROR_CONFIG = **0xE0FC**: UR/OR/WD into DATA, all six into STATUS;
  AH/AL_ERR2OUT off, because DATA's single ERR_AE bit cannot tell high
  from low and a tolerated high must never hide a low.
- The firmware reads STATUS before DATA (`ldc1612::StatusLatch`): a fatal
  bit pushes `Status`; a tolerated bit is latched and the next conversion
  is pushed as `EddyProbeReading::Far(bits)` **with no value**, so it can
  never be compared with a threshold or turned into a height.
- fw-core: `Far` is fresh (resets the stale timer) and "not past" (arms,
  resets a run); it is never `Past`.
- Host: a stationary reading with any `Far` sample is far (above the
  calibrated range), never a height; the post-trigger reading and every
  calibration height must have none.
- Config: `far-flags "amplitude-high"` (default), or `far-flags` with no
  name = every flag fatal. The device refuses a mask beyond ERR_AHE
  (`EDDY_PROBE_FAR_ALLOWED`, `BadParameter`).

**One-sample flag lag.** STATUS is read, then DATA. If conversion N
completes clean and N+1 (with AHE or ALE) lands before the DATA read,
N+1's value is pushed with N's status and the flag lands on the next
sample. ALE is still fatal one poll later; WD/UR/OR are in the DATA word
itself; an AHE conversion's value is far anyway. The simulator does not
reproduce this race.

## Wire

Keys and the general rules: [protocol.md](protocol.md) "Eddy probe".

| message | kind | body |
|---|---|---|
| `kiseki/eddy-probe/cfg` (0x30) | request -> `Result<EddyProbeChipId, EddyProbeError>` | `EddyProbeConfig { probe, bus, bus_mode, address, channel, rcount, settlecount, clock_dividers, idrive, clock, deglitch, sample_offset_ticks, stale_ticks, far_status }` |
| `kiseki/eddy-probe/stream` (0x31) | request -> `Result<(), EddyProbeError>` | `EddyProbeStream { probe, decimate }` (0 = off; boots off) |
| `kiseki/eddy-probe/stats` (0x32) | request `u8` -> `Result<EddyProbeStats, EddyProbeError>` | `EddyProbeStats { polls, poll_min_us, poll_typical_us, poll_max_us, interval_max_us }` |
| `kiseki/eddy-probe/batch` (0x4c) | topic device -> host | `EddyProbeBatch { probe, dropped, count, samples: [EddyProbeSample { tick, reading }; 4] }` |
| `kiseki/trigger/arm` | | `TriggerCondition::EddyProbe { eddy_probe, above, threshold, count }`, or `EddyContact { eddy_probe, drop, from, first, second }` ("Contact trigger") |

- `bus` = `EddyProbeBus::Board(n)` (the board file's n-th `i2c-bus`) or
  `EddyProbeBus::Pins { scl, sda }` (pin codes `(port << 4) | number`, PB8
  = 0x18). An image drives one bus, fixed at build time, and answers `Bus`
  for another before any traffic (`i2c::check_bus`: board number, or both
  pin codes). The build hash covers the bus pins, so bring-up usually
  refuses such an image first.
- `bus_mode`: bit 0 standard mode (100 kHz), bit 1 internal pull-ups; a
  byte with an undefined bit is refused `Bus`.
- `EddyProbeReading`: `Data(u32)` (MSB << 16 | LSB, flags in 31:28),
  `Status(u16)` (STATUS with a fatal bit), `Bus` (I2C failure), `Far(u16)`.
  Related: `GroupError::EddyProbeNotReady`, `StopCause::EddyProbeFault`,
  `FaultSource::Probe(p)`, `FaultCode::{EddyProbeError, EddyProbeStale}`.
- Batch worst 52 bytes. At most one batch per `EDDY_PROBE_BATCH_MIN_MS` =
  15 ms (266 samples/s); excess samples are dropped and counted, so the
  stream cannot flood the link. The host asks for every `ceil(rate /
  266)`-th sample, so a stationary reading loses nothing to the bound.

## Device behaviour (fw-core)

- `eddy-probe/cfg` checks the register values (IDRIVE <= 31, deglitch in
  {1, 4, 5, 7}, `stale_ticks` from 1 ms to 2^31), refuses while a probe
  trigger is armed (`Armed`) or a job runs (`Busy`), marks the probe
  unconfigured and queues a job. Board code takes it
  (`take_eddy_probe_job`), writes the registers outside the device lock and
  finishes it (`finish_eddy_probe_job`, which replies): only then are
  samples accepted. A failed job (`NoChip`, `WrongChip`, `Bus`) leaves it
  unconfigured. Link loss cancels a pending job.
- Board code pushes every conversion or error (`eddy_probe_sample`,
  constant work under the lock); fw-core stamps it `read_tick -
  sample_offset_ticks` (the host's estimate of the conversion mid-point).
- **Arm**: refused `EddyProbeNotReady` unless the probe is configured and
  its latest sample is error-free (data or `Far`) and at most `stale_ticks`
  old; `AlreadyTriggered` if that sample is already past the threshold
  (the host lifts first); `BadParameter` for `count` 0 or > 16 or a
  threshold >= 2^28.
- **Check** (every motion tick, in the fast path after the motion
  samples): a new sample past the threshold extends the run (the trigger
  tick is the run's first sample), one not past resets it; `count` in a
  row fires like a switch (local stop on the same tick, `Triggered`). A new
  sample with any error, or no new sample for more than `stale_ticks`,
  stops the group (`EddyProbeFault`) and latches a `StopMotion` fault
  (`EddyProbeError` with the reading's code, `EddyProbeStale` with the
  age): never continue blind towards the bed. When this ends a move of
  the Z homing approach or a guarded travel, the host's fault message gives
  the reading's error in words (a failed I2C transfer, or the chip's error
  flags).
- Batches are flushed by the housekeeping rotation (every 8th motion
  tick); a sample arriving while a full batch waits is dropped and
  counted. At the 15 ms batch bound this costs nothing.

## Firmware

One LDC1612 task serves every chip (user decision 2026-12-01):
`fw/kiseki-fw-support/src/ldc1612_task.rs` (configure, poll, session,
recovery; generic over `embedded_hal_async::i2c::I2c`; host-tested on
embassy-time's mock driver), with `ldc1612.rs` (register logic, STATUS
decisions, poll period) and `i2c.rs` (timing, bus matching, recovery,
frames). Per chip only the seams: STM32 `fw/kiseki-fw-stm32/src/i2c_bus.rs`
(`BusPort`) and `ldc1612.rs` (`EddyProbeLink`, the hand-off to fw-core);
RP2040 `fw/kiseki-fw-rp/src/ldc1612.rs`. Async I2C with DMA in a
thread-mode task, never in the motion interrupt.

- **Bus selection is a build-time choice** (`i2c-bus`). There is no
  default bus (user decision 2026-12-08): a device opens a bus only when
  the printer config declares one on it. `cargo fw` derives it from the
  config's `i2c-bus` declaration (a board bus name, or `@<scl>,@<sda>`),
  never from the `eddy-probe` node. Header pins must be free and have a
  **hardware** I2C function (`tables::STM32G0B1_I2C`,
  `tables::STM32F103_I2C`; embassy's pin traits check again); their input
  slots become unavailable.
- **Bus clock and pull-ups are set at run time** (user decision
  2026-12-02) from `bus_mode`: when it differs from the mode in force the
  task ends the session, drops the driver, clears the bus on the pins as
  GPIOs with the new pull-up setting, and builds the driver at the new
  clock. Power-on default before any configuration: 400 kHz, internal
  pull-ups off. The build hash has no term for either, so one image serves
  both.
- **Timing derived from the clock** (`kiseki_proto::eddy_probe_timing`,
  shared with the host): a register read is 47 bit times (118 µs at
  400 kHz, 470 µs at 100 kHz); the poll period (a poll = STATUS + DATA MSB
  + LSB within three quarters of it, at least 1 ms) is 1 ms at 400 kHz,
  2 ms at 100 kHz; the per-transfer timeout (eight reads, rounded up to
  0.5 ms) 1 ms and 4 ms.
- **Init per job**: read MANUFACTURER_ID and DEVICE_ID (NACK -> `NoChip`,
  other failures -> `Bus`, other ids -> `WrongChip`; nothing is written to
  a chip that is not an LDC161x), RESET_DEV, 1 ms, CONFIG with
  SLEEP_MODE_EN, RCOUNTx, SETTLECOUNTx, CLOCK_DIVIDERSx, DRIVE_CURRENTx
  (IDRIVE << 11), ERROR_CONFIG 0xE0FC, MUX_CONFIG 0x0208 | deglitch, then
  CONFIG = ACTIVE_CHAN | RP_OVERRIDE_EN | AUTO_AMP_DIS | REF_CLK_SRC |
  INTB_DIS | 0x0001 with sleep cleared.
- **Poll rule** (user decision 2026-12-01): the period counts from the
  previous poll's scheduled start, but the next poll starts at least a
  quarter period after the previous one ended (`ldc1612::poll_gap_us`), so
  a slow bus stretches the period and polls never run back to back: the
  bus and executor are idle at least the gap every poll.
- **Poll**: read STATUS; a fatal bit pushes `Status`; else on UNREADCONV
  read DATA MSB then LSB and push `Data` (or `Far` after a tolerated bit),
  stamped with the tick read right after the transfer.
- **Poll timing report**: every poll that read DATA reports its duration
  and the longest interval between poll starts; fw-core keeps min, typical
  (running mean, 1/16) and max and answers `eddy-probe/stats` (each read
  starts a new window; one reader at a time). `ks eddy status` shows it. A
  poll with DATA is three 47-bit reads, so the real SCL period is about
  `poll / 141`.
- **Faults**: every bus access is one register read or write wrapped in
  `embassy_time::with_timeout` (the per-transfer timeout), so an async wait
  that never completes is cut off too. A failed transfer pushes `Bus` (an
  armed trigger stops), drops the driver, takes the pins at once as
  released open-drain GPIOs with pull-ups and holds them through a 10 ms
  pause (dropping the driver alone leaves them floating), clears the bus
  (up to 9 SCL clocks until SDA is released, then a STOP, `i2c::recover`;
  each release waits up to `RISE_WAIT_US` = 50 µs for the line to read
  high before its high half is counted, so slow pull-ups still clock),
  rebuilds the driver and rewrites the configuration fw-core holds (a chip
  that lost power is back at reset). Both chip libraries reset the
  peripheral when the next driver is built, so one recovery path serves
  both. If the task stalls completely, `stale_ticks` stops an armed
  trigger.
- **The STM32 peripheral is disabled before its driver is dropped**
  (K-617): embassy-stm32 0.6.0's drop only gates the clock and leaves
  CR1.PE set. On the F103 toolhead the next driver's first transfer then
  NACKed every time (an empirical finding: the RCC reset in `I2c::new`
  did not prevent it), and with the DMA channels shared (below) that meant
  no readings at all. `i2c_bus.rs`'s `Drop` writes CR1 to its reset value
  first. On the G0, PE = 0 releases the lines and resets the state
  machines (RM0444 Rev 6, 32.9.1, p. 971); on the F1 it takes effect only
  at the end of an open communication (RM0008 Rev 21, 26.6.1, p. 774), and
  the bus clear and RCC reset recover that case.
- On the STM32 a transfer awaits the DMA but then busy-waits in thread
  mode for transfer complete and BUSY (embassy-stm32 0.6.0), about 0.2 ms
  per register read at 100 kHz; the RP2040 driver yields throughout.
- Not done: a bit-banged master, INTB as a data-ready line.

### STM32F103 (Sovol Zero toolhead)

The LDC1612 is on I2C2, SCL PB10, SDA PB11, the F103's only pins for I2C2
(DS5792 Rev 13, Table 5, p. 33). embassy-stm32 0.6.0's I2C v1 async
transfers wait only on interrupts with no deadline, so the task's
`with_timeout` is the one bound. DMA1 channel 4 (TX) and 5 (RX) (RM0008
Rev 21, Table 78, p. 282). The F103's GPIO has no pull-up in open-drain
or alternate-function mode (Table 20, p. 161), so the config loader
refuses `internal-pull-ups` on an F103 bus.

**Bus bring-up** (K-614): before every driver build, on the pins as
open-drain GPIOs, `i2c_bus.rs` `open` runs

1. the STM32F1 I2C erratum's busy-flag sequence, steps 2 to 11 (analog
   filter can lock BUSY: ST ES0340 Rev 17, 2.9.7, p. 23; ES096 Rev 15,
   2.8.7, p. 20; `i2c::busy_flag_sequence`), with every step followed by
   at least a half bit (`HALF_BIT_US`) and every released line given up to
   `RISE_WAIT_US` to read high, since back-to-back edges are missed by some
   devices;
2. a full recovery (`i2c::recover_full`): 9 clocks with SDA released
   whatever it reads, then a STOP, so every device finishes any byte it was
   in (the normal clear clocks only while SDA reads low).

A failed check is logged and the driver is built regardless; a bus that
still fails shows on its first transfer. The erratum's steps 12 to 15 are
embassy's constructor.

### DMA shared with the accelerometer (K-553)

The toolhead's LIS2DW12 on SPI2 has its DMA requests on the same two
channels, and DMA1 serves one request per channel at a time. User
decision 2026-12-09: both sensors are in the image, **one active at a
time**; activating one while the other holds the channels is refused with
an error naming the other; nothing waits or preempts. The build accepts
both on an F103 only with this sharing (`cfg(shared_sensor_dma)`).

- **Who holds the channels** (fw-core `LinkCtx::eddy_probe_holds_dma`):
  the eddy probe while its configuration job runs, its stream is on or an
  eddy trigger is armed; the accelerometer while its job runs or its
  stream is on. Host link loss and host-loss expiry end the eddy stream on
  such a device, so a stream left on by a dead host never holds them.
- **Refusals**: `eddy-probe/cfg` and an eddy stream start while the
  accelerometer holds them: `EddyProbeError::AccelActive`; `accel/cfg` and
  an accelerometer start while the eddy probe holds them:
  `AccelError::EddyProbeActive`. A stop is never refused. Arming an eddy
  trigger during an accelerometer stream ends that stream
  (`TriggerArmed`), and the arming is then refused as not ready.
- **The eddy probe samples only while it holds the channels**; the chip
  keeps converting, unread. The task checks `EddyProbeLink::holds_dma`
  every loop and releases or claims the channels
  (`BusPort::release`/`claim`), starting a new session with the usual bus
  clear. The channels live in one `kiseki_fw_support::sensor_dma::DmaShare`
  in `main`, taken by a `Claim` in each task (one future, a `Cell`, no
  `unsafe`).
- **The host holds the eddy probe on** (`Inner::eddy_hold` /
  `eddy_release`) when the device reports `Capabilities::sensor_dma_shared`:
  every eddy measurement, bed-probing point, eddy Z homing and triggered
  move with an eddy trigger runs inside a hold. The first hold turns the
  stream on at decimation 65 535 and waits (`hold_settle`) for a fresh
  sample: the accelerometer's release bound
  (`accel_timing::RELEASE_LAG_US`, 12 ms) plus two conversions plus two
  eddy poll periods plus 5 ms. The last release turns the stream off.
- A user sees a refusal before anything moves, naming the busy sensor.
  Simulator: `configs/sim/ender3-zero-toolhead.kdl`, `kiseki-machine` test
  `sensor_dma`.

### Pins on the boards

- **SKR Mini E3 V3.0**: no header exposes I2C1's PB6/PB7 (they carry the
  on-board EEPROM). Header pins with hardware I2C (DS13560 AF tables):
  EXP1.4 = PB8 (I2C1_SCL, AF6) and EXP1.5 = PB9 (I2C1_SDA), or EXP1.8 = PA9
  (I2C1_SCL) / EXP1.6 = PA10 (I2C1_SDA); either takes the display header.
  PA6/PA7 on the SPI1 header are shared with the SD card. EXP1 pin 1 is
  5 V; a bare LDC1612 needs 2.7 to 3.6 V (§6.3).
- **EBB36 V1.2**: the 4-pin `I2C` header (PB3 SCL, PB4 SDA) builds I2C2
  (AF8) when the config declares `i2c-bus` on it.
- **Internal pull-ups only** (a coil board without its own): STM32G0 R_PU
  25/40/55 kOhm (DS13560 Rev 6, p. 93); with about 50 pF of bus the rise
  time (30 to 70 %, 0.847 RC) is about 1.7 µs (4.7 µs worst), outside the
  I2C specification's 1 µs at 100 kHz. It works at `speed-khz 100` because
  the master waits for SCL to rise before counting the high time (the clock
  just runs slower: about 60 kHz effective at the worst case) and the
  LDC1612 needs 0.7 VDD and 100 ns of set-up (§6.6).

## Reference clock and dividers

The config **must** state the reference clock (`reference-clock "external"
hz=...` or `"internal"`; no default): a wrong clock is self-consistent for
the map but breaks the f_IN < f_REF / 4 check. Coil boards made for
printers (BTT Eddy style) carry a 12 MHz oscillator on CLKIN; others tie
CLKIN to GND and need `internal`. The loader refuses an external clock
below 2 MHz.

Defaults: FREF_DIVIDER 1 (f_REF = 12 MHz), FIN_DIVIDER 2 (accepts a coil
up to 2 x 12 / 4 = 6 MHz), 250 samples/s: RCOUNT `round((f_REF / rate -
4) / 16)` = 3000, t_C = 4.0 ms (Eq. 7); SETTLECOUNT `ceil(settle x f_REF /
16)` = 750 (1 ms, above Eq. 10's minimum for a Q of 30 at 3 MHz); IDRIVE
15 (eddy-ng's default for the BTT Eddy; per coil); deglitch 10 MHz.
eddy-ng's FREF_DIVIDER 2 halves the measurable coil frequency and, at the
same rate, RCOUNT and so the resolution; Kiseki keeps 1 (`fref-divider`).
The calibration refuses a coil within 2 % of the divider limit.

Host-computed timing: `sample_offset_ticks` = t_C / 2 + poll / 2 (the
conversion mid-point), `stale_ticks` = 4 t_C + 10 ms (26 ms: about
0.13 mm of blind travel at 5 mm/s before the device stops on a stalled
probe). The trigger path sees a new sample every 4 ms, every 40 G0 motion
ticks.

## Latency budget and overshoot

From the true crossing of the trigger height to the motors stopping, local
path, 400 kHz bus:

| stage | worst |
|---|---|
| conversion: a sample is the mean over t_C; the first sample whose mean is past the threshold ends at most 1.5 t_C after the crossing | 6.0 ms |
| poll period + STATUS, MSB, LSB reads | 1.0 + 0.4 ms |
| thread-mode task latency (estimate) | 0.5 ms |
| motion tick check, then the stop | 0.1 ms |
| each extra consecutive sample (`count` > 1) | + 4.0 ms |
| **total, count 1** | **about 8 ms** |

At 100 kHz with a 10 µs bit the poll period is 2 ms and the three reads
1.41 ms: about 10.1 ms (`EddyProbeConfig::stop_latency_s`). With slow
edges (internal pull-ups, worst case about 16 µs per bit) a poll is about
2.4 ms and the poll rule spaces STATUS reads by 2.9 ms: about 12 ms. A bus
slow enough that each read takes just under the 4 ms timeout still works
and stretches the firmware share to about 25 ms, still inside the 26 ms
stale bound (but not inside the contact trigger's, which is half of it);
`ks eddy status` shows the poll maximum, and the hardware
tests fail a bus whose maximum poll exceeds about 3 ms. Through the host
relay the latency adds the relay path ([rp2040.md](rp2040.md)).

Overshoot past the trigger height = speed x latency (40 µm at 5 mm/s). It
is harmless (the trigger height is at least 1 mm, 2 mm by default) and
does not enter the result: Z is set from a stationary reading. Homing
speed limit: at most 10 mm/s and at most `0.25 x trigger height /
latency`.

## Calibration

Model (after eddy-ng): height as a polynomial in `1/f` over the
calibrated range, `h = P(u)`, `u` = `1/f` mapped to [-1, 1]; least squares
in the Chebyshev basis, degree 9, at least 30 points (51 by default), by
Householder QR of the design matrix (refused if R's diagonal spans more
than 1e10). Checks: RMS residual <= 0.05 mm, monotonic (derivative series
positive and values strictly increasing on a 20 000-interval grid),
frequency spread >= 0.3 % (warning below), lowest height <= 0.65 mm and
highest >= 2.5 mm, f_IN < f_REF / 4. The series is never evaluated outside
the range (`height` returns Below/AboveRange beyond 2 % slack in `u`;
`freq_at` refuses heights outside). Inverse (height -> threshold DATA):
bisection on the monotonic fit.

Procedure, for a machine with no other Z reference: home X and Y, move the
coil to `calibration-xy`; the user lowers the nozzle until it touches the
bed with **force-move** (any distance, Z unhomed, no budget or per-move
limit: user decision 2026-12-02) and accepts: that position is Z = 0. The
host moves Z up once to the top point (default 5 mm) plus 0.5 mm and
samples **top down** to exactly 0 in 0.1 mm steps, each height approached
downward as homing does (lead-screw backlash taken up the same way;
nothing is commanded below the accepted zero). Each height: settle 50 ms,
average 100 ms. The nozzle then goes up to where homing Z by scan ends
(`home-trigger-height + retract`, or 3 mm if Z has no homing), also when a
reading failed. Then fit, report residuals, and save the result in the
config's saved data (`<printer>.saved-data.kdl` beside the top-level
config, `docs/config.md` "Saved data"): one block under the probe's node,
replaced on the next calibration, the rest of the file kept, written
atomically (temporary file fsynced, renamed, directory fsynced). `eddy
start` checks that the saved data can be written (the directory takes a
file, an existing file reads as KDL) before the force-moves. During a
session X/Y motion is refused.

Calibration data: the saved block (`docs/config.md` "Calibration" under
"Eddy-current probe") holds the map and the points, a `depends-on` line
with the chip settings the config writes, and a `settings` line with all
of them (defaults and a board probe's values too). A changed setting
skips the block (`depends-on`, a load warning) or leaves it unused (the
`settings` line, a warning naming both): the probe is then not
calibrated and Z homing refuses, as with no calibration at all. The
former `<printer>.eddy-probe.kdl` file is no longer read (a warning when
one is found; calibrate again). On `--sim` the probe uses a calibration
from the simulator's own model and saves to `$TMPDIR`, never next to the
config.

**Temperature drift** (no compensation by temperature, user decision
2026-12-01). The coil's and bed's conductivity change with temperature, so the frequency
at a height drifts (eddy-ng's docs: usually under 1 mm hot vs the
calibration temperature). Homing by scan neither compensates nor detects it (the
trigger and the stationary reading use the same map, so a drifted map
passes the agreement check); calibrating and homing at the same
temperature keeps it small. Homing by tap measures it, and corrects the
bed heights measured afterwards ("Correction").

## Z homing

Config: `eddy-probe "eddy" bus="probe" { ... }` and `axis "z" { endstop
eddy-probe="eddy"; homing { ... } }` ([config.md](config.md)). Sequence
(`kiseki-machine/src/eddy_probe.rs`, `home_eddy_probe_run`; also
[host-architecture.md](host-architecture.md) "Homing"):

1. X and Y must be homed. With `xy-position` the **coil** moves there (the
   nozzle to it minus `offset`), the travel guarded (below). Without it
   Z **homes in place** (user decision 2026-12-02), refused before any
   motion unless the coil lies inside the X/Y limits; the refusal names
   a `G1` that puts the coil over the bed. Right after X/Y homing an
   offset coil is usually outside the limits, so a plain `G28` then fails
   at Z, which unhomes every axis (a failure after motion unhomes all,
   user decision 2026-12-06).
2. A stationary reading must be plausible for the calibration
   (`plausible_start`: within one calibrated span below the lowest or
   above the highest frequency; far is plausible). Below trigger height +
   1 mm: lift first (bounded).
3. **Far move**: while no in-range height has been read (far,
   amplitude-high or above the range), one continuous triggered move over
   the whole bound left, at the homing speed, with the device trigger at
   the **range entry height** `h_hi - min(1 mm, (h_hi - trig) / 2)`. After
   the stop a 20 ms stationary reading must lie inside the range (far or
   above it: fault). An unconfirmed stop with every motor at rest at the
   move's end counts as an entry stop (`far_move_entered`).
4. **Checked steps** below the entry height: steps of at most 1 mm and at
   most half the trigger height, and at most a third of it once the last
   in-range height is within two steps (`approach_step_at`), each a
   triggered move armed at the trigger height's DATA, with a 20 ms
   stationary reading between steps (`approach_progress`, table below).
5. At the stop, a stationary averaged reading (100 ms) through the map
   sets Z (more accurate than the trigger instant: no motion, no timing);
   it must agree with the trigger height within -0.5/+0.25 mm. Retract.

Why the far move stops at the range entry instead of running to the
trigger height: a reading that froze inside the range during one long
move would run the nozzle into the bed; stopping at the entry keeps every
in-range check below. Cost: one extra stop at about 4 mm.

**Already past the trigger at arm**: one bounded lift, a fresh reading
that must be far, one retry; a second `AlreadyTriggered` refuses. With Z
homed the lift is `2 x retract` clamped to the axis maximum; with Z
unknown one blind lift of `home-trigger-height + 1 mm`
(`REARM_LIFT_MARGIN`).

**Unconfirmed stop at rest** (`StopUnconfirmed` where every member's
position at the trigger tick, planned end and final position are equal):
the trigger came after the step had finished, so the approach ends
normally and the stationary reading sets Z; reported in the homing notes.
A real stop failure is misread only for a trigger within the conversion
error (about 1 ms) of the step's end, and the step is queued whole, so
the travel stays bounded. Any other unconfirmed stop faults.

During a long far move the host keeps sending its lifeline and the relay
keepalive, and thermal control runs (`run_with_idle`). A probe device that
goes silent mid-move has the motor device stop Z on its own keepalive.

Bed shape: homing in place measures the bed under the coil where it is,
so Z 0 follows the bed at the homing spot; with a mesh, home at the fixed
`xy-position`. The X/Y limits are the only bed geometry known: a coil
inside them but off the metal is not detected.

### Approach bounds: a probe that does not see the bed

Hazard: a probe that answers but does not see the bed never triggers, and
the approach drives the nozzle into the bed (no metal under the coil, a
coil lifted or unplugged at the coil end, every reading amplitude-high
down to the bed, a frozen value, a reading far outside the calibration).
Errors and a stopped stream are caught on the device.

**Accepted trade-off (user decision 2026-12-02): with Z unhomed nothing
by distance stops a probe that never sees the bed** before the end of the
Z travel: homing must work from 200 mm and more (a print ends at any
height), so the bound is the Z travel plus `2 x retract`, or a tighter
`home-max-approach` when set, from where Z stood before its hop. Unbounded short of that: no metal under the
coil, a coil unplugged or lifted during the far move, every reading far,
a value frozen far, and Z moving the wrong way from a far start
([decisions.md](decisions.md) "Probing"). What
limits the damage: the motors' current limit, the checks once in range,
and the operator (check that `eddy status` reads a numeric height a few
mm above the bed before the first homing on a new setup).

| hazard | mechanism | bound |
|---|---|---|
| implausible start reading | refused (`plausible_start`): read before the hop of Z, wherever the coil is, with nothing moved; again before the approach; and, after a hop, where the far move pauses at the height Z stood at before it (not when that is known to be above the calibrated range) | no lower than Z was found; not bounded where the coil reads far there too (next row) |
| reading frozen before the homing | without a guarded move to `xy-position`, a height read before the hop must rise by at least half the hop, or leave the range; a height at or below the trigger height right after the far move ended at the entry height is a fault; else the checked steps | no lower than one step below where Z was found |
| reading never in range | unhomed: the far move runs to the bound and the machine faults; homed: the floor `trigger height - 1.5 mm` of the known Z, at least 0.3 mm | not bounded short of the Z travel when unhomed; the floor when homed |
| reading enters the range, then does not follow | the far move stops at the entry height; the reading after must be in range | the entry stop's overshoot |
| in range but not following (frozen, coil lifted) | each step of `d` mm must lower the height by at least `0.5 d`, and it may not return to far; else fault | worst stop `trig - 0.5 d1 - d2` above the bed: with near-trigger steps of `trig / 3` at least half the trigger height, minus the reading's noise |
| Z steps longer than believed (wrong `rotation-distance`) | a step of `d` may lower the height by at most `2 d + 0.1 mm` (`APPROACH_MAX_RATIO`), else fault naming the rotation distance | caught once two in-range readings exist; every millimetre bound is in believed millimetres, so the rotation distance must be verified first (hwtest 191, run before every test that lifts) |
| Z moves the wrong way | in range: the first step raises the height, fault; far: unbounded (above); the lifts are blind | Z direction must be verified before any probe homing or calibration |
| host stalls | each step is a complete bounded triggered move; during the far move the device's trigger, error and stale stops still act, host loss halts it after the timeout (with `host-loss-timeout "off"` only the entry trigger, an error or the end of the move ends it), and a stalled relay trips the keepalive | 1 mm in the steps; during the far move the device stops at the bed by its trigger; with one device and the whole host stalled it runs on until the 5 s host-loss timer: 25 mm at 5 mm/s, 50 mm at 10 mm/s |
| repeated attempts | none needed: each `recover` plus `home z` starts from where Z stopped with the same bound; there is no "raise Z first" rule | as one attempt |

Less than one Z microstep of approach left counts as none (the bound's
fault, not a progress fault); once in range the limit is 0.05 mm
(`APPROACH_MIN_STEP`), since a step of a few microsteps cannot show the
fall the progress check wants against the noise.

The reading before the hop is taken where the toolhead stands. There the coil
can be off the bed and over metal that does not move with it (the frame of a
printer whose bed moves in Z), which reads a height that does not rise with the
hop. When a guarded move to `xy-position` follows, the hop is therefore not
judged, and a frequency above the plausible span is let through, since that
move lifts Z off what is near; a frozen reading is then found by the checks of
the approach. Homing in place, or with the guard off, judges both: move the
toolhead so that the coil is over the bed first.

Not covered: a numeric reading that moves with the wrong slope (a wrong
saved calibration within the plausible span) is caught only by the
agreement check after the trigger. Plausibility is coarse: one span is a
guess about where a coil's free-air frequency lies.

**Probe on another device than the Z motors**: the trigger goes through
the host relay ([triggered-stops.md](triggered-stops.md)), as for a switch
on another device; the homing speed limit does not yet account for the
relay's latency.

## Eddy travel guard

Every eddy bed measurement's X/Y travel, the Z descent to the scan
height, the travels of the quad gantry level, and eddy Z homing's move to `xy-position` run as triggered moves
with the eddy trigger armed at the guard height: a bed that comes that
close under the coil on the way stops the move and refuses the
measurement (the machine stays Ready, Z lifted; the stopped X/Y axes are
unhomed when the stop came above the keep-homed speed, 50 mm/s); an
erroring or stale stream stops it and faults the machine; far readings
are ignored. The guard height is the larger of `guard-height` (default
`min(1.0, (scan-height - D) / 2)`) and what `guard-slope` (default 2.5 %)
needs in the travel's direction; `probing { guard-height "off" }` turns it
off.

Before Z homing's move, a coil already within the guard height (+0.25 mm)
first lifts Z by the homing lift (blind when Z is not homed) and must then
read farther. With Z not homed the guard lifts Z blind at most once until
Z homes; after that a homing that would need the lift is refused before
it moves, and a stop leaves Z where it stopped. The default hop of Z has a
limit of its own ([config.md](config.md) "Hop"): until Z homes, the hop and
the guard together raise an unhomed Z by at most the hop and one lift. Two
other lifts are not counted and can come at every homing: the one of a coil
that reads too close when the approach is about to start, and the one before
the second try of a trigger already met at arm.

## Contact trigger

`TriggerCondition::EddyContact` stops the motors when the nozzle meets the
bed. While Z sinks at a constant speed the reading rises steadily; once the
nozzle rests on the bed the rise stops. The tap uses it (below).

The device runs each reading through a band-pass filter (5 to 25 Hz,
Butterworth, two second-order sections) in integers. A steady rise gives an
output near zero, a contact makes it fall. The trigger fires when the output
is `drop` below its last peak, the highest value since it last rose through
zero. Its tick is that of the reading that showed it.

- **Parameters.** `kiseki_host::contact::contact_trigger` makes the message
  for a fall given in raw counts and the probe's conversion rate, from 60 to
  1000 a second. The device does not check that the filter is stable:
  arithmetic saturates, and a wrong filter fires early or not at all, as a
  wrong threshold does.
- **From where it looks.** Readings below `from` pass through the filter but
  cannot fire. This gives the filter time to settle after the start of the
  move (about 0.3 s), and skips readings known to stand still in free air. On
  the Sovol Zero the reading sticks for about 0.02 mm of travel at exactly
  6 MHz, half the chip's reference, about 1 mm above the bed.
- **Arming** has the checks of the threshold trigger with `from` as the
  threshold, so a reading already past it is `AlreadyTriggered`. A "far"
  reading is `EddyProbeNotReady`, and a `drop` of 0 is `BadParameter`. The
  probe has one filter: a second contact trigger is refused `AlreadyArmed`
  while one runs.
- **Errors.** As for the threshold trigger, but a "far" reading faults too,
  because the coil is within a few mm of the bed. The time limit for a fresh
  sample is half of `stale_ticks`, two conversions plus 5 ms, because a longer
  gap could hide the contact from the filter. At 250 conversions a second that
  is 13 ms: one missed reading passes and two in a row fault. Below about 150
  a second one missed reading faults, and at 1000 a second up to five pass. A
  gap that passes can make the trigger fire early, above the bed.
- **Conversions must not outrun the polls.** A probe that converts faster than
  the device polls it loses readings all the time, and the trigger can then
  miss the contact or fire above the bed. On a 100 kHz bus the polls are up to
  2.2 ms apart, so 500 conversions a second are already too many. The device
  does not check this; the tap does.
- **The end of a move looks like a contact**, because the rise stops when Z
  does. A move that reaches its planned end can report a trigger. The host has
  to take a trigger tick after the move began to slow down as no contact.

A fall of 800 Hz fits the Sovol Zero from 1 to 5 mm/s; another coil needs its
own value ("Measuring the sensitivity"). On its recorded
descents, a selection of which is in `data/test-data/eddy-descents`, the
device's filter fires with the nozzle pressed 0.04 mm at 1 mm/s, 0.06 mm at
3 mm/s and 0.08 to 0.09 mm at 5 mm/s. The stop's delay comes on top. The margin
is smallest at 1 mm/s: there 500 Hz fires at the 6 MHz spot, and 1200 Hz
misses the contact.

## Tap

`HOME_AXIS Z METHOD=tap` homes Z by touching the bed with the nozzle
(`kiseki-machine/src/tap.rs`). It needs a `tap` block in the `eddy-probe`
([config.md](config.md)). `G28` always homes by scan.

**Before anything moves** it refuses (`tap_ready`): X or Y not homed; no
`tap` block; a probe that is not working or not calibrated; a hotend whose
reading or target is above `max-nozzle-temperature`, or whose temperature is
unknown; a conversion rate or `sensitivity` the contact trigger cannot work
with; and conversions shorter than the longest interval between two polls.
The device measures that interval, and the host watches it for 0.3 s while
the probe holds its bus.

**The run** (`tap_point`): with Z not homed, Z homes by scan first. The
point is drawn once, evenly over the disc of `random-distance` about the
place where the nozzle stands when Z homes by scan (`xy-position` minus the
probe's `offset`). The coil goes over the point and reads the bed there at
`scan-height`, which gives the expected contact. Z then moves 0.5 mm up, and
the coil reads again to prove that its reading follows Z
(`Inner::tap_follows`, "How deep a tap can press"). Then the nozzle goes there,
no lower than it stands and at least `start-height` above that reading.
Both travels are guarded. Taps follow until `samples` of them lie within
`tolerance`, at most `max-samples`. Their mean plus `adjust` is the height,
and each tap expects the contact where the one before found it. A contact
that lies too far above the coil's reading ("A false contact"), or the first
tap that fails, ends the run.

**One tap** (`tap_once`):

1. Z goes to `start-height` above the expected contact. The coil's reading
   there must be within 1 mm of it. From this reading comes the raw value at
   which the trigger begins to look, so a bed that is higher or lower under
   the coil than under the nozzle does not matter.
2. The descent at `speed`, planned to end `max-press` below the expected
   contact, with the contact trigger armed. It looks from where 0.35 s of
   the descent have passed, or from `arm-height` if that is lower.
3. A trigger tick at or after the start of the deceleration is no contact,
   and neither is a descent that ran to its end.
4. The lift, 1 mm at `lift-speed`, then on to the start height at the homing
   speed.
5. The lift-off fit gives the contact. The descent's readings must show one
   too (`descent_contact`, the same fit on the descent backwards, with at
   least 4 readings and 0.02 mm in contact), at most 0.06 mm from the
   lift's.

The descent is the proof and the lift the measurement. The lift passes the
contact at a constant speed, whatever the trigger's delay was, and the fit
needs no calibration. A trigger in free
air, from noise, a lost reading or a disturbed signal, leaves a descent with
no change of slope, while play in the Z drive makes the lift after it look
like a contact. On the Sovol Zero the contacts of the descent and the lift
lie 0.014 to 0.022 mm apart, and none of its recorded descents shows a
contact when it is cut off above the bed.

**Ends.** A tap that fails goes back to the start height and then reports.
Z's reference changes only when everything has succeeded, the correction
included. A homing by tap that fails therefore leaves the axes homed as they
were before the command, with Z 0, the bed mesh, the tapped point and the
correction that were in force (`Inner::home_tap_failed`). If Z was not homed
before, it is not homed afterwards, and X and Y stay homed. Every axis is
unhomed by a fault, by an abort, by a failure of the scan that comes first
with Z not homed, by a guard stop too fast to keep the homing, and by a tap
whose lift did not get back up (the nozzle may be on the bed, and X and Y must
not move).

The same holds for every other command that taps (`PROBE`, the bed mesh, Z
tilt, the quad gantry level, the sensitivity's measurement). If a tap fails
with no fault and the nozzle is not back up when the command ends, no axis
stays homed, and the error says so (`Inner::unhome_left_down`). If a later
lift of the same command succeeded, the axes stay homed.

Every failed tap that is no fault, of a homing or of a procedure that measures
the bed (not of the sensitivity's measurement), leaves one
warning in the event log and in the daemon's output: the reason, where the
last descent expected the contact, the lowest Z it reached, and the Z at which
the trigger fired, if it did.

A fault (abort, emergency stop, a failed or silent sensor, a lost device)
leaves Z where it stopped, which may be on the bed. If the host is lost, a
device that has both the probe and the Z motors finishes the queued descent,
so the nozzle is pressed by at most `max-press`.

**A tap that is cut short.** A fault, an abort or an emergency stop between the
start of a descent and the end of its lift leaves Z where it stopped, so the
nozzle may press on the bed. The error of the command says so. Homing all axes
lifts the nozzle before X and Y move, by Z's `hop` ([config.md](config.md)
"Hop"). With `hop 0`, and before homing X or Y alone, which does not run Z's
hop, raise Z first (`FORCE_MOVE Z=2`).

**How deep a tap can press.** Every descent has a planned end, `max-press`
below the expected contact, which holds if the trigger never fires.

- *The first tap of a point* expects the contact where the coil reads the bed.
  A coil that reads the bed too low by some distance, and a trigger that does
  not fire, press deeper by that distance: 0.55 mm for 0.3 mm and 0.85 mm for
  0.6 mm, with the default `max-press` of 0.25 mm. Homing by scan refuses a
  coil that is 0.9 mm off. This bound rests on the calibration.
- *A frozen reading* would be wrong by any distance. The proof before the first
  tap of every point excludes it: over a move of 0.5 mm the bed the coil reads
  may move by 0.25 mm at most, and with a frozen reading it moves by the whole
  0.5 mm. If the higher place lies beyond the calibration or the axis, Z goes
  0.5 mm down instead. The reading that gives the expected contact is the first
  of the two, so a coil that freezes later cannot move the end of the descent.
- *Later taps of the point* count from the contact before, so they press at most
  `max-press` and the error of that contact's fit: 0.003 mm for a rigid bed and
  about 0.05 mm for a soft one.

A bed more than `max-press` lower than read is not reached, and the tap fails
with "no contact down to". A coil that drifted to read the bed too high does
this. On the simulated coil a drift of 0.10 mm still works and one of 0.14 mm
fails, less than `max-press` because the trigger needs some travel at full
speed. The tap does not look lower. A larger `max-press` (at most 0.5 mm)
reaches a lower bed, and so does a new calibration.

**A false contact.** A signal that stands still over a band of heights, as at
6 MHz, looks like a contact on the way down and on the way up, at the same
height every time. The contact is therefore compared with where the coil read
the bed at that place (`Expected::check`):

- It may lie at most 0.5 mm above, the largest offset the correction accepts.
- For a procedure and the sensitivity it may lie at most 0.2 mm above when a
  correction is in force and the coil read the bed within 1 mm of
  `scan-height`. The correction leaves up to 0.09 mm there, and a soft contact
  (0.05 mm) and play in the Z drive (0.06 mm) add to it. The bed's difference
  between coil and nozzle does not count, because the coil reads the bed at the
  place that is touched.
- A homing by tap always has the 0.5 mm, because it is there to find what the
  coil drifted since the last one.

A band lower than these limits is not detected: it makes the height wrong by
up to 0.5 mm, or 0.2 mm, and always too high. `arm-height` below the band
avoids it.

**After it** the tapped point is Z 0, and a bed mesh takes its zero there
until Z loses this reference. Three readings above the point then correct
the probe ("Correction"), and the nozzle ends over the point again, at
`start-height`.

## Probing by tap

`METHOD=tap` makes `PROBE`, `probe.at` (`method` `tap`), `BED_MESH_CALIBRATE`,
`Z_TILT_ADJUST` and `QUAD_GANTRY_LEVEL` touch the bed at each of their points
("Tap", `Inner::tap_bed`). It is a choice of the command: `bed-mesh { method }`
does not take it, and without `METHOD` nothing taps.

**The points.** A tap measures the bed under the nozzle. `PROBE X= Y=` touches
it at that X and Y, by default where the nozzle stands. The mesh touches its
grid points. Z tilt and the gantry level touch the bed points that the coil
reads otherwise: for Z tilt those are its nozzle `point`s plus the probe's
`offset`. At each point the coil reads the bed first, so both the coil and the
nozzle have to get there, and while the nozzle taps the coil needs the bed
under it too, `offset` further on.

**Before anything moves** (`Inner::tap_start`) a run is refused for everything
that refuses a homing tap, and for any point out of reach of the nozzle or the
coil, the mesh's zero included. The hotend is checked again before every point
and every tap. The machine is locked while a procedure runs, so a new target
that a client sends takes effect after it.

**The heights** are contacts in Z's reference, plus `adjust`. The correction
("Correction") applies to the coil's reading that says where to expect the
contact, never to a contact. Probing changes no reference, no correction and
no mesh in force. The heights are those of the motors, so a mesh in force does
not change them.

**The way of the nozzle:**

- To the point, the coil goes as for a reading at `scan-height`: guarded, or in
  the first pass of the gantry level at `travel-height` with a guarded search.
- From there the nozzle goes `offset` further, to the bed the coil has just
  read. It goes no lower than it stands and at least `start-height` above that
  bed, so it is clear at both ends, however tilted the bed is.
- After the taps it stands `start-height` above the contact, or at
  `scan-height` if that is higher.
- Before Z tilt moves its motors, Z goes up by the most the bed under the
  nozzle can rise, whichever motor is where. The gantry level's own clearance
  counts from the tapped heights and includes the places the coil gets to.

With `guard-height "off"` the travels at `scan-height` are not watched, as with
every other method.

**The limit on a tilt.** Where a tap starts, the coil has to read within 1 mm
of `start-height`. A bed that rises or falls by more than that over the
probe's `offset` cannot be tapped, and the run ends there.

**A point that fails** ends the run, with the nozzle back up and the point
named. The mesh in force before stays. Levelling undoes its corrections as for
any point that cannot be measured.

**What Z's reference is afterwards.** `PROBE` and the mesh leave it. The mesh is
zero at the bed point where Z is 0: the tapped point after a homing by tap, else
the place under the nozzle at the homing spot. That point is tapped as well and
subtracted, so with a drifted probe the mesh has the bed's shape, while Z 0
keeps the error of the homing by scan. Z tilt and the gantry level home Z by
scan at their end, which drops the tapped point and the correction.

## Correction

A tap finds the bed without the calibration, so readings at known heights
above the tapped point show how far the coil has drifted since it was
calibrated (`kiseki-machine/src/eddy_correction.rs`). A bed mesh subtracts
its reading at the reference point, and so ignores an error that is the
same at every height. Drift is not: it also changes how many hertz a
millimetre is worth.

**Measuring it.** Every homing by tap ends with it, before the tapped point
becomes Z 0. The coil goes over the tapped point by the guarded travel of any bed
measurement. Z rises to 0.5 mm above the highest of the three heights and
comes down through them, because the calibration and the bed measurements
also approach from above. At each height the probe reads as for a bed
measurement, with `settle-ms`, `samples`, `dwell-ms` and `sample-tolerance`
of `probing`. The descent between the heights is not guarded: the tap has
just shown where the bed under the coil is.

The heights, counted from the tapped point, are `scan-height` and 0.5 mm to either side of it. They move
together, and closer to each other if they must, to stay

- at least 1.5 mm above the bed, clear of the height of about 1 mm where the
  Sovol Zero's reading sticks at 6 MHz;
- 0.5 mm below the top of the calibration, so that a drifted reading still
  has a height;
- 0.5 mm below Z's `position-max`.

The first two are heights above the bed, which lies at Z -`adjust`.

A printer that leaves less than 0.5 mm between the lowest and the highest
is refused before anything moves.

**The correction** is the straight line that fits the three readings best:
a reading `h` means the height `s + offset + scale * (h - s)`, with `s` the
`scan-height`. The offset is thus what the probe is off by at the height
where it measures. It includes `adjust`, with the opposite sign.

**What it applies to.** Measured bed heights: `PROBE`, `probe.at`, the bed
mesh by either method, Z tilt, the quad gantry level, the expected contact of
a later tap, and the height shown by `eddy.status`. The homing trigger, the
travel guard, the contact trigger, the check at the start of a tap and the
edges of the calibrated range use the plain calibration, because the
protection of the machine must not rest on a value measured a moment ago.
The code keeps the two apart by type. `FreqMap`, which alone turns a height
into a threshold, does not know the correction, and
`EddyProbeMeasurement::height` is always the plain height. The correction
is applied only inside its own module, which gives out the Z of the bed
(`Inner::bed_under_coil`) and a height to display. Code that measures the bed
has to call the first; code that arms a trigger has nothing to call.

**The plausible range** is an offset of at most 0.5 mm, `adjust` left out, and a scale from 0.75
to 1.25. The two belong together. The signal falls off with the height as
`exp(-h / l)`, with `l` about 2 mm, so a shift of the frequency that makes
the reading wrong by `d` changes the scale by about `d / l`: a quarter for
half a millimetre. Within this range a straight line is good enough. For
such a coil it leaves at most 0.015 mm on a bed that lies within 0.3 mm of
the tapped point's height, and up to 0.09 mm where the bed is 1 mm off.
Beyond the range the error grows quickly, and a calibration at the working
temperature is the better answer. The three readings must also lie within
0.02 mm of the line.

A correction out of range, a failed or noisy reading, or a reading outside
the calibration fails the homing as a failed tap does: Z goes up, and what was
homed before stays homed, with the correction that was in force. An abort or an emergency stop faults the machine. A reading
that freezes shows as an impossible scale, unless it freezes at the last
height.

**How long it lasts.** The correction and the tapped point are one value,
dropped together with Z's reference (`Inner::reference_lost`): by any other
homing of Z, a new calibration, released motors, a fault, a recover, and the
homing by scan that ends a Z tilt or a quad gantry level. Neither counts
while Z is not homed. The correction is never saved. A levelling procedure
that runs after a tap measures with it until its own homing.

**Seeing it.** The homing report has a line with the offset and the scale.
`ks eddy status` shows the same line while the correction is in force, and
both the calibration's height and the corrected one for its reading. In the
API and in macros it is `calibration.eddy.correction`, `null` when there is
none; `last_reading.height_mm` is the corrected height.

## Measuring the sensitivity

`eddy.sensitivity` (`ks eddy sensitivity`) measures which `sensitivity` of the
tap fits a coil (`kiseki-machine/src/tap_sensitivity.rs`). It needs X, Y and Z
homed and everything a tap needs, and works at the Z homing spot, within
`random-distance`.

**The descents.** No contact trigger is armed, so nothing depends on the value
being measured: every descent runs to its planned end at the tap's `speed`,
and is recorded with the lift after it, as a tap's are. A sensor error, an
abort or a lost device ends it as it ends a tap.

1. The search. The first descent ends 1 mm above where the coil reads the bed,
   each further one 0.1 mm lower, until a descent and its lift both show the
   contact at the same height. The coil's reading is proven first, as for a
   tap. The search ends with an error when the two show it at different heights,
   and when two descents running show something of a contact but not all of it:
   only one of the moves shows it, or the signal changes in contact at more
   than 0.8 of its speed above the bed. One such descent is allowed because a
   touch of a few hundredths of a millimetre is too short for one of the fits.
   The contact must lie no higher above the reading than a tap's may ("A false
   contact").
2. Five touches, each planned to `max-press` below the contact before it. Their
   contacts have to agree within `tolerance`, which is checked after each.
3. Three descents that end 0.1 mm above the contact. Those of the search that
   ended at least as far above it count too.

**How deep the search presses.** A touch that either move shows is pressed by
at most about 0.3 mm, however wrong the coil reads. A Z drive with 0.05 mm of
play or more shows a contact on every lift, so the search ends above the bed;
the sensitivity cannot be measured on such a printer. What remains is a bed that
gives way so much that neither move shows anything. Then the search goes on to
its lowest end, `max-press` below the coil's reading, and presses deeper than
`max-press` by as much as the coil reads the bed too low: 0.85 mm at worst in
the simulator, with a coil that was 0.6 mm wrong.

**The replay** (`kiseki_host::sensitivity`). Every value of two significant
digits from 10 Hz to 100 kHz is tried on every descent, with the filter the
device runs (`kiseki_fw_core::contact`) and from the reading at which a tap
would begin to look. A value fits when, in every touch, it fires in contact
before Z slows down, and late enough that the descent, stopped there, shows
the contact as a tap demands; and when it fires in no descent above the bed.
The widest range of such values without a gap is the result. How far Z goes on
after the reading that fires is not known, only its longest time, which the
range assumes. The recommended value is therefore the geometric middle of the
part of the range that would also do if Z stopped at that reading. A range whose upper end is less than 1.7 times
the lower is refused, as is a run in which no value fits. On the Sovol Zero's
recorded descents the range is 390 to 980 Hz with those at 1 mm/s, and wider
at the faster speeds alone. The press given is where the filter fires; the
stop comes on top.

The replay takes seconds on a slow host, longer than a heater's deadline. The
machine is serviced before every value, so heaters stay on, and an abort or a
lost device ends the calculation as it ends a descent.

`eddy.sensitivity_apply` saves the recommended value of the last run in the
saved data and uses it from the next tap on. A value there wins over the
config's, as for every calibration ([config.md](config.md) "Saved data"). The
block holds the tap's `sensitivity` and `adjust` together and counts only while
the config has a `tap` block.

## Saving the live offset

`eddy.offset_apply` (`ks eddy apply-offset`) adds the live Z offset to the tap's
`adjust` and sets the live one to 0 (`kiseki-machine/src/tap_save.rs`). Both
raise Z 0 when positive: homed by tap, the nozzle at G-code Z `h` is
`adjust + offset + h` above the contact. The `adjust` that counts is the one Z
was homed with.

With Z homed, Z's reference moves by the offset at the same time, and so do the
tapped point's correction and the queue's end. Nothing moves, and a G-code Z is
the same height as before, at once and after homing by tap again. The bed mesh
stays. With the motors released after a print there is no reference to move:
the next homing by tap uses the new `adjust`.

It is refused with nothing changed when the last homing of Z was not by tap
(a Z tilt or gantry level ends with one by scan), without a live Z offset, when
`adjust` would be more than 0.5 mm, when Z would lie outside its limits, and,
like the other results that are saved, while a job prints or is paused.

A large `adjust` makes no later homing fail. The limit of the correction leaves
it out, its heights count from the bed, and a tap after a homing by tap expects the contact `adjust` away from
Z 0.

## Bed mesh by static readings, probe-at and Z tilt

Bed mesh, `probe-at` and Z tilt share one bed measurement
(`kiseki-machine/src/probe.rs`, `Inner::measure_bed`); the algorithms are
in [host-architecture.md](host-architecture.md) "Bed mesh" and "Z tilt".
The eddy-specific parts:

- Each point is a stationary reading at the `probing` `scan-height` with
  the coil over the point (the nozzle at point - `offset`), no descent and
  no device trigger; the travel there is guarded (above). After
  `settle-ms`, `samples` readings of `dwell-ms` each are averaged over the
  samples whose whole conversion lies inside the window and mapped through
  the calibration and, after a homing by tap, the correction.
- Refused: any sample with an error flag, any far sample, a mean outside
  the calibrated range, readings that spread more than
  `sample-tolerance`.
- The mesh's zero is one more reading with the coil over the nozzle's
  reference bed point, not an interpolated grid value.
- The config keeps every reading inside the calibration (`scan-height +-
  max-range` within 0.5 mm..`calibrate { height }`; for Z tilt `D` from
  the pivot geometry).
- Z tilt: after corrections Z stays homed, its reference shifted by the
  predicted bed shift under the coil's homing point, and is homed again
  with Z homed, so the approach floor bounds every motion toward the bed;
  any re-homing failure leaves Z unhomed. A reading outside the range is
  refused ("level it by hand first").
- Readings drift with temperature as homing does: measure at printing
  temperature.

## Quad gantry level

The procedure and its clearances are in
[host-architecture.md](host-architecture.md) "Quad gantry level". It takes
the same stationary readings as above, in two ways:

- The first pass travels at `travel-height`, normally above the calibrated
  range. Where the coil sees no bed, one triggered move goes down until it
  reads the range entry height ("Z homing"), and the reading is taken
  there. Such a reading is good enough to correct by, not to finish on.
- Every later pass arrives at each point with the coil at `scan-height`
  over the predicted bed, and reads without a descent. A reading outside
  the range is a gantry that did not move as predicted.

## Bed mesh by scanning

`BED_MESH_CALIBRATE METHOD=scan`, or `bed-mesh { method "scan" }`, reads
each row of the grid in one move instead of stopping at its points
(`kiseki-machine/src/scan.rs`). The bed mesh's grid, its order, its zero,
its range checks and its applying are the static mesh's: only the way a
row's values come about differs.

**The move.** A row is one straight guarded travel at `scan-height` from
its first to its last point, at `scan-speed`, from rest to rest. The
travel to the row's first point is the static mesh's, guarded, at the
`probing` speed. The travel guard is armed on every one of these moves; on
a row its height is the one `scan-speed` needs. A scan with `guard-height
"off"` is refused. The moves use no mesh compensation and no input
shaping.

**Collecting.** The host turns the stream on before the row and takes the
batches while it waits for the move. The device sends full batches only,
so afterwards the host keeps receiving until a sample from after the row's
end has come, for at most 200 ms. The stream is idle again before the host
acts on the outcome, whatever it was. A device already locked out by its
own fault is the exception: it refuses the request.

**Placing.** A sample carries the tick of the middle of its conversion on
the probe's device. The clock models turn it into a tick of each motor's
device (the same tick when the probe is on that device), and the mirror of
the motor's stream gives the motor's position there. The toolhead position
is the kinematics of those. The speed, the acceleration and the time a
sample took to arrive do not enter.

**Values.** Each sample gives a bed height, `toolhead Z - calibrated
height` (corrected after a homing by tap), at the coil's X. The value of a grid point is the least-squares
line through the samples within `w` of it, evaluated at the point:

- `w` is half the grid's X spacing, at most 5 mm.
- At a row's ends the window has one side only. A mean there would be off
  by the bed's slope times half the window. The line is not.
- On a curved bed, `z = a x^2`, the line is off by `a w^2 / 3` inside a row
  and by `a w^2 / 6` at its ends: 0.2 µm for a bowl of 0.3 mm over 117 mm.
- A conversion averages the height over `scan-speed x t_C` of travel, 0.2
  mm at 50 mm/s, which a line does not notice.

**Refused**, with the place in the message and no mesh applied:

- any far or erroring sample, or a height outside the calibrated range,
  anywhere in the row. An erroring sample normally stops the move on the
  device first, which faults the machine as in every guarded travel;
- any sample lost in the row: counted by the device, by the host's queue,
  or by nobody (a gap of more than 2.5 sample periods). Nothing is fitted
  over a hole;
- fewer than 8 samples in a window;
- a motor device that ran late by more than a conversion;
- noise. Four standard errors of the value, from the residuals about the
  line, must not exceed `sample-tolerance`; the progress lines report this
  figure as the spread. The residuals' RMS may not exceed 5 x
  `sample-tolerance`. The rule assumes independent samples, and a slow
  movement is not detected: a simulated 0.03 mm oscillation at 5 to 10 Hz
  was accepted at a row's end with an error of up to 0.040 mm. The daemon's
  stderr has each row's worst spread and worst residual RMS.

**A fast chip clock.** The stream's decimation assumes the nominal chip
clock. With `reference-clock "internal"` the chip can sample faster than
that, and faster than the device can send (266 samples/s); a scan is then
refused for dropped samples: lower `sample-rate` or use `METHOD=static`.

**Limits of `scan-speed`.** A row-end window must hold at least 10 samples
at full speed: `w / scan-speed x stream rate >= 10`, 125 mm/s for 250
samples/s and points at least 10 mm apart. The travel guard's rule must
hold at `scan-speed`. Both are checked when the config loads if it sets
`method "scan"` or `scan-speed`, and before every scan.

**Time.** A row takes its length over `scan-speed`, plus about half a
second to arm and to travel to it. A static point takes its readings, plus
about half a second to settle, arm and travel. So a scan gains most with
many points in a row. With few points far apart and fast travels, a scan
at a low `scan-speed` takes longer than static readings.

**Assumed.** Readings taken while moving equal stationary ones: the
frame's vibration, eddy currents induced by the motion and the motors'
fields do not shift them. `sample_offset_ticks` is right to about a
millisecond (1 ms at 50 mm/s is 0.05 mm along the row, 0.15 µm of height
on a bed sloping 0.3 %).

## Lift-off fit

`kiseki_host::lift_fit::fit_lift` finds the height at which a nozzle
pressed on the bed leaves it, from the toolhead Z and the signal of each
reading of a slow lift. The signal is the raw data or the frequency; its
unit and direction do not matter, and no calibration is used.

While the nozzle presses, the frame unbends and the signal changes little.
Above the contact it follows the height. The model is `a + b (z - c)` below
the contact `c` and `a + d (z - c) + e (z - c)^2` above it. For a fixed `c`
this is linear least squares. `c` is searched over the readings and refined
between the best one's neighbours by golden section, on travel and signal
scaled to about 1.

Only readings taken while the axis rose count, from the lowest point to
1 mm above it. The descent, the rest at the bottom and what follows the
lift may be passed in as well. The limit of 1 mm is there because the
parabola does not follow the coil's curve much further: fitted over 3 mm,
the contact would come out 29 µm low.

It refuses what does not look like a contact (`LiftLimits` defaults):

| refusal | when |
|---|---|
| `BadInput` | a value is not finite, or too large to compute with |
| `TooFewReadings` | fewer than 20 while the axis rose |
| `TooManyReadings` | more than 2000 in that range: the time the fit takes grows with their square |
| `ShortLift` | less than 0.4 mm from the first reading to the last |
| `Outlier` | a reading lies further off the fit than 6 times the noise, and by more than the signal changes over 10 µm of height above the contact. The noise is judged from the median residual, which a few disturbed readings do not raise. No reading is ever dropped to save the fit |
| `AtEdge` | fewer than 3 readings on one side of the contact |
| `TooFewInContact`, `TooFewFree` | fewer than 5 readings below the contact, or 10 above it |
| `ShortContact` | the contact is less than 0.04 mm above the lowest point |
| `NoKink` | one parabola through all the readings fits about as well: no contact, or only noise |
| `SlopesAlike` | the slope in contact is more than 0.8 of the slope above it. A lift that began above the bed shows this too, because the coil's signal flattens with height |

A lift alone cannot show that the nozzle touched the bed. If the coil
starts to rise later than the toolhead's Z says, because of lash in the Z
drive or readings placed late, its signal is flat at first and then
follows the height, exactly as with a contact. `ShortContact` catches less
than 0.04 mm of this. A lift in free air with 0.05 mm or more of Z lash is
accepted, at a height that has nothing to do with the bed. Whoever uses
the fit must check by other means that there was a contact, as the tap
does with its descent. With a real contact the lash is added to the height.

On the simulated coil at 250 readings per second, with a press of 0.15 mm
and a lift of 1 mm, a rigid contact is found about 1 µm low, because a
parabola does not follow the coil's curve exactly. A soft contact is found
lower: the coil already follows part of the travel in the first part of the
press, and the fit puts the contact inside it. It is about 26 µm low with
a share of 0.2 and a knee of 0.05 mm, and 46 µm with 0.5 and 0.1 mm. This
is an offset of the machine, not scatter. With 30 Hz of noise the scatter
(standard deviation) on the softest of these is 1.26 µm at 1 mm/s and
3.0 µm at 5 mm/s.

## Simulator

`kiseki_sim::SimEddyProbe`: frequency `3.0 MHz + 0.3 MHz exp(-(h +
2.75 mm) / 2 mm)` (about 2.5 % spread, like a BTT Eddy), ±5 Hz noise,
conversions at Eq. 7 timing averaging the height over each window, 12 MHz
or 43.4 MHz clocks, amplitude-high above 8 mm (`ahe_above_mm`), faults:
missing chip, bus error, amplitude-low, stuck value, silent, no metal, and
single lost readings (`lose`).
`SimEddyProbeSpec.bus` makes it check the configured bus. The simulated
printer gives the probe the bed model's gap at the coil's X/Y
(`SimPrinter::bed_gap`, with `SimOptions::bed_tilt` and `bed_surface`, so
a Z tilt correction moves what the coil reads) and records the nozzle's
gap and its minimum (`SimPrinter::nozzle_gap`, `min_nozzle_gap`: the
crash check of the guard tests).

With `SimEddyProbeSpec.contact` (`SimNozzleContact`; default none) the
nozzle stops at the bed. From the point where the nozzle's own gap reaches
zero, the coil follows only `share` of the further travel (0: a rigid
stop). Over the first `knee_mm` of the press its share falls evenly from 1
to `share`. The coil's height is its own gap to the bed under it plus what
the contact holds it up by, so the coil may sit beside the nozzle over a
tilted bed. `min_nozzle_gap` and the chip's `min_height` record the
commanded gap, with contact or without. `SimOptions::z_lash` adds play to
the Z drive, which the coil and the contact feel. Without contact the frequency
below height 0 stays at its value for height 0.

`sim::model_calibration` builds a calibration from the model for tests and
`--sim`. Tests:
`kiseki-machine/tests/integration/{probe,eddy_probe,eddy_guard,bed_scan}.rs`.
The simulated chip averages the height over a window that ends when it
delivers a sample, half a poll after the conversion ends, so a scan on it
reads the bed 0.5 ms late.

## Sensor-only devices

`kiseki_fw_core::sensor_only::SensorDevice` is the device logic for a chip
too small for the full device: one eddy probe and, if the config names one,
an accelerometer, no motors, pins, heaters or other sensors, all owned by one
loop. The STM32F042 image of the
Cartographer V3 runs it (`fw/README.md` "STM32F042").

- The configuration check, the sample and batch state and the trigger rule
  are the full device's code, called from both.
- Its answers are those of a full device with no motors, with one exception:
  in the pass in which the host timeout runs out, the full device can still
  send a keepalive or a trip, and this one does not. It reports a queue
  depth of 2, because the host refuses less. Requests for motors, drivers,
  heaters, outputs, LEDs and the other sensors get `UnknownKey`.
- Its messages are encoded and decoded without postcard, in the same bytes
  ([protocol.md](protocol.md#the-sensor-only-devices-codec)).
- The loop calls `sample` for each reading and then `poll`, at least once a
  millisecond. A trigger fires, or faults on a stale or failed reading, in
  `poll`.
- A silent host (the host-loss timer) and an ended link session disarm every
  trigger. The device raises no fault for either: it has nothing to stop. Its
  keepalives end, and with them the motion of the motors' device.

The LDC1612 session is `kiseki_fw_support::ldc1612_poll`, the stepped form of
the shared task under "Firmware". An I2C transfer holds the loop up, for at
most its timeout: 1 ms at 400 kHz, 4 ms at 100 kHz. After a failed transfer
it reports a bus error, which faults an armed trigger, and writes the whole
configuration again before the next reading counts.

**The accelerometer.** Its stream state is the full device's
(`kiseki_fw_core::accel`), its session `kiseki_fw_support::accel_poll`, the
stepped form of the shared sampling task, with the same SPI transactions and
the same errors. An image without an accelerometer has none of it.

- The trigger comes first, by the full device's rules. Arming one ends the
  stream and drops its unsent batches, and no stream starts while one is
  armed. The two sensors have separate buses, so neither refuses the other's
  configuration, and the probe goes on sampling during a stream.
- On CAN, a trigger that fires within about 5 ms of ending a stream can leave
  about 1 ms later than otherwise, because one batch may already be on its way
  out. The modelled worst case from the coil's change to the host is 7.8 ms
  against 6.8 ms, without other traffic on the bus; on USB it is 6.1 ms either
  way.
- With a trigger armed the only accelerometer traffic is a configuration that
  somebody asks for. It takes the loop about 0.1 ms, once. A transfer is given
  up after 0.1 ms.
- One pass reads at most 8 of the chip's FIFO entries.
- At 100 kHz a probe reading holds the loop for 1.35 ms of every 2. While a
  stream runs, the link goes on sending during those transfers; otherwise CAN
  would fall behind at 3200 Hz. With no stream, and so with every armed
  trigger, nothing else runs inside them.
- The loop looks at the accelerometer every 1.6 ms at most, and the FIFO holds
  10 ms at 3200 Hz. A failing probe bus can hold the loop for longer. What the
  FIFO then loses is reported as an overflow, as on every other device.
- 3200 Hz takes half of a 1 Mbit/s CAN bus. A slower bus refuses rates that
  would take more.
- A chip that runs faster than its nominal rate, even by 1.3 %, gives more at
  3200 Hz than CAN's share takes. The device drops the excess samples and
  counts them in the batches' `dropped`. With a chip up to 4 % fast, the
  shaper fit stays good.

The trigger always reaches the motors through the host relay
([triggered-stops.md](triggered-stops.md)). What stops Z:

| event | what stops the motors |
|---|---|
| the coil passes the threshold | the relayed trigger |
| readings stop for `stale_ticks`, or a transfer fails | this device's fault, relayed by the host |
| this device hangs, resets, loses power or its link | the motors' device, 50 ms after the last keepalive |

**Cartographer V3.** The LDC1612 is at address 0x2A with its coil on channel
0. The microcontroller makes its 24 MHz reference on CLKIN from its own
crystal and switches the chip on, at least 3 ms before the first transfer
(the datasheet's wake-up time is 2 ms at most, §6.5). The board file sets
the bus to 100 kHz with the microcontroller's pull-ups, which works with
and without pull-up resistors on the board. A crystal off by a few percent
would scale every height by as much. The image checks it at boot against the
microcontroller's own oscillator and does not start the probe when the two
differ by more than 5 % (`fw/README.md` "STM32F042" gives the error that can
pass).

## Limits

One probe per device, one channel. A single trigger threshold (no
safe-start-time check). No compensation by temperature. With Z unhomed a
probe that never sees the bed travels the whole Z travel (accepted
trade-off above).
