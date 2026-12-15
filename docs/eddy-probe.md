# Eddy-current Z probe (LDC1612)

Status (2026-11-27, bean ksk-g84e): **PROPOSED design; wire types, fw-core
logic, the simulated chip, the config, host calibration and Z homing
(simulator) and the STM32 driver (`fw/`) are all implemented and tested
(host end to end on the simulator, firmware by unit tests and builds).**
Nothing has run on hardware (hwtest beans).

Scope (user decision 2026-11-27): basic support only. Z homing by a
frequency threshold and a calibration run that records the frequency to
height map. No tap detection, rapid scanning or temperature
compensation (beans). Since 2026-11-28 (ksk-lddy): a bed mesh by static
readings ("Bed mesh by static readings" below).

Sources: TI LDC1612/LDC1614 datasheet SNOSCY9A (December 2014, revised
March 2018) for every chip fact below (section, table, figure or equation
cited); the user's own eddy-ng (`~/proj/k/ng/eddy-ng`) read as a
behavioural reference only (calibration procedure, fit model, default
parameters, homing safety checks). No code was ported from either; the
driver is written from the datasheet.

## Device/host split

Like thermal: **raw values and raw limits on the device, maths on the
host.**

* Device (fw-core + board code): configures the chip with register values
  the host computed, polls it in a thread-mode task, timestamps every
  conversion, streams raw samples on request, and runs the stop-group
  trigger "raw DATA at or above (or at or below) a raw threshold for N
  consecutive samples". It never converts to frequency or height.
* Host: computes the register values from the printer config, converts
  DATA to frequency (Eq. 6) and frequency to height (the calibrated map),
  picks the raw threshold for the home trigger height, runs calibration
  and homing.

## Chip facts used (SNOSCY9A)

* I2C, 400 kbit/s max, 16-bit registers, no clock stretching; address 0x2A
  (ADDR low) / 0x2B (ADDR high) (§7.5.1, Fig. 11/12). Early STOP
  terminations are unsupported (§7.5.2).
* Registers (Fig. 14): DATA0_MSB 0x00, DATA0_LSB 0x01, DATA1 0x02/0x03,
  RCOUNT0/1 0x08/0x09, SETTLECOUNT0/1 0x10/0x11, CLOCK_DIVIDERS0/1
  0x14/0x15, STATUS 0x18, ERROR_CONFIG 0x19, CONFIG 0x1A (reset 0x2801),
  MUX_CONFIG 0x1B (reset 0x020F), RESET_DEV 0x1C, DRIVE_CURRENT0/1
  0x1E/0x1F, MANUFACTURER_ID 0x7E = 0x5449, DEVICE_ID 0x7F = 0x3055.
* DATAx_MSB bits 15:12 = ERR_UR, ERR_OR, ERR_WD, ERR_AE, 11:0 = DATA
  27:16 (Table 1); read MSB then LSB for a coherent value (§7.5.3, Table 2).
* `f_SENSOR = FIN_DIVIDER x f_REF x DATA / 2^28` (Eq. 6, OFFSET 0),
  `f_REF = f_CLK / FREF_DIVIDER` (Table 21). FIN_DIVIDER >= 1, >= 2 above
  8.75 MHz; FREF_DIVIDER >= 1; bits 11:10 zero (Table 21).
* Conversion time `t_C = (RCOUNT x 16 + 4) / f_REF` (Eq. 7); RCOUNT >= 5
  (Table 9), > 8 (Table 43). Settle `t_S = SETTLECOUNT x 16 / f_REF` (Eq.
  9), SETTLECOUNT > 3 (Table 43), `>= Q f_REF / (16 f_SENSOR)` (Eq. 10).
* Single channel: f_REF <= 35 MHz, f_IN = f_SENSOR / FIN_DIVIDER <
  f_REF / 4 (Table 43). Sensor 1 kHz to 10 MHz (§3).
* Internal oscillator 43.4 MHz typical, 35 to 55 MHz, -13 ppm/°C (§6.5);
  CLKIN tied to GND when unused (pin table). CONFIG.REF_CLK_SRC selects
  (Table 27).
* Configure in sleep mode (CONFIG.SLEEP_MODE_EN = 1), then clear it;
  conversions start 16384 / f_INT later (§7.4.1, §7.4.2). CONFIG reserved
  bits 5:0 = 000001, bit 8 = 0 (Table 27). MUX_CONFIG reserved 12:3 =
  00 0100 0001 (Table 28). DEGLITCH codes 1 = 1 MHz, 4 = 3.3 MHz, 5 = 10
  MHz, 7 = 33 MHz (Table 28; Table 45 prints 33 MHz as b011, a datasheet
  inconsistency: Kiseki accepts 7 only and recommends 3.3 or 10 MHz).
* IDRIVE in DRIVE_CURRENTx 15:11 (needs CONFIG.RP_OVERRIDE_EN = 1),
  INIT_IDRIVE 10:6 written 0 (Table 30). Amplitude should be 1.2 to 1.8 V
  (§7.3.5); outside it ERR_AHE/ERR_ALE (Table 25).
* STATUS (Table 25): 15:14 ERR_CHAN, 13 ERR_UR, 12 ERR_OR, 11 ERR_WD, 10
  ERR_AHE, 9 ERR_ALE, 8 ERR_ZC, 6 DRDY, 3:0 UNREADCONV0..3. Error bits
  only update when unmasked in ERROR_CONFIG (Table 26); reading STATUS
  clears them (§8.1.8).
* Watchdog recovery time 5.2 ms (§6.5).
* ERROR_CONFIG (Table 26): bits 15:11 UR/OR/WD/AH/AL_ERR2OUT route those
  errors into the DATA word's flags (one shared ERR_AE bit for both
  amplitude errors, Table 1); bits 7:2 UR/OR/WD/AH/AL/ZC_ERR2INT unmask them
  in STATUS; bit 0 DRDY_2INT.

## Chip error flags (fix round, PROPOSED; VERIFY on hardware)

What each flag means (SNOSCY9A Table 25, Table 26, §7.3.5) and what
Kiseki does with it while a probe trigger is armed (and in readings):

| flag | meaning | conversion value | Kiseki |
|---|---|---|---|
| ERR_UR (13) | conversion under range | invalid | always fatal (also in DATA, bit 31) |
| ERR_OR (12) | conversion over range | invalid | always fatal (DATA bit 30) |
| ERR_WD (11) | watchdog: the sensor stopped oscillating | invalid | always fatal (DATA bit 29) |
| ERR_AHE (10) | amplitude above the upper threshold (~1.8 V, §7.3.5) | a frequency is still measured; the amplitude is out of the recommended range | **tolerated as "far" by default** (`far-flags "amplitude-high"`) |
| ERR_ALE (9) | amplitude below the lower threshold (~1.2 V) | measured, but this is strong damping: near metal or a failing coil | always fatal |
| ERR_ZC (8) | zero count: no zero crossings counted | no measurement | always fatal |

**VERIFY (open or shorted coil):** an open coil leaves only the tank
capacitor and a shorted coil kills the tank; either should stop the
oscillation and report ERR_WD and/or ERR_ZC / under-range, or ERR_ALE as
the amplitude collapses (all fatal), never ERR_AHE alone. This is an
inference from the flag meanings above (SNOSCY9A §7.3.5, Table 25), not a
statement the datasheet makes for these faults; not re-checked against
the datasheet text in this round. Hardware test 101 covers it (cut and
shorted coil). A coil lifted off its mount gives a real ERR_AHE: see "No
metal under the coil".

**One-sample flag lag:** STATUS is read, then DATA. If conversion N
completes clean and conversion N+1 (with AHE or ALE) lands before the
DATA read, N+1's value is pushed with N's (clean) status and the flag
lands on the next sample. So a flag can be attributed one sample late:
ALE is still fatal one poll later; WD/UR/OR on N+1 are caught in the DATA
word itself (ERR2OUT on for those); an AHE conversion's value is far
anyway. The simulator does not reproduce this race.

Why amplitude-high may pass as "far": with a fixed drive current
(`AUTO_AMP_DIS`, `RP_OVERRIDE_EN`) the sensor amplitude rises as eddy-
current losses fall, i.e. as the coil moves away from metal; the chip
still counts the oscillation (the flag reports the drive level, not a
failed conversion: UR/OR/WD are the conversion failures). The user's
eddy-ng behaves the same (its homing check ignores amplitude-high, "the
probe being very far from the build plate"; its docs, `advanced.md`: too
far or too close, the amplitude is out of range and the sensor reports
errors). Without this, Z homing from a normal height (say 20 mm) would
refuse on a real coil.

How it is tolerated, and only as "far":

* ERROR_CONFIG = **0xE0FC**: UR/OR/WD into DATA (so an invalid conversion
  is flagged in its own word), all six into STATUS; AH/AL_ERR2OUT **off**,
  because DATA's single ERR_AE bit cannot tell high from low and a
  tolerated high must never hide a low.
* The firmware reads STATUS before DATA (`ldc1612::StatusLatch`): any
  fatal bit pushes `Status` (an armed trigger stops and faults); a
  tolerated bit is latched and the next conversion read is pushed as
  `EddyProbeReading::Far(bits)` **with no value**. So a tolerated flag can never
  be compared with a threshold or turned into a height.
* fw-core: `Far` is fresh (it resets the stale timer like any sample) and
  "below the threshold" (it arms, and resets a run of past samples); it
  is never `Past`. No sample at all is still stale and stops.
* Host: a stationary reading with any `Far` sample is "far" (above the
  calibrated range), never a height; the post-trigger reading and every
  calibration height must have none (else homing fails / calibration is
  refused: lower the drive current).
* Config: `far-flags "amplitude-high"` (default), or `far-flags` with no
  name = every flag fatal. Naming any other flag is a config error; the
  device also refuses a mask beyond ERR_AHE (`EDDY_PROBE_FAR_ALLOWED`,
  `BadParameter`).

VERIFY on hardware (hardware test queue, "probe far flags"): AHE appears
far from the bed and clears in the calibrated range at the chosen drive
current; STATUS error bits are per conversion (cleared on read, §8.1.8);
DATA bit 28 stays 0 with AH/AL_ERR2OUT off.

## Wire (keys hand-assigned, `docs/protocol.md`)

| message | kind | body |
|---|---|---|
| `kiseki/eddy-probe/cfg` (0x30) | request -> `Result<EddyProbeChipId, EddyProbeError>` | `EddyProbeConfig { probe, bus, bus_mode, address, channel, rcount, settlecount, clock_dividers, idrive, clock, deglitch, sample_offset_ticks, stale_ticks, far_status }` (`bus_mode`: bit 0 100 kHz, bit 1 internal pull-ups, "Firmware") |
| `kiseki/eddy-probe/stream` (0x31) | request -> `Result<(), EddyProbeError>` | `EddyProbeStream { probe, decimate }` (0 = off, boots off) |
| `kiseki/eddy-probe/stats` (0x32) | request `u8` (probe) -> `Result<EddyProbeStats, EddyProbeError>` | `EddyProbeStats { polls, poll_min_us, poll_typical_us, poll_max_us, interval_max_us }`: poll timing since the previous read (ksk-yr89, Firmware) |
| `kiseki/eddy-probe/batch` (0x4c) | topic device -> host | `EddyProbeBatch { probe, dropped, count, samples: [EddyProbeSample { tick, reading }; 4] }` |
| `kiseki/trigger/arm` | (existing) | new `TriggerCondition::Probe { probe, above, threshold, count }` |

`bus` = `EddyProbeBus::Board(n)` (the board file's n-th `i2c-bus`) or
`EddyProbeBus::Pins { scl, sda }` (pin codes `(port << 4) | number`, `PB8` =
0x18): the printer config's choice; the device refuses a bus its image
cannot drive with `EddyProbeError::Bus` (added in the host round, PROPOSED).
The STM32 image drives one bus, fixed at build time; it compares the
requested bus with it (`i2c::check_bus`: board number, or both pin
codes) before any bus traffic, answers `Bus` on a mismatch (no bus
recovery) and logs the pins it was built for. The reply carries no pins,
so the host message says to rebuild the image from the config (`cargo
fw build`, which takes the bus from the config's `i2c-bus`).

`EddyProbeReading` = `Data(u32)` (MSB << 16 | LSB as read, flags in 31:28),
`Status(u16)` (STATUS with a fatal error bit), `Bus` (I2C failure),
`Far(u16)` (a conversion after only tolerated STATUS bits, no value). New
`GroupError::EddyProbeNotReady`, `StopCause::EddyProbeFault`,
`FaultSource::Probe(p)`, `FaultCode::{EddyProbeError, EddyProbeStale}`. Worst
batch 52 bytes with header (fits `MIN_LINK_MESSAGE`, one CAN message of 8
frames). Stream bound: at most one batch per `EDDY_PROBE_BATCH_MIN_MS` = 15 ms
(266 samples/s, about 3.5 kB/s); excess samples are dropped and counted
(`dropped`), so the stream cannot flood the link. The host asks for every
`ceil(rate / 266)`-th sample (1 at the default 250 samples/s, 2 at 500),
so a stationary reading loses nothing to the bound (the fix round raised
it from 20 ms, where about 20 % of the samples were dropped; drops were
periodic in time and independent of the value, so the mean was not
biased, only noisier).

## Device behaviour (fw-core, implemented)

* `kiseki/eddy-probe/cfg` checks the register values (ranges above, IDRIVE <=
  31, deglitch in {1, 4, 5, 7}, `stale_ticks` from 1 ms to 2^31), refuses
  while a probe trigger is armed (`Armed`) or a job runs (`Busy`), marks
  the probe unconfigured, and queues a job. Board code takes it
  (`take_eddy_probe_job`), writes the registers outside the device lock and
  finishes it (`finish_eddy_probe_job`, which sends the reply): only then are
  samples accepted. A failed job (`NoChip`, `WrongChip`, `Bus`) leaves it
  unconfigured.
* Board code pushes every new conversion or error with `eddy_probe_sample`
  (constant work under the lock); fw-core stamps it `read_tick -
  sample_offset_ticks` (the host's estimate of the conversion mid-point).
* **Arm** (`TriggerCondition::Probe`): refused with `EddyProbeNotReady` unless
  the probe is configured and its latest sample is error-free (data or
  `Far`) and at most `stale_ticks` old; `AlreadyTriggered` if that sample is already past the
  threshold (nozzle already near the bed: the host lifts first);
  `BadParameter` for `count` 0 or > 16 or a threshold >= 2^28.
* **Check** (every motion tick, in the fast path of `Device::tick` after
  the motion samples; the batch flush to the host is housekeeping, every
  8th tick, so a `EddyProbeBatch` leaves up to 8 motion ticks later than
  before (400 us at 20 kHz, 800 us in a G0 burst image at 10 kHz); a
  sample arriving while a full batch waits is dropped and counted in
  `dropped`. This costs nothing at any stream rate the link bound allows:
  at most one batch per `EDDY_PROBE_BATCH_MIN_MS` = 15 ms, i.e. 4 samples per
  15 ms, one per 3.75 ms or more, far longer than the 400-800 us wait.
  Only a stream decimated to more than about 1.25-2.5 kHz (one sample per
  800 or 400 us)
  loses extra samples to the wait, and such a stream already loses most
  of its samples to the 15 ms bound, as before the split): a new
  sample past the threshold extends the run (the trigger tick is the run's
  first sample tick), one not past resets it; `count` in a row fires
  exactly like a switch (local stop on the same poll, `Triggered`). A new
  sample with any error, or no new sample for more than `stale_ticks`,
  stops the group (`EddyProbeFault`) and latches a `StopMotion` fault
  (`EddyProbeError` with the reading's code, or `EddyProbeStale` with the age):
  never continue blind towards the bed. As strict as the switch path's
  keepalive (that also stops and latches).

## Firmware (STM32, implemented, not run on hardware)

> Board-declared probes, `from=` and board mode as a config: `docs/board-mode-config-proposal.md` (PROPOSAL, ksk-g6xe).

The LDC1612 driver is one task for both firmware crates (user decision
2026-12-01): `fw/kiseki-fw-support/src/ldc1612_task.rs` (feature
`ldc1612-task`: configure, poll, the session and the outer loop with
recovery, generic over `embedded_hal_async::i2c::I2c`, embassy-time
timeouts; host-tested against a mock bus on embassy-time's mock driver,
`ldc1612_task_tests.rs`). Per chip only the seams:
`fw/kiseki-fw-stm32/src/i2c_bus.rs` (`BusPort`: build the embassy-stm32
driver at the build's clock and pull-ups, give the pins as pulled-up
open-drain GPIOs for the retry pause and the bus clear) and
`fw/kiseki-fw-stm32/src/ldc1612.rs` (`EddyProbeLink`: the
hand-off to fw-core under the device lock); the RP2040 has both in
`fw/kiseki-fw-rp/src/ldc1612.rs` (`docs/rp2040.md`);
`fw/kiseki-fw-support/src/ldc1612.rs` (register logic, STATUS decisions,
poll period, reset delay) and `fw/kiseki-fw-support/src/i2c.rs` (generic
bus logic: timing constants, bus matching, health, recovery, frames;
host-tested). Async embassy-stm32 I2C
(STM32G0B1: DMA1 CH1/CH2 + the I2C interrupt; STM32F103: I2C2 with DMA1
CH4 (TX) and CH5 (RX) and its event and error interrupts, below) at the build's bus clock (400 kHz by
default, 100 kHz as an option, below) in a thread-mode task, never in
the motion interrupt. `eddy_probe_count` is 1 when the build has a
probe bus, 0 otherwise.

* **Bus selection is a build-time choice** (`i2c-bus`, `build.rs`;
  until 2026-12-08 `KISEKI_EDDY_PROBE`, now refused with the new name):
  unset or `off` = no I2C bus and no probe (there is no default bus: user
  decision 2026-12-08, a device opens a bus only when the printer config
  declares it); an `i2c-bus` name; or `<scl>,<sda>` as header references
  (`EXP1.4,EXP1.5`) or `@<pin>`. `cargo fw` derives it from the
  config's `i2c-bus` declaration on the device alone (the board bus's name,
  or `@<scl>,@<sda>`), never from the `eddy-probe` node, which names that
  declaration with `bus=` (a board probe taken by `from=` too); a declared
  bus no probe uses is built in all the same. The RP2040 image (Eddy USB)
  takes a board bus name only (`i2c-bus "LDC-I2C"`). Header pins must be free (not on-board, not a spare output
  pin) and must have a **hardware** I2C function on the STM32G0B1
  (`tables::STM32G0B1_I2C`, from ST DS13560's alternate-function tables
  as encoded in stm32-metapac 21; embassy's pin traits check it again at
  compile time). Their input slots become unavailable. `kiseki/eddy-probe/cfg`
  carries the config's bus (`EddyProbeBus`); the image compares it with the
  bus it was built for (the board's `i2c-bus` number, and the two pin
  codes, so naming the board bus's own pins also matches) and answers
  `EddyProbeError::Bus` on a mismatch, so a config/build mismatch is refused at
  bring-up. Since the build hash folds in the bus pins
  (`docs/firmware-build-proposal.md` slice 4), a printer config's bring-up
  refuses such an image earlier, on its hash, and this device-side check is
  defence in depth; it is reached only with `ks-printer ...
  --allow-firmware-mismatch` (hardware test 91). Ender 3 example config: `i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5"`
  and `i2c-bus "EXP1.4,EXP1.5"`; a coil board on EXP1.8/EXP1.6 (the user's former bare-coil setup,
  whose config was removed 2026-12-03): `scl="main:EXP1.8"
  sda="main:EXP1.6"` and `i2c-bus "EXP1.8,EXP1.6"`.
* **Bus clock and pull-ups are set at run time** (user decision
  2026-12-02, ksk-i5di; it replaces the build options of 2026-12-01).
  The printer config states them on the bus (`i2c-bus { speed-khz 100;
  internal-pull-ups #true }`, or a board file's `i2c-bus` with a printer
  override, `docs/config.md` "I2C buses"); the host sends them as one byte
  in `kiseki/eddy-probe/cfg` (`EddyProbeConfig::bus_mode`, bit 0 standard
  mode, bit 1 internal pull-ups; unchanged on the wire). The shared task
  (`kiseki_fw_support::ldc1612_task`) decodes it
  (`EddyProbeBusMode::from_code`; a byte with an undefined bit is refused
  with `EddyProbeError::Bus`, no traffic) and, when it differs from the mode
  in force, ends the session before any traffic, drops the driver, takes
  the pins as GPIO lines with the new pull-up setting, clears the bus (no
  retry pause, not counted as a failure), builds the driver at the new
  clock and pull-ups (STM32: embassy's `frequency`, `scl_pullup`/
  `sda_pullup` in `Port::open`; RP2040: the same fields of embassy-rp's
  config) and runs the job there. **Power-on default before any
  configuration: 400 kHz, internal pull-ups off, on every chip** (a
  restarted task takes the mode of the configuration fw-core still
  holds). The internal pull-ups are on, on the driver's pins and on the
  GPIO lines held through the retry pause and the bus clear, only when
  the mode asks for them; the RP2040's idle-level log at start reads the
  lines with them off. A configuration fw-core keeps after a failed job at
  another mode is polled at its own mode (the task switches back first).
  The image holds only the pins; the build hash has no term for the clock
  or the pull-ups, so one image serves both modes (and the Eddy USB
  images built with different options in the session of 2026-12-02,
  ksk-ekpa, are one image now). The EBB36 image with the probe bus
  (`i2c-bus "I2C.3,I2C.4"`) grew by about 1 KiB with the run-time
  mode (text + data 122940 bytes, from 121884) and no longer links into
  the 120 KiB Katapult region (60 bytes over; budget ignored for now,
  user 2026-12-02; bean ksk-k1u0).
  Derived from the clock in force (`kiseki_proto::eddy_probe_timing`, shared by the
  firmware and the host): register read 47 bit times = 118 µs at
  400 kHz, **470 µs at 100 kHz**; poll period (a poll = STATUS + DATA
  MSB + LSB, at most three quarters of the period, at least 1 ms) 1 ms
  at 400 kHz, **2 ms at 100 kHz**; per-transfer timeout (eight reads,
  rounded up to 0.5 ms) 1 ms at 400 kHz, **4 ms at 100 kHz**. A poll at
  100 kHz with a 10 µs bit is 3 x 470 = 1.41 ms on the wire: inside the
  2 ms period, far inside the 4 ms conversion and the 26 ms stale
  timeout. **With slow rise the bit is stretched** (about 16 to 17 µs,
  "Latency budget and overshoot"): a poll is about 2.4 ms, longer than
  the period; bus load about
  1.41 ms per conversion plus a 0.47 ms STATUS read per idle poll, about
  47 % of the wire time. The simulator's `SimEddyProbeSpec.bus`
  (default `None`: any bus) does the same when set.
* **Init per job** (outside the device lock): read MANUFACTURER_ID and
  DEVICE_ID (NACK -> `NoChip`, other failures -> `Bus`, other ids ->
  `WrongChip`), RESET_DEV (bit 15), 1 ms, then CONFIG with SLEEP_MODE_EN,
  RCOUNTx, SETTLECOUNTx, CLOCK_DIVIDERSx, DRIVE_CURRENTx (IDRIVE << 11),
  ERROR_CONFIG 0xE0FC ("Chip error flags"), MUX_CONFIG 0x0208 | deglitch, CONFIG = ACTIVE_CHAN
  | RP_OVERRIDE_EN | AUTO_AMP_DIS | REF_CLK_SRC (external) | INTB_DIS |
  0x0001 with sleep cleared (starts conversions). Ids are read before the
  reset, so nothing is written to a chip that is not an LDC161x.
* **Poll rule** (ksk-yr89; user decision 2026-12-01): the period (1 ms at 400 kHz,
  2 ms at 100 kHz) counts from the previous poll's scheduled start, but
  the next poll starts at least a quarter period (`ldc1612::poll_gap_us`:
  250 µs, 500 µs) after the previous one ended (`ldc1612_task::next_poll`).
  A poll that fits three quarters of the period keeps the grid exactly;
  a slower one (slow edges) stretches the period to its own length plus
  the gap, so polls never run back to back and the bus and the executor
  are idle at least the gap every poll. Interval between STATUS reads:
  `max(period, poll + gap)`.
* **Poll timing report** (ksk-yr89): every poll that read DATA reports
  its duration (STATUS start to LSB end) and the longest interval
  between poll starts since the previous report with its reading;
  fw-core keeps minimum, typical (running mean, 1/16) and maximum and
  answers `kiseki/eddy-probe/stats` (0x32, `EddyProbeStats`; each read
  starts a new window, so one reader at a time: a second reader takes
  the first one's window; the window is not reset on reconfiguration or
  a new link session). Shape confirmed by the user 2026-12-01 (a general extra-stats feature is future work, ksk-13jx). Only images with the eddy probe have the
  endpoint (fw-core `EddyProbes::EDDY_PROBE`); the others answer it as an
  unknown key, so its reply encoder (0.7 to 1 KB) costs them nothing.
  Since ksk-npum the same holds for `kiseki/eddy-probe/cfg` and `/stream`
  (an image without the probe bus answers them `UnknownKey`, no longer
  `NoSuchEddyProbe`; about 1.4 KB on the EBB36). The standalone `ks --config ... machine`
  command `eddy-probe` printed it after the reading; since that path was
  removed (slice 6 of `docs/binaries-proposal.md`) nothing shows it (an
  open point of that slice). A poll with DATA is three 47-bit
  reads, so the real SCL period is about `poll / 141` (10 µs = 100 kHz
  nominal), read without a logic analyser.
* **Poll** on that rule while fw-core has
  the probe configured: read STATUS; a fatal error bit pushes
  `Status(v)`; else UNREADCONVx of the channel reads DATAx_MSB then
  DATAx_LSB and pushes `Data(msb << 16 | lsb)` (or `Far` after a tolerated
  bit) stamped with the device tick read right after the transfer,
  before the device lock is taken (`EddyProbeLink::push` on both chips).
  The first poll after a (re)configuration starts right after its last
  register write, with no gap (it usually finds no conversion yet).
* **Faults**: every await on the bus is one register read or write in
  the shared task (`Regs::read16`, `write16`), each wrapped in
  `embassy_time::with_timeout(1 ms)` (4 ms at 100 kHz), so an async DMA/interrupt wait that
  never completes is cut off too (the fix round's answer to the review:
  `Config::timeout` alone bounds only embassy's busy waits on BUSY/START);
  a timeout counts as a bus failure. Those busy waits (up to the timeout) and the
  recovery (about 0.15-0.2 ms on a healthy bus, at most about 0.7 ms)
  run in the executor shared with the supervisor and delay it by that
  much (CPU budget, hardware test queue). On the STM32 even a good
  transfer does not yield throughout: embassy-stm32 0.6.0 awaits the DMA
  but then busy-waits for transfer complete (`wait_tc`) and for BUSY in
  thread mode, about 0.2 ms per register read at 100 kHz (0.3 ms with
  slow edges), 0.55 to 0.9 ms per poll with DATA (as before the shared
  task; the RP2040 driver yields throughout). To be measured by the CPU budget
  hardware test (#103); no fix planned unless that shows a problem. A failed transfer
  pushes `Bus` (an armed trigger stops on it at the next motion tick),
  drops the driver, takes the pins at once as released open-drain GPIOs
  with pull-ups (internal ones on the STM32 always, on the RP2040 as
  built) and holds them so through the 10 ms pause (dropping the driver
  alone would leave them in analog mode on the STM32, pad reset state
  on the RP2040: floating lines on a bus with internal pull-ups only),
  then clears the bus with them (up to 9 SCL clocks at
  100 kHz until SDA is released, then a STOP: `i2c::recover`; each SCL
  release waits for the line to read high, giving up only after at
  least 50 µs (`i2c::RISE_WAIT_US`, ksk-yr89; kept by the user 2026-12-01), before its high half of
  at least 5 µs is counted, so the clocks register on slow internal
  pull-ups; every wait is a deadline on the 1 MHz embassy-time clock
  plus one count, a lower bound in time; about 0.15-0.2 ms on a healthy
  bus, at most about 0.7 ms), rebuilds the driver and rewrites the
  configuration fw-core still holds (a chip that lost power is back in its
  reset state). A dead bus therefore costs about 1 ms of thread time per
  11 ms (4 ms per 14 ms at 100 kHz). If the task stalls completely, fw-core's `stale_ticks` rule stops
  an armed trigger. Link loss cancels a pending job (`cancel_eddy_probe_job`,
  next to `cancel_driver_job`). A transfer cut off by the timeout is
  dropped mid-flight, then the driver; both chip libraries reset the
  peripheral when the next driver is built (embassy-stm32 0.6.0
  `rcc.enable_and_reset` in `I2c::new`, and its transfer drop guard
  disables DMA requests and interrupts; embassy-rp 0.10.0 `reset::reset`
  in `I2c::new_inner`, no drop guard: the block stays mid-transfer until
  the bus clear takes the pins as GPIO and the rebuild resets it), so the
  one recovery path is correct on both (host test
  `a_transfer_that_never_ends_times_out_and_recovers`). On the STM32F1
  every driver build is also preceded by the I2C erratum's busy-flag
  sequence and a full 9-clock recovery (K-614, "Sovol Zero toolhead"
  below).
* **Disabled before it is dropped (STM32, K-617)**: embassy-stm32 0.6.0's
  driver drop only gates the peripheral's clock (`I2CDropGuard::drop`,
  `rcc.disable_without_stop`, `i2c/mod.rs:124`) and leaves it enabled
  (CR1.PE set). On the Sovol Zero toolhead (STM32F103, bench 2026-12-10)
  the first transfer of the next driver then got a NACK on the LDC1612's
  address, although the bus was idle at the drop (CR1 0x401, SR1 and SR2
  0) and `I2c::new` had reset the peripheral; the next transfer on the same
  driver was acknowledged. With the DMA channels shared with the
  accelerometer the task rebuilds the driver at every stream start, so
  every first poll failed (`Bus`), the session ended, the driver was
  rebuilt, and so on: no readings at all. Writing CR1 = 0 before the drop
  cured it (readings at once; an empirical cure: `I2c::new` resets the
  peripheral, yet the first transfer NACKed, and why is not established).
  So the STM32 port's driver (`i2c_bus.rs`,
  `Bus`) writes CR1 to its reset value in its `Drop`, before embassy's
  drop gates the clock, on every session end and after a transfer the
  task gave up on (the STM32 port's `BusPort::Bus` does this). On F1 and G0
  (the families with an eddy-probe bus; ksk-19g5 re-checks the others): on
  the G0, PE = 0 releases the lines and resets the state machines and
  status bits (RM0444 Rev 6, 32.9.1, p. 971). On the F1, PE cleared during
  a communication takes effect only at its end (RM0008 Rev 21, 26.6.1,
  p. 774), and a communication may still be open at the drop after a
  transfer cut off by the timeout and after a NACK (STOP set by embassy,
  maybe not yet on the wire when the task drops the driver; CR1 = 0 may
  withdraw it, and the clock is gated right after). The write does not
  recover those; the bus clear (pins as GPIOs, clocked free) and the next
  driver's RCC reset do, as before the fix, and they leave a clean bus.
  What the enabled, unclocked peripheral put on the wire was not observed
  (no logic analyser on that bench). Ran on hardware, crankyfrank
  toolhead (F103, k617b image, 2026-12-10/11): hwtest 367 (the eddy probe
  reads at the first try after 13 hand-overs with the LIS2DW12, both
  ways; the accelerometer's sample values were not decoded, only that its
  stream arrives) and hwtest 368 (100 kHz: no NoChip after a 400 -> 100
  switch, 48 of 48 reads). K-616 was the same cause. A NACK at 100 kHz
  recovering on the next session was not isolated by those runs.
  The wrapper adds no static RAM (it forwards embassy's futures as they
  are).
* **Clock stretching**: none needed; the LDC1612 does not stretch
  (§7.5.1); the STM32 I2C supports it anyway.
* Not done (bean ksk-7j8t): a bit-banged master (not needed on the SKR or
  EBB36: their header candidates have hardware I2C) and INTB as a
  data-ready line.

**Which pins on the SKR Mini E3 V3.0**: no header exposes I2C1's PB6/PB7
(board file, [PIN]); they carry the on-board AT24C32 EEPROM (0x50) with
4.7 kOhm pull-ups (R75/R76). Header pins with a hardware I2C function
(DS13560 AF tables): **EXP1.4 = PB8 (I2C1_SCL, AF6) and EXP1.5 = PB9
(I2C1_SDA, AF6)**, the recommended wiring (`i2c-bus "EXP1.4,EXP1.5"`),
or EXP1.8 = PA9 (I2C1_SCL) / EXP1.6 = PA10 (I2C1_SDA). Either takes the
EXP1 display header (no Ender display then). The SPI1 header's PA6/PA7
(I2C2/I2C3 at AF8/AF9) are shared with the SD card: not recommended.
EXP1 pin 1 is **5 V**; a bare LDC1612 needs 2.7 to 3.6 V (SNOSCY9A §6.3),
so take 3.3 V from SPI1 pin 7 unless the coil board has its own
regulator. Pull-ups on PB8/PB9: none recorded in the board file
(VERIFY on the schematic and the coil board; `fw/README.md`).

**The user's wiring** (user-stated 2026-12-01, the first run): a BTT
Eddy coil board with its own 12 MHz oscillator and 3.3 V regulator,
LDC1612 at 0x2A, I2C lines at 3.3 V, **no I2C pull-ups on the coil
board and none can be added**: SCL on EXP1 pin 8 (PA9), SDA on EXP1
pin 6 (PA10), 5 V from EXP1 pin 1, GND on pin 2. DS13560 Rev 6 Table 13
(p. 56): PA9 = I2C1_SCL and PA10 = I2C1_SDA at AF6 (also USART1_TX/RX
at AF1; Table 14, p. 57: I2C2 at AF8). The SKR image uses no USART1
(the board file's links: USART2 for the TFT header, USART4 for the TMC
drivers; EXP1 pins 6 and 8 are only labelled RX1/TX1), and
`i2c-bus "EXP1.8,EXP1.6"` resolves to I2C1 on PA9/PA10
(`tables::eddy_probe_bus`, host-tested). Pull-ups: the STM32's internal ones
(`internal-pull-ups #true` on the config's `i2c-bus`), R_PU 25/40/55 kOhm min/typ/max
(DS13560 Rev 6, I/O static characteristics, p. 93), so the bus runs at
100 kHz (`speed-khz 100`). Rise time (30 to 70 %) = 0.847 R C:
with 40 kOhm and a bus capacitance of 50 pF (two pins of about 5 pF,
DS13560 p. 94, the coil board and some 20 to 30 cm of cable, assumed)
about **1.7 µs**, 0.6 µs at best (25 kOhm, 30 pF), 4.7 µs at worst
(55 kOhm, 100 pF). The I2C specification allows at most 1 µs at
100 kHz (standard mode; NXP UM10204, not in `kiseki-docs`), so this bus
is **outside the specification**: it can work because the STM32 master
waits for SCL to rise before counting the high time (clock
synchronisation; the clock just runs slower) and the LDC1612 needs only
0.7 x VDD at its inputs and 100 ns of data set-up (SNOSCY9A §6.6, p. 7);
SDA has the low half of the clock (about 5 µs) to rise. Hardware test
195 first: the digital-only analyser shows the decoded traffic with its
ACKs and the real SCL period (the slow rise shows as a longer period,
"Latency budget and overshoot"); the rise time itself needs an
oscilloscope (optional step there).

**EBB36 V1.2**: its board file has a 4-pin `I2C` header (PB3 SCL, PB4
SDA, 5 V, GND) but no `i2c-bus`, so default EBB36 images have no probe;
`i2c-bus "I2C.3,I2C.4"` builds one on I2C2 (AF8) and fits. Probe on
the toolhead over CAN is bean ksk-b255.

**Sovol Zero toolhead (STM32F103, K-553)**: the LDC1612 on I2C2, SCL
PB10, SDA PB11, the F103's only pin set for I2C2 (DS5792 Rev 13, Table 5,
p. 33; RM0008 Rev 21 section 9.3.9, p. 181, remaps I2C1 only). The F103
builds I2C2 only (`tables::STM32F103_I2C`; `i2c-bus "I2C2"` from the
board bus, or `@PB10,@PB11`), through embassy-stm32 0.6.0's I2C v1
driver (`i2c/v1.rs`: the same `OnDrop` that disables the DMA requests
and interrupts of a transfer dropped mid-flight, as v2's; its async
transfers wait only on interrupts, with no busy wait and no deadline:
`Config::timeout` is used by the blocking and slave paths only, so on the
F103 the task's `with_timeout` per register access is the one bound). Interrupts I2C2_EV and I2C2_ER
(RM0008 Rev 21, Table 63, p. 206), DMA requests fixed on DMA1 channel 4
(TX) and 5 (RX) (Table 78, p. 282). The F103's GPIO has no pull-up on a
pin in open-drain output or alternate-function mode (RM0008 Rev 21,
Table 20, p. 161): the internal pull-ups are never on there, and the
config loader refuses `internal-pull-ups` on an F103 device's bus (the
bus needs resistors on the board or the probe; whether the toolhead has
them is not known: hardware test 360). Image with the eddy probe alone:
`fw/test-configs/full/zero-toolhead-eddy.kdl`; with the LIS2DW12 too:
`fw/test-configs/zero-toolhead-eddy-lis2dw.kdl` (sizes in `fw/README.md`).

**F1 bus bring-up (K-614; not run on hardware, hardware test 360).**
The first image on the toolhead had every configuration refused
`NoChip` (a real NACK) at 0x2a and at 0x2b. The cure found on the bench
was K-617's (the peripheral disabled before its driver is dropped, above);
this bring-up was written before that and is kept as hardening: the
erratum's sequence applies to the F1 regardless. Two gaps: the STM32F1 I2C
erratum on the analog filter that can lock BUSY (ST ES0340 Rev 17,
STM32F101xC/D/E and STM32F103xC/D/E, section 2.9.7, p. 23; the same
text in ES096 Rev 15, STM32F10xx8/B, section 2.8.7, p. 20: the toolhead
MCU reads as `stm32f103xe` in Katapult and as xB in our board notes, so
both are cited) asks for a GPIO sequence that embassy-stm32 0.6.0's v1
`init` does not do (it does SWRST and PE only); and the task's bus clear
(`i2c::recover`) clocks only while SDA reads low, so on an idle bus it
sends a STOP and no clocks, which does not resynchronise a device left
mid-byte with SDA released. On the F1 only, `i2c_bus.rs` `open` (every
session: the first configuration after boot, every recovery and every
bus-mode switch) now runs on the pins as open-drain GPIOs, right before
the driver is built:

1. the erratum's steps 2 to 11 (`i2c::busy_flag_sequence`): both lines
   released and checked high, SDA low (a START), SCL low, SCL released,
   SDA released (a STOP), each level checked as the erratum asks. The
   erratum gives no timing; back to back these edges are a few hundred
   ns apart, which some devices (an LDC1612 among them) miss or take as
   a STOP in the middle of a byte. So every step is followed by at least
   a half bit (5 µs, `HALF_BIT_US`), and every released line gets up to
   `RISE_WAIT_US` to read high, as in the bus clear;
2. a full bus recovery (`i2c::recover_full`): 9 clocks with SDA
   released whatever SDA reads, then a STOP, so every device on the bus
   finishes any byte it was in and sees the STOP at a byte boundary.

A failed check stops the sequence with both lines released
(`SclStuck`, `SdaStuck`, or `NotDriven` for a line that reads high while
pulled low); the recovery runs anyway and a failure is logged only: the
driver is built regardless and a bus that still fails shows on its first
transfer. Both take about 0.25 ms on a healthy bus. The erratum's steps
12 to 15 are embassy's constructor in the erratum's order: pins to
alternate-function open drain, then (after an RCC reset of the
peripheral) SWRST set and cleared and PE set; step 1 (PE off) holds
because the peripheral was never enabled since boot or the previous
driver's drop wrote CR1 = 0 (K-617) and gated its clock. The G0 and RP2040 paths are unchanged
(`i2c::recover` keeps its behaviour; host tests in `i2c.rs`).

### DMA shared with the accelerometer (K-553)

The toolhead's LIS2DW12 on SPI2 has its DMA requests on the same two
channels (SPI2 RX on channel 4, TX on 5; Table 78), and DMA1 has one
request per channel at a time. User decision 2026-12-09: both sensors are
in the toolhead image, **one active at a time**; activating one while
the other holds the channels is refused with an error naming the other;
nothing waits, nothing preempts; a sensor gives the channels back when it
stops. The build accepts both on an F103 only with this sharing
(`build.rs`: `cfg(shared_sensor_dma)`); G0 images are unchanged (their
I2C and SPI DMA channels differ).

* **When each holds the channels** (fw-core, `link.rs`,
  `LinkCtx::eddy_probe_holds_dma`, enabled by
  `EddyProbes::shares_dma_with_accel`): the eddy probe while its
  configuration job runs, its stream is on (`kiseki/eddy-probe/stream`
  with a decimation above 0) or an eddy trigger is armed; the
  accelerometer while its configuration job runs or its stream is on.
  Host link loss and the host-loss timer's expiry end the eddy stream on
  such a device, as they end the accelerometer's (on expiry in
  `flush_accel_batches`, L's chore slot: until it runs, the stream still
  holds and the accelerometer is refused), so a stream left on by a host
  that went silent never holds the channels again once the host is heard.
* **Refusals** (new wire variants, `SCHEMA_HASH` changed):
  `kiseki/eddy-probe/cfg` and a stream start (`decimate` > 0) while the
  accelerometer holds them: `EddyProbeError::AccelActive`;
  `kiseki/accel/cfg` and an accelerometer stream start while the eddy
  probe holds them: `AccelError::EddyProbeActive`. A stream stop is never
  refused. Arming an eddy trigger during an accelerometer stream ends the
  stream as any arming does (`AccelStatus::TriggerArmed`); the eddy probe
  has then no fresh sample and the arming is refused as not ready.
* **The eddy probe samples only while it holds the channels** on such a
  device. The configuration at bring-up writes the chip and releases them;
  the chip keeps converting, unread. The LDC1612 task
  (`ldc1612_task::run`) checks `EddyProbeLink::holds_dma` every loop: not
  held, it ends the session, drops the driver and gives the channels back
  (`BusPort::release`); held again, it takes them (`BusPort::claim`,
  waiting a poll period while the accelerometer task finishes with them)
  and starts a session with the usual bus clear. The accelerometer task
  (`accel_task::run_port`) builds its SPI master only while it has work
  (the start-up standby write, a job, a stream) and gives the channels back
  once the chip is told to stop measuring. The channels themselves (the
  peripheral tokens) live in one `kiseki_fw_support::sensor_dma::DmaShare`
  in `main`, taken and given by a `Claim` in each task; both tasks run in
  one future, so a `Cell` holds them, no `unsafe`.
* **The host holds the eddy probe on** (`kiseki-machine`,
  `Inner::eddy_hold` / `eddy_release`; only when the config puts the eddy
  probe and an accelerometer on one STM32F103 device): every eddy
  measurement, every bed-probing point, eddy Z homing and every triggered
  move with an eddy trigger runs inside a hold. The first hold turns the
  eddy stream on at a decimation of 65 535 (next to no link traffic) and
  waits (`hold_settle`) for a fresh sample (an eddy trigger is armed only
  on one): the accelerometer task's release bound
  (`kiseki_proto::accel_timing::RELEASE_LAG_US`, 12 ms: one poll period at
  800 Hz plus 2 ms; the task's test checks it at every rate and point of
  its poll cycle), for an accelerometer stream stopped just before, plus
  two conversions plus two eddy poll periods plus 5 ms (12 + 2 x 4 + 2 x 1
  + 5 = 27 ms at 250 Hz on a 400 kHz bus); nested holds only count;
  the last release turns the stream off. A measurement inside a hold
  returns the stream to the hold's decimation, not off. On host loss the
  device turns the eddy stream off by itself. The host holds when the
  device says it shares the channels (`Capabilities::sensor_dma_shared` in
  `kiseki/describe`), not from the config, so an image built with both
  sensors and a config that names only the eddy probe still homes. Not
  covered by the wait: an eddy task in its retry pause after an I2C
  failure (the arming is then refused as not ready, a clean refusal).
* **What a user sees**: a resonance measurement while the eddy probe is in
  use, or eddy homing or probing while the accelerometer measures, fails
  before anything moves with a message naming the busy sensor ("the
  accelerometer on the same device is in use ... one sensor at a time").
  On the simulator: `configs/sim/ender3-zero-toolhead.kdl` and
  `kiseki-machine` test `sensor_dma`. Not run on hardware (hardware tests
  360 to 362).

**Reference clock**: a board/config fact, so the config **must** say it
(`reference-clock "external" hz=...` or `reference-clock "internal"`; no
default since the fix round: a wrong clock is self-consistent for the map
but breaks the f_IN < f_REF / 4 check and `max_freq`). Coil boards made for printers
with an LDC1612 (BTT Eddy Coil style) carry a 12 MHz oscillator on CLKIN
(eddy-ng's generic default; it runs the BTT Eddy at FREF_DIVIDER 2);
others tie CLKIN to GND and need `internal` (43.4 MHz typ., wide
tolerance, still fine because the calibration is in the same units).
VERIFY on the user's board. The user's Ender 3 coil board has its own
12 MHz oscillator on CLKIN and a 3.3 V supply (user-stated 2026-12-01;
facts for that printer, not general defaults).

**Dividers with a 12 MHz CLKIN, checked against SNOSCY9A Rev. A**
(2026-12-01): CLKIN 2..40 MHz, duty 40..60 % (6.5 Electrical
Characteristics, p. 6; the loader now refuses an external clock below
2 MHz, it allowed 1 MHz before); single-channel f_REF <= 35 MHz, f_IN <
f_REF / 4, RCOUNT > 8, SETTLECOUNT > 3, FIN_DIVIDER >= 2 for a sensor at
or above 8.75 MHz (Table 43, p. 46; Table 21, p. 24). Kiseki's defaults
FREF_DIVIDER 1, FIN_DIVIDER 2 give f_REF = 12 MHz (inside 35 MHz) and
accept a coil up to 2 x 12 / 4 = 6 MHz; RCOUNT 3000 (> 8), t_C = 4.0 ms
(Eq. 7, p. 20); SETTLECOUNT 750 (> 3; Eq. 9, p. 40: 1 ms, also above
Eq. 10's minimum `Q x f_REF / (16 f_SENSOR)` = 7.5 for a Q of 30 at
3 MHz, an assumed coil). eddy-ng's FREF_DIVIDER 2 (f_REF = 6 MHz) is
also inside the limits but halves the measurable coil frequency (3 MHz
at FIN_DIVIDER 2, too close to a 3 MHz coil) and, at the same 250
samples/s, halves RCOUNT (1500) and so the resolution; Kiseki keeps
FREF_DIVIDER 1 (`fref-divider` sets it). Cadence for the trigger path:
one sample every 4.0 ms against the G0 motion tick of 100 µs, so the
check sees a new sample every 40 ticks; `stale_ticks` = 4 t_C + 10 ms =
26 ms, i.e. six missed conversions before the device stops on a stale
stream; nothing here is outside a datasheet limit, so no default
changed. The coil's real frequency (must be below 6 MHz with these
dividers, and the calibration refuses one within 2 % of it) is checked
on hardware (test 94).

## Latency budget and overshoot

At 400 kHz (the default) as below; at 100 kHz (the user's former bare-coil setup) the poll period is 2 ms and the
three reads take 1.41 ms: the firmware share grows from about 2.0 ms to
about 3.1 ms and the total from about 8 ms to **about 10.1 ms**
(`EddyProbeConfig::stop_latency_s`: 8 ms + 1 ms longer poll + 3 x 352 µs
longer reads). Overshoot at the first run's homing speed of 3 mm/s:
about **30 µm** (40 µm at 4 mm/s, 50 µm at 5 mm/s, the Z max-velocity
there); the speed limit `0.25 x trigger height / latency` is 49.7 mm/s
at a 2 mm trigger, so the 10 mm/s cap still decides. **These 100 kHz numbers assume a 10 µs bit.** On the internal pull-ups
the edges are slow (Firmware, "Rise time") and a slow SCL rise stretches
every bit, because the master counts the high time only after it sees
SCL high. At the documented worst case (55 kOhm, 100 pF: RC 5.5 µs,
about 6.6 µs to the 0.7 VDD level) the SCL period is about 16 to 17 µs,
about **60 kHz effective**: a register read takes about 0.8 ms (47
bits), a STATUS + DATA poll about **2.4 ms**, longer than the 2 ms
period. The poll rule (Firmware, ksk-yr89) then spaces STATUS reads by
the poll plus the 0.5 ms gap: **2.9 ms**, so the firmware share is
2.9 + 2.4 + 0.5 + 0.1 = about **5.9 ms** (3.1 ms at a 10 µs bit) and the
worst stop latency about **12 ms** (6.0 conversion + 5.9); overshoot
about **36 µm at 3 mm/s** (60 µm at 5 mm/s). **A worse bus is not
bounded by these figures**: a transfer is cut off only at the 4 ms
timeout, so a bus slow enough that each register read takes just under
4 ms (heavy capacitance, a marginal pull-up, a slave stretching the
clock) still works and spaces STATUS reads by `3 x 4 + 0.5` = about
**12.5 ms**; the firmware share is then about 25 ms (the `ldc` review
measured this in virtual time), overshoot about 75 µm at 3 mm/s, still
inside the 26 ms stale bound, so an armed trigger is stopped either way.
`ks eddy status` (`eddy.status`) shows such a bus (poll maximum of several ms in
`kiseki/eddy-probe/stats`), and the hardware tests (195, 213) fail a
bus whose maximum poll duration exceeds about 3 ms (a bit slower than
60 kHz effective) instead of accepting it. What holds: STATUS is
read within 2.9 ms of every conversion end (no conversion is skipped;
the latch is read once, no double count), the 4 ms per-transfer
timeout, the 26 ms stale bound; the bus is idle at least 0.5 ms per
poll (load at most 2.4 / 2.9 = 83 % while a conversion is read every
poll, about 47 % at 250 samples/s). The device reports the real poll
duration and interval (`kiseki/eddy-probe/stats`, `ks eddy status`),
so test 195 reads the bit rate and the firmware share directly; the
host's `EddyProbeConfig::stop_latency_s` still uses the 10 µs bit (10.1 ms),
which only affects the homing speed limit's margin (open point,
ksk-yr89 handoff). The sample's
mid-point estimate (`sample_offset_ticks`) uses half the bus's poll
period (1 ms at 100 kHz). The stepped approach ("Approach bounds")
runs steps of at most 1 mm with a 20 ms read between them; with
`max-accel 100` a 1 mm step at 3 mm/s reaches its cruise speed (a
trapezoid: 30 ms to reach 3 mm/s over 0.045 mm), so the trigger fires
at the commanded speed unless it lands in a step's last 0.045 mm.

Defaults (PROPOSED): external 12 MHz, FREF_DIVIDER 1 (f_REF = 12 MHz),
FIN_DIVIDER 2 (f_IN about 1.5 MHz < f_REF / 4 = 3 MHz, Table 43, for a
3 MHz coil), 250 samples/s: RCOUNT 2999, `t_C = (2999 x 16 + 4) / 12 MHz =
3.999 ms` (Eq. 7); SETTLECOUNT 750 (1 ms, Eq. 9; only at start in single
channel mode); IDRIVE 15 (eddy-ng's default for BTT Eddy; VERIFY per coil);
deglitch 10 MHz (eddy-ng's default, above any coil here).

I2C register read (Fig. 12): START, address+W, register, repeated START,
address+R, two data bytes, STOP: about 47 SCL cycles = 118 µs at 400 kHz.
A poll is STATUS (118 µs), plus DATA MSB and LSB on a new conversion (236
µs): 354 µs; bus load at 1 ms polls and 250 samples/s about 18 %.

From the true crossing of the threshold height to the motors stopping
(local path: probe and Z motor on the SKR's device):

| stage | worst |
|---|---|
| conversion: a sample is the mean over `t_C`; on a steady approach the first sample whose mean is past the threshold ends at most 1.5 `t_C` after the crossing | 6.0 ms |
| poll period (firmware: `Timer::at` every 1 ms) + STATUS, MSB, LSB reads (3 x 118 µs on the wire, DMA set-up extra) | 1.0 + 0.4 ms |
| thread-mode task latency (executor busy with USB, estimate) | 0.5 ms |
| motion tick (fw-core check, then the same poll stops) | 0.1 ms (G0 burst, 10 kHz; 0.05 ms at 20 kHz) |
| each extra consecutive sample (`count` > 1) | + 4.0 ms |
| **total, count 1** | **about 8 ms** |

Firmware share (conversion end to the trigger check): at most about
1.0 + 0.5 + 0.4 + 0.1 = **2.0 ms** on a G0 burst image (1.95 ms at
20 kHz) (design analysis of the sampling task, now `ldc1612_task.rs`;
the 0.5 ms task latency is still an estimate, hardware test 100). The
~8 ms total stands.

Overshoot past the trigger height = speed x 8 ms: 40 µm at 5 mm/s, 80 µm
at 10 mm/s. It is harmless (the trigger height is 2 mm above the bed)
and does not enter the result (below). Homing speed limit (PROPOSED):
at most 10 mm/s and at most `0.25 x trigger height / 8 ms`; the trigger
height itself at least 1 mm (eddy-ng's minimum).

The trigger tick is the conversion mid-point estimate
(`sample_offset_ticks` = t_C / 2 + poll / 2); the final Z does not use it.

## Calibration (host, implemented; PROPOSED)

Model (after eddy-ng's `fmap.py`): height as a polynomial in `1/f` over
the calibrated range, `h = P(u)`, `u` = `1/f` mapped to [-1, 1]; least
squares in the Chebyshev basis, degree 9 (eddy-ng also uses 9; the planned
degree 5 left 16 µm RMS on the simulator's exponential model, degree 9
0.9 µm), at least 30 points (51 by default). Checks: RMS residual <=
0.05 mm (eddy-ng's limit), monotonic over the range (h strictly
increasing in `1/f` on a dense grid), frequency spread >= 0.3 % (warning
below, eddy-ng), lowest height <= 0.65 mm and highest >= 2.5 mm (eddy-ng),
f_IN < f_REF / 4. Inverse (height -> threshold DATA): bisection on the
monotonic fit. Numerics (fix round): least squares by Householder QR of
the Chebyshev design matrix (no normal equations, so the condition number
is not squared), refused if R's diagonal spans more than 1e10; monotonic
means the derivative series is positive and the values strictly
increasing on a 20 000-interval grid; the series is never evaluated
outside the calibrated range (`height` returns Below/AboveRange beyond a
2 % slack in `u` and clamps inside it, `freq_at` refuses heights outside).

Procedure, for a machine with no other Z reference: home X and Y, move
to the probe's calibration XY (coil over the bed), the user lowers the
nozzle until it just touches the bed with **force-move** (`FORCE_MOVE
Z=`, `force-move z=`, `machine.force_move`: any distance, Z unhomed, no
budget and no per-move limit, user decision 2026-12-02; risk: the user
can press the nozzle into the bed by moving too far: documented),
accepts: that position is Z = 0.
Then the host moves Z up once to the top point plus 0.5 mm and samples
**top down**: every height from the top (default 5 mm) down to exactly 0
in 0.1 mm steps, each approached **downward**, the direction in which
homing stops before its stationary reading, so lead-screw backlash is
taken up the same way in both (fix round; the earlier upward sweep was
the opposite of homing). Chosen over "overshoot up, come down" per point:
one up move instead of 51, and nothing is ever commanded below the
accepted Z = 0 (the sweep ends at the accepted height, where the
force-moves left the nozzle). Each height: settle 50 ms, average 100 ms of samples; then
fit, report residuals, write the calibration file atomically (temporary
file written and fsynced, renamed, directory fsynced; the temporary file
is removed on error). `eddy.start` (`ks eddy start`) already checks that the
file's directory is writable, so a read-only directory is reported before
the force-moves, not after the sweep.

Calibration data (PROPOSED): a generated `<printer>.eddy-probe.kdl` next to
the config, named by the eddy-probe node (`calibration "..."`, default that
name); the hand-written config is never rewritten. It records the chip
settings it was made with; a calibration whose settings differ from the
config's is refused, as is a missing one ("run eddy-probe-calibrate").

## Z homing (host, implemented; PROPOSED)

Config: `eddy-probe "eddy" bus="probe" { ... }` (with `i2c-bus "probe" ...`) plus `axis "z" {
endstop eddy-probe="eddy"; homing { direction "min"; speed 5; } }`
(`xy-position X Y` optional). Sequence: X and Y homed (refused
otherwise); with `xy-position`, move the coil there (offset applied);
without it, **home in place** (user decision 2026-12-02: no X/Y move),
refused before any motion unless the coil (toolhead X/Y plus `offset`)
lies inside the X/Y limits (`coil_in_limits`; the refusal names the coil
position and the limits and a `G1` move that puts the coil over the
middle of the limits; when X and Y homed earlier in the same call, the
error says every axis is unhomed and names `G28 X Y`, the `G1`, then
`G28 Z`; nothing is moved into bounds, no fault: "we can
add that later", bean ksk-omuz). Consequence: right after X/Y homing the
toolhead is at the X/Y home corner, where an offset coil is usually
outside the limits (Ender 3 bench: coil X-35 Y-5), so a plain `home` /
`G28` homes X and Y and then fails at Z, which unhomes X and Y again
(a failure after motion unhomes every axis, user decision 2026-12-06);
`home x y`, move, then `home z`; then
read the probe stationary (it must be plausible for the calibration):
below trigger height + 1 mm (eddy-ng's safe start offset) -> lift first
(bounded); approach: while the reading is far or above the calibrated
range, **one continuous triggered move** at the homing speed with the
device trigger at the **range entry height** (1 mm below the top of the
calibration, 4 mm on the Ender 3); from there checked steps of at most
1 mm with the trigger at the trigger height's DATA, the reading checked
between steps; with Z unhomed the whole approach may run the Z travel
plus `2 x retract` (254 mm on the Ender 3), or a tighter
`home-max-approach` when set ("Approach bounds"; user decision
2026-12-02, ksk-k3gr), stop;
stationary averaged reading (100 ms) through the map -> set Z from it
(more accurate than the trigger instant: no motion, no timing; expected
within the calibration's RMS plus repeatability, a few µm on the
simulator, tens of µm expected on hardware); retract. Refusals: no or
mismatched calibration, probe not configured or failing, already near the
bed after lifting.

**Coil position** (fix round): for probe homing `xy-position` (and
`calibration-xy`) is where the **coil** goes; the nozzle goes there minus
`offset`. Config load refuses a config where the coil point or the nozzle
point is outside the X/Y limits. `xy-position` is optional (user
decision 2026-12-02); `calibration-xy` defaults to it and must be given
when it is absent (calibration still goes to a stated place). Bed mesh,
Z tilt and `probing` still require `xy-position` (the mesh is zero
there). Homing in place measures the bed under the coil where it is:
the calibration was made at one place, so Z 0 follows the bed's shape at
the homing spot (a tilted or warped bed gives a different Z 0 at each
spot; with a mesh, home at the fixed `xy-position`). The X/Y limits are
the only bed geometry known: a coil inside them but off the metal (an
edge, a clip) is not detected and, with the Z travel bound, the nozzle
reaches the bed (the accepted trade-off below). The move to
`xy-position` is guarded by the travel guard (slice 2 of
[eddy-travel-guard-proposal.md](eddy-travel-guard-proposal.md), unless
`probing { guard-height "off" }`): when the coil already reads within the
guard height (+ 0.25 mm) before it, Z first lifts by the homing lift
(blind when Z is not homed) and must then read farther; a bed that comes
within the guard height under the coil on the way stops the move, and Z
homing fails with the guard's message after motion: in `G28` every axis
is then unhomed. With Z not homed the guard lifts Z blind at most once
until Z homes (the lift before the move and the one after a stop
together, each counted before it runs; a daemon restart starts the count
afresh); after that a homing that would need the lift is refused before
it moves ("Z did not move"), and a stop leaves Z where it stopped, its
message then saying to raise Z before homing (the proposal's "As built:
slice 2" and its follow-up).

**Already past the trigger at arm** (the reading was far a moment ago):
one bounded lift, then a fresh stationary reading that must be far, then
one retry; a second `AlreadyTriggered` refuses. With Z homed before this
homing the lift is `2 x retract` clamped to the axis maximum (refused when
less than 0.1 mm is left); with Z unknown one blind lift of
`home-trigger-height + 1 mm` (`REARM_LIFT_MARGIN`; 3 mm on the Ender 3).
(For the far move, a reading past the range entry height at arm is not
this case: nothing moved, the reading is in range, and the checked steps
start.)

### The far move (ksk-k3gr, PROPOSED)

User decision 2026-12-02: "the 10mm limit is not good, we need to remove
that. The toolhead will routinely be higher than that -- at the end of a
print it'll be at whatever height the print ended at. We need to be able
to reliably home from 200+mm." The user also asked why Z homing moved in
steps instead of one smooth Z motion: before this change the whole
approach was 1 mm triggered steps with a 20 ms reading between them.

How it runs (`home_eddy_probe_run`, `approach_move`, `approach_entry`):

* While no in-range height has been read (`prev` is none: the reading is
  far, amplitude-high, or numeric above the calibrated range), the next
  move is **one triggered move over all of the bound that is left**, at
  the homing speed and acceleration, with the device trigger armed at the
  range entry height `h_hi - min(1 mm, (h_hi - trig) / 2)` (`h_hi` the
  top of the calibration): strictly between the trigger height and the
  top of the range, so the stationary reading after the stop lies inside
  the range.
* It ends by that trigger (normal: the reading entered the range), or at
  the end of the bound (the machine faults: "did not see the bed").
  After the trigger a 20 ms stationary reading: inside the range it
  becomes the first in-range height and the checked steps follow (with
  the trigger at the trigger height); at or below the trigger height it
  ends the approach (the stationary check below decides); far or above
  the range after an entry trigger is a fault ("crossed the range entry
  height ... then read far"). An unconfirmed stop with every motor
  already at rest at the end of the far move (the ksk-94fx at-rest case)
  is treated like an entry stop, not as the end of the approach: the
  trigger was armed at the entry height, not the trigger height
  (`far_move_entered`, review ksk-k3gr finding 3; a note is reported).
* Once in range, today's checked steps (below) run unchanged; on the
  Ender 3 the range is 5 mm, so from the entry height (4 mm) to the
  trigger height (2 mm) that is three or four short steps.
* Z homed before: the same far move, bounded by the homed floor (the
  move never goes below the floor of the known Z), so a homing from a
  high known Z is one smooth move too.

Why the far move stops at the range entry instead of running to the
trigger height (the smaller-risk choice, PROPOSED): a move armed at the
trigger height from a far start would pass through the whole calibrated
range without a host check; a reading that froze inside the range during
that move (a stuck chip or stream value that keeps arriving fresh) would
then run the nozzle into the bed. Stopping at the entry keeps every
in-range check of "Approach bounds" (frozen reading, coil lifted, steps
longer than believed) where it applies. Cost: one extra stop at about
4 mm.

Overshoot of the entry stop: the trigger fires while moving at the full
homing speed; the overshoot is speed x stop latency ("Latency budget and
overshoot": about 8 ms on the mainboard, about 5 to 11 ms through the
host relay, `docs/rp2040.md`): about 0.05 mm at 5 mm/s against 1 mm of
range above the entry height and 2 mm to the trigger height. The homing
speed limit rule already bounds the same overshoot at the trigger
height. Z is never set from the trigger instant: the final Z comes from
the stationary reading after the last stop, as before.

What the armed trigger does on the device during the long move (fw-core
`motion.rs` `eddy_probe_check`): a far (amplitude-high) sample counts as
"not past" (no trigger, resets nothing else); a sample with an error code
stops the motors with `StopCause::EddyProbeFault` (`EddyProbeError`); no
new sample within the configured stale bound stops them with
`EddyProbeStale`; so a frozen or erroring **stream** still ends the far
move on the device. A frozen **value** that keeps arriving as fresh
samples, or readings that stay far, do not: that is the trade-off below.

Keepalive over a 40 s move (200 mm at 5 mm/s): the triggered move is
queued whole (one constant-speed stretch: few segments, well inside
`queue_depth`), the host's wait loop keeps sending `kiseki/host/alive`
to every device and the relay keepalive to the motor device while it
waits, and thermal control runs (`run_with_idle`). Simulated: homing from
200 mm takes 42.3 s on one device and 42.5 s with the probe on a
motorless Eddy USB device (`home_from_200_mm_*`); a probe device whose
link goes silent mid-move (up-link delayed by 5 s) has the motor device
stop Z on its own keepalive within the bound (0.22 mm after the cut at
5 mm/s; `probe_device_lost_mid_far_move_stops_the_motor_device`).

### Approach bounds: a probe that does not see the bed (ksk-qp36; ksk-k3gr)

Hazard: a probe that answers but does not see the bed approach never
triggers, and the approach drives the nozzle into the bed. Causes: no
metal under the coil (a wrong `xy-position` or `offset`, the spring steel
sheet removed from a non-metal bed), a coil lifted off its mount or
unplugged at the coil end while the chip answers, every reading
amplitude-high ("far") down to the bed (too much `drive-current`, a
thinner sheet than at calibration, a hot bed, a coil moved up), a frozen
value (chip or stream stuck), a reading far outside the calibration (a
wrong `reference-clock`, dividers or calibration file). Errors and a
stopped stream are caught on the device (device stop, "Device
behaviour").

**Accepted trade-off (user decision 2026-12-02):** with Z unhomed,
**nothing by distance stops a probe that never sees the bed** before the
end of the Z travel. From ksk-qp36 to ksk-k3gr a default
`home-max-approach` of 10 mm bounded it; that default is gone, because
the toolhead is routinely far higher than 10 mm (a print ends at any
height) and homing must work from 200 mm and more. The bound with Z
unhomed is now the Z travel plus `2 x retract` (254 mm on the Ender 3,
about 51 s at 5 mm/s), or `home-max-approach` if the user sets a tighter
one. Hazards that are therefore **no longer bounded** short of that (all
accepted by the user, 2026-12-02; `docs/decisions.md` row "Wrong Z
direction from a far start" for the last one):

* no metal under the coil (wrong `xy-position` or `offset`, sheet off a
  non-metal bed): the nozzle is driven into the bed;
* the coil unplugged at the coil end or lifted off its mount while the
  chip still answers, before the reading enters the range (during the
  far move): the same;
* every reading far down to the bed (drive current, sheet, hot bed,
  coil moved up): the same;
* a value frozen far or above the range: the same;
* Z moving the wrong way (`invert-direction` wrong) from a far start:
  the far move drives Z up into its top end for the rest of the bound
  (before ksk-k3gr 10 mm). Accepted by the user 2026-12-02; what
  protects is hardware test 191 (direction checked first).

What limits the damage: the motors' current limit (the force), the
reading checks once in range, and the operator. The procedure: check
`eddy-probe` reads a numeric height with the nozzle a few mm above the
bed before the first homing on a new setup, and watch the first homings.

Mechanisms and bounds (all on the host, `kiseki-machine/src/eddy_probe.rs`):

| hazard | mechanism | bound |
|---|---|---|
| start reading implausible for the calibration | refused before any motion: a numeric reading must lie within one calibrated span (`f_hi - f_lo`) below the calibration's lowest or above its highest frequency (`plausible_start`); far (amplitude-high) is plausible; an error reading was already refused | no motion |
| reading never in range (always far, or numeric above the range: no metal, lifted coil, stuck far value) | with Z unhomed the far move runs to the end of the Z travel plus `2 x retract` (or `home-max-approach` when set) and the machine faults; with Z homed the existing floor (`trigger height - 1.5 mm` of the known Z, at least 0.3 mm) | **not bounded short of the Z travel** with Z unhomed (accepted trade-off above); the homed floor with Z homed (also the re-homing after Z tilt corrections, which keeps Z homed with its reference shifted by the predicted bed shift: "Z tilt with the eddy probe") |
| reading enters the range during the far move, then does not follow the bed | the far move stops at the range entry height; the stationary reading after it must be inside the range (far or above the range: fault) | the entry stop's overshoot (about 0.05 mm at 5 mm/s), then the step checks below |
| reading in range but not following the bed (frozen value, coil lifted mid-approach) | below the entry height the approach is a series of steps of at most 1 mm and at most half the trigger height, each with the device trigger armed, and of at most a **third of the trigger height once the last in-range height is within two steps of it** (`approach_step_at`, fix round); between steps a stationary 20 ms reading; once a height is in range, every step of `d` mm must lower it by at least `0.5 d` (and at most `2 d + 0.1 mm`, below), and it may not go back to far (`approach_progress`); else stop and fault | a freeze during a step can pass that step's check (the step really moved the height at least `0.5 d` before it froze) and let one more step run: the worst case is `trig - 0.5 d1 - d2` above the bed. With near-trigger steps of `trig / 3` that is at least **half the trigger height** (1.0 mm on the Ender 3; the review measured 0.60 mm with 1 mm steps before the fix) **minus the noise on the reading that sets `prev`**, which subtracts directly: there is no margin beyond that (an optional `trig / 4` near step would buy some, not built). Simulated, noise-free, over six start heights (the phase of the steps) x freeze points every 0.05 mm from 2.75 mm down to the trigger height: lowest stop 1.110 mm (the delta review's dense sweep; the earlier 1.33 mm was a coarse-sweep artefact) |
| Z steps longer than the config believes (a wrong `rotation-distance` or microsteps) | once in range, a step of `d` mm may lower the height by at most `2 d + 0.1 mm` (`APPROACH_MAX_RATIO`), else stop and fault ("check the Z `rotation-distance`") | caught when two in-range readings exist below the entry height (steps up to about 3x too long); a far start is one move that the device stops at the entry height whatever the step length, and steps much longer jump from the entry to past the trigger in one step: the device trigger still stops Z at the trigger height (homing is then right), but **every millimetre bound here (the travel bound, 1 mm steps, the lifts) is in believed millimetres**. Precondition: rotation distance verified with a ruler (hardware test 191) |
| Z moves the wrong way (`invert-direction` wrong) | in range: the first step raises the height, fault; far: the far move drives Z up into its top end for the rest of the bound (no longer bounded by 10 mm: accepted by the user 2026-12-02); the **lifts are blind** (near-bed lift 4 mm, re-arm lift 3 mm with Z unhomed, the calibration sweep's 5.5 mm) and would move down | not bounded by the probe. Precondition: direction verified (hardware test 191) before any probe homing or calibration; in the first-run order 191 comes before every test that lifts (95, 96, 98) |
| repeated attempts | none needed: each `recover` + `home z` starts from where Z stopped with the same bound (the Z travel), which already covers any start height; there is no "raise Z first" rule (ksk-k3gr) | as one attempt |
| the drivers release (a Z that drops when not energised) | none in the probe: the motors release when the daemon or a one-shot ends, on `disable`, an estop, M84, 5 s after host loss, a device-side `Shutdown`-severity fault (host loss and the firmware self-checks of docs/protocol.md; they release every driver with or without a heater) and `faulted-release-timeout` after a host-raised fault | the carriage falls onto the bed. The first-run config sets `faulted-release-timeout "off"`; the procedure keeps every Z step under **one running daemon** and supports the carriage before it stops ("User procedure"; bean ksk-p09v for a general answer) |
| host stalls during the approach | in the steps, each step is a complete bounded triggered move: the device runs at most the one step it holds, armed, then stops; during the far move the device holds the whole far move, armed: the trigger at the entry height still stops it on the device, errors and a stale stream still stop it, and a host lost for longer than the device's host-loss timeout (5 s) halts it (with `host-loss-timeout "off"` nothing of that kind ends it: it runs to the entry trigger, an error or the planned end of the far move, which lies inside the unhomed approach bound); with the probe on another device a stalled relay stops it within the relay keepalive (about 50 ms) | 1 mm of travel in the steps; during the far move the device's own stops: with one device and the whole host stalled (the `kiseki/host/alive` thread too) the far move runs on until the 5 s host-loss timer, **25 mm at 5 mm/s, 50 mm at the 10 mm/s limit** (the device's entry trigger still stops it at the bed, so not a bed hazard); if only the homing thread stalls, `kiseki/host/alive` keeps the device alive and only the device trigger or the end of the bound ends the move |

Less than one Z microstep of approach left (to the homed floor or of the
unhomed bound) counts as none: such a step runs one microstep or none,
which no reading can judge, so the approach ends with the bound's fault
instead of a progress-check fault on a sub-resolution step. Once the
reading is in range the limit is 0.05 mm (`APPROACH_MIN_STEP`, K-488): a
last step of a few microsteps cannot show the fall the progress check
wants against the reading's noise and would end as "stuck"; the approach
ends with the bound's fault instead, at most 0.05 mm above the bound.

Device or host: these checks are on the host; the device trigger, the
error and stale stops and the keepalive are the device's. Nothing here
needed a device-side change, so the wire, fw-core and the images are
unchanged (image build hashes unchanged).

What the bounds do **not** cover (besides the preconditions in the
table: Z direction and rotation distance verified, test 191, and the
accepted trade-off above): a numeric reading that moves
but with the wrong slope (a wrong calibration file for this coil but
within the plausible span) is caught only by the agreement check after
the trigger (-0.5/+0.25 mm). Plausibility is a coarse check: one span
is a guess about how far a real coil's free-air frequency lies below
the calibrated top (on the simulator 4.8 kHz below a 69 kHz span);
hardware test 194 checks it.

A step whose trigger the motor device never confirmed
(`StopUnconfirmed`) faults the machine, with one exception (ksk-94fx,
PROPOSED): when every member's position at the trigger tick is its
planned end and every motor stands there (`at_trigger == planned_end ==
final_position`), the trigger came after the step had finished and there
was nothing to stop, so the approach ends normally and the stationary
reading sets Z (checked against the trigger height as for any arrival).
The event is reported in the homing notes (the `G28` reply, the `machine.home` result) with the stop-path detail. Why it is safe: the position
at the trigger tick equals the planned end only if the converted trigger
tick lies at or after the start of the step's last sample, so a real
stop failure is misread only for a trigger within the conversion error
(about 1 ms) of the step's end, where the motor covers well under 1 um;
and the step is queued whole, so the travel is bounded by the step
whatever the stop path does. A motor stopped short or a trigger earlier
in the step (the motor ran on to its end) still faults, as does any
other unconfirmed stop. The case came from a trigger after the step's
wait had ended, between the mainboard's disarm and the eddy device's:
the relayed stop found nothing armed on the mainboard. Since ksk-38qu
the sensor device is disarmed first (`docs/triggered-stops.md`), which
closes that gap: the same timing now ends with an ordinary trigger
(`eddy_probe_trigger_after_the_step_with_the_motors_at_rest_homes`
sweeps it). The exception stays for a stop lost on its way to the motor
device; its predicate has unit tests (`at_rest_tests`).

Cost: the far move runs at the homing speed without a pause; below the
entry height each step stops, reads for 20 ms plus the stream delay, and
re-arms. On the simulator a homing from 200 mm above the bed takes
42.3 s (198 mm at 5 mm/s is 39.6 s; the rest is the entry stop, the
steps, the stationary readings and the retract). The trigger check
during a step is unchanged (overshoot and latency as above).

Simulated (`crates/kiseki-machine/tests/integration/eddy_probe.rs`):
`trigger_never_comes_ends_at_the_z_travel_and_faults` (always far,
default bound: one move of exactly 254 mm, fault naming the Z travel),
`coil_lifted_during_the_far_move_runs_to_the_bound` (the accepted
trade-off), `home_from_200_mm_on_one_device` and
`home_from_200_mm_with_the_probe_on_a_motorless_usb_device` (42.3 s and
42.5 s), `far_start_then_in_range_steps_and_rehome_works` (no pause
above the entry height; a second `home z` at once works),
`start_in_range_homes_with_steps`,
`probe_device_lost_mid_far_move_stops_the_motor_device`,
`no_metal_under_the_coil_stops_at_the_unhomed_bound_and_faults` (always
far, `home-max-approach 10` set: stops after exactly 10 mm), `valid_free_air_reading_stops_at_the_unhomed_bound`
(simulated fault `NoMetal`: valid free-air readings, the same bound), 
`implausible_start_reading_is_refused_before_motion` (a 16 MHz CLKIN
under a 12 MHz config), `stuck_in_range_reading_stops_after_one_step`
(fault `Stuck` before the start), `reading_frozen_mid_approach_stops_above_the_bed`
(frozen at 3.2 mm: stops at 2.67 mm), `reading_frozen_just_above_the_trigger_stops_above_half_the_trigger_height`
(dense sweep: six start heights x freeze points every 0.05 mm from
2.75 mm down to the trigger height; every stop at or above half the
trigger height, 1.0 mm; lowest 1.110 mm, 1.123 mm since ksk-k3gr with the starts moved into the range (4.35 to 4.9 mm: a far start always ends its continuous move at the same entry height, so the phase must come from in-range starts); the test also asserts the sweep
gets within 0.2 mm of the bound),
`steps_longer_than_believed_stop_the_approach` (steps 2.5x longer than
the config believes: stops 2.3 mm above the bed with the rotation
distance named), `coil_lifted_mid_approach_stops`
(fault `Far` at 4.0 mm: stops at 3.0 mm),
`homed_rehome_with_an_eddy_probe_always_far_stops_above_the_bed` (homed floor);
the faults during a moving step still stop on the device
(`*_mid_approach_stops_and_faults`, injected while a step moves).

**Every reading "far" (amplitude-high) with metal under the coil**:
too much `drive-current`, a different (thinner) sheet than at
calibration, a hot bed (higher resistivity, less eddy loss, more
amplitude) or a coil moved up on its mount can keep amplitude-high set
all the way down to the bed. Calibration only proves amplitude-high was
absent in 0..5 mm at calibration time. `eddy-probe` shows `far
(amplitude-high)` explicitly: before the first `home z` (and after
changing the sheet, the drive current or the coil mount), hold the
nozzle a few mm above the bed with `eddy-probe` and confirm a numeric height
appears. With Z homed the floor applies: reaching it without a trigger
faults; the message names both causes (the probe does not see the bed,
or the known Z is wrong) and how to home over the full travel (release
the motors, Z becomes unhomed, check `eddy-probe` near the bed, home).

### Temperature drift (no compensation: user decision 2026-12-01)

The coil's and the bed's conductivity change with temperature, so the
frequency at a given height drifts. eddy-ng's docs (`tap.md`) put the
difference between the sensor's height and the real one, hot vs. the
calibration temperature, at "usually less than 1 mm", and call its probe
homing coarse. **Kiseki does not compensate for it and will not** (user
decision 2026-12-01; bean ksk-azb8 scrapped): calibration and homing are
done at whatever temperature the user chooses, and the drift between
them is ignored. It is not detected either: the trigger and the
stationary reading use the same map, so a drifted map still passes the
-0.5/+0.25 mm agreement check, and Z is set wrong by the drift (up to
about 1 mm by eddy-ng's account). Calibrating and homing at the same
temperature keeps that error small; that is the user's choice.

### Probe on another device than the Z motors

Allowed: the trigger goes through the host relay (`docs/triggered-
stops.md`), as for a switch on another device. Tested on the simulator
with the CoreXY/EBB36 layout (probe on the toolhead, four Z motors on the
mainboard: `eddy_probe_on_another_device_than_the_z_motors`). The stop latency
then adds the relay path (link round trip); the homing speed limit is
not changed for it yet (hardware test queue).

Implementation details (sequence, refusals, error mapping):
`docs/host-architecture.md`, "Homing", and `crates/kiseki-machine/src/probe.rs`.
Wire values the host computes: RCOUNT `round((f_REF / rate - 4) / 16)`
(3000 at the defaults: t_C = 4.0003 ms), SETTLECOUNT `ceil(settle x f_REF
/ 16)` (750), `sample_offset_ticks` = t_C / 2 + poll / 2, `stale_ticks` = 4
t_C + 10 ms (26 ms: at most about 0.13 mm of blind travel at 5 mm/s
before the device stops on a stalled probe). `sample_offset_ticks` uses
half the bus's poll period: 0.5 ms at 400 kHz, 1 ms at 100 kHz. Samples are read with the
stream at decimate 1 and only those whose whole conversion lies inside the
dwell window are averaged.

## User procedure (PROPOSED; nothing run on hardware)

User decision 2026-12-02 (ksk-nbu7): Z is brought to the bed by
**force-move**, a general machine command, not part of the calibration:
G-code `FORCE_MOVE X=<mm> Y=<mm> Z=<mm>`, daemon `machine.force_move {x, y, z}` and
`ks force-move z=-5`. Distances are relative, homed or
not; there is no budget, no per-move limit and no direction check: any
value is accepted and the user answers for it. Every axis it moves
becomes unhomed. It moves at 5 mm/s by default (`speed=MM/S` overrides it on every
surface; user decision 2026-12-02), capped by the configured axis and
toolhead limits (on the Ender 3 Z that is the Z axis's `max-velocity`). During a calibration session X/Y force-moves are
refused like other X/Y motion (the sweep runs at the calibration X/Y).

**Through the web page** `#/calibration` (simulator only, hardware test
243): step 1 "Move the sensor over the bed, then start" with the button
"Start eddy sensor calibration" (X and Y homed first; start moves the
coil to `calibration-xy` and unhomes Z); step 2: two rows of Z buttons
(+0.05 to +25 mm, and the same down), each click one force-move, until
the nozzle just touches the bed, then Confirm (or Abort); step 3: the
calibration moves run and the result is shown, then Home Z.

**Through the daemon CLI** (simulator only, hardware tests 239 to 242):
`ks` `enable`, `home x y`, `eddy status`, `eddy start`,
`force-move z=-<mm>` until the nozzle touches the bed, `eddy accept` (or
`eddy abort`), then `home z` at once (no reload or restart). `eddy
accept` names the open session; an accept naming another (an old page)
is refused `state` and nothing moves. During a session X/Y motion is
refused (machine layer, CLI too); `disable`/M84, `reload` and
`reconnect` run and end the session.

**Step by step, through the daemon** (the standalone `ks --config
... machine` session this section first described was removed in slice 6
of `docs/binaries-proposal.md`):

**One running daemon** (review finding 1; the user's Z is belted
through a geared motor and **drops** when the drivers release). The
drivers release on `disable`, an estop and M84/M18, when the daemon
stops, 5 s after the host program dies (device host-loss timeout), and
`faulted-release-timeout` after a fault (600 s by default; the first-run
config sets it `"off"`: a faulted machine then holds its motors until
the user acts). A client that ends releases nothing. So every Z step
below runs under **one** daemon:

```
ks-printer serve --config configs/printers/ender3-skr-mini-eddy.kdl
ks console          # in another terminal: one command per line
```

1. `enable`, then `home x y`.
2. Check the probe: `eddy status` prints the chip ids (0x5449 0x3055), the
   calibration state and a reading (frequency, samples, errors). Errors
   here: wiring, `chip address=`, `reference-clock`, `drive-current`,
   bus clock and pull-ups (hardware tests 195, 90, 94).
3. `eddy start`: moves to `calibration-xy` (the coil over
   the bed); Z is now unhomed.
4. `force-move z=-<mm>` until the nozzle just touches the bed: large
   steps while the gap is clearly larger, then `z=-0.1`, `z=-0.05`; a
   small upward step if you went too far. **WARNING: force-move is blind
   and unlimited; each move goes exactly as far as you type; too far
   presses the nozzle into the bed.**
5. `eddy accept`: this position is Z = 0; the machine goes up
   to 5.5 mm and samples every 0.1 mm on the way down to 0 (settle 50 ms,
   100 ms sampling each), fits, prints RMS and largest residual,
   refuses an RMS above 0.05 mm, a map that is not monotonic, too small
   a range or a reading with errors, and writes `<printer>.eddy-probe.kdl`
   next to the config (atomically). Z is left unhomed at about 0 mm.
   `eddy abort` gives up (Z stays unhomed).
6. Before the first `home z`: raise the nozzle a few mm (`force-move
   z=3`) and run `eddy status`: a numeric height must appear. `far
   (amplitude-high)` there means homing would not trigger (lower
   `drive-current`, check the sheet and coil; "No metal under the coil").
7. `home z` from any height: Z moves down in one
   continuous move until the probe reads about 4 mm, then in short
   checked steps ("Z homing", "The far move"); `eddy status` at a known Z
   should read that height. Watch the first homings: a probe that does
   not see the bed is not stopped by distance before the end of the Z
   travel ("Approach bounds", accepted trade-off). After a fault, fix
   the cause, `recover` and `home z` again from where Z stopped.
   Without `xy-position` (homing in place) the coil must be over the bed
   where the head is: after `home x y` (or as part of `home`, G28) the
   head sits at the X/Y home corner, where the coil (toolhead +
   `offset`) is usually outside the X/Y limits, so `home z` is refused
   (nothing moves) and a plain `home`/G28 fails at Z after X and Y homed,
   leaving every axis unhomed. Home X and Y, move (`G1 X157.5
   Y127.5`), then `home z`; or set `xy-position`. An automatic move
   before Z homing will come with pre- and post-home commands (bean
   ksk-omuz).
8. End: `disable` (or stop the daemon): the motors release (the Ender
   3's belted Z settles; minor, user note).

Calibration and homing are done at whatever temperature you choose; no
temperature compensation ("Temperature drift").

On `--sim` the probe uses a calibration from the simulator's own model
(never the machine's file), and a calibration run writes
`$TMPDIR/kiseki-sim-<printer>.eddy-probe.kdl`, never next to the config. Try
it: `ks-printer serve --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim
--sim-start 30,30,6`, then `ks home x y`, `ks eddy start`,
`ks force-move z=-5` ..., `ks eddy accept`, `ks home z`.

## Bed mesh by static readings (implemented, PROPOSED, 2026-11-28, ksk-lddy)

> Built ([bed-probing-proposal.md](bed-probing-proposal.md), slices a
> and b, ksk-owpg and ksk-61mc): these readings are the eddy side of the
> one bed measurement (`crates/kiseki-machine/src/probe.rs`,
> `Inner::measure_bed`) that the mesh, `probe-at` and Z tilt share ("Z
> tilt with the eddy probe" below).

The bed mesh ([host-architecture.md](host-architecture.md), "Bed mesh";
config `probing` and `bed-mesh`) with the eddy probe as the Z endstop
measures each grid point without a descent and without a device trigger:

1. Z to the `probing` `scan-height` (the reading height, e.g. 2.5 mm), then
   across at `speed` with the coil over the grid point (the nozzle at
   point - `offset`); the toolhead stops. The travel across is guarded
   (the eddy travel guard, ksk-3mdo,
   [eddy-travel-guard-proposal.md](eddy-travel-guard-proposal.md)): one
   triggered move of the X/Y motors with this device trigger armed at the
   guard height of that travel (the larger of `guard-height`, default
   `min(1.0, (scan-height - D) / 2)`, and what `guard-slope`, default
   2.5 %, needs in its direction); a bed that comes that
   close under the coil on the way stops the travel and refuses the
   measurement (the machine Ready, Z lifted, the stopped X/Y axes unhomed
   when the stop came above 50 mm/s); an erroring or stale stream during
   the travel stops it and faults the machine, as in Z homing; far
   readings are ignored. The Z move down to `scan-height` before it is
   guarded the same way (slice 2); with `guard-height "off"` neither is.
2. Wait `settle-ms` (the machine serviced), then `samples` readings, each
   `Inner::eddy_probe_measure(dwell-ms)`: the device streams samples, the host
   averages those whose whole conversion lies after the call (the path Z
   homing and `eddy-probe` use) and maps the mean frequency through the
   calibration.
3. Refused (no mesh applied): any sample with an error flag, any "far"
   sample (amplitude-high tolerated by `far-flags`: no bed seen), a mean
   below or above the calibrated range, readings that spread more than
   `sample-tolerance`. An uncalibrated probe cannot get here (Z homing
   refuses first); the run checks it anyway.
4. After the grid, one more averaged reading with the coil over the
   nozzle's reference bed point (under the nozzle at its homing point,
   generally not a grid point) gives the mesh's zero directly: the grid
   is shifted by that value, not by the interpolated one (which carried
   the bilinear error at the off-grid point, 7.5 µm in the simulator
   with a 20 mm offset, into every grid value).
5. The point's value is the motor Z minus the mean height: the bed
   surface's Z in the frame Z homing set from such a reading at the
   homing point.

`ks probe-at X Y` (API `probe.at`) takes the same measurement at
one point (steps 1 to 3 and 5; the refusals do not mention the mesh) and
answers `kind "eddy"`; it is refused before anything moves when the probe
is not working, not calibrated, or a calibration session is open.

The config keeps `scan-height - max-range >= 0.5 mm` and `scan-height + max-range <=
calibrate { height }`, so for every mesh the run accepts each reading lies
inside the calibration. No continuous scan while moving (bean ksk-3is6).
TEMPERATURE: the readings drift with coil and bed temperature exactly as
homing does ("Temperature drift"): a mesh measured cold and used hot can
be off by up to the drift's spatial variation; measure at printing
temperature. Simulator: the eddy probe sees `SimOptions::bed_tilt` and
`bed_surface` at the coil X/Y; a 5 x 5 mesh of a bowl, twist and bumps
matches the injected surface within 1 µm (two 100 ms readings per point).
Nothing of this has run on hardware (hardware test 146).

## Z tilt with the eddy probe (implemented, PROPOSED, ksk-61mc)

`Z_TILT_ADJUST` with the eddy probe as the Z endstop
([host-architecture.md](host-architecture.md) "Z tilt", "With the eddy
probe"; config [config.md](config.md) "Z tilt"): each point is the
stationary reading above (no descent), at the coil (point + `offset`),
relative to the bed under the coil at the Z homing `xy-position`. The
config keeps every reading of a bed within one round's `max-correction`
inside the calibration (`scan-height +- D` within 0.5..`calibrate { height }`,
`D` from the pivot geometry); a reading outside the calibrated range at
run time is refused ("level it by hand first") and undoes the run's
corrections when there were any. After corrections Z stays homed, its
reference shifted by the bed shift the corrections predict under the
coil's homing point (the plane through the pivots' applied totals there),
and is homed again by the procedure above ("Z homing") with Z homed: the
approach floor (`home-trigger-height - 1.5 mm` of the shifted Z, at least
0.3 mm, "Approach bounds") bounds every motion toward the bed, a coil
that fails during the re-homing included (the first build unhomed Z
first, and a far coil then ran the whole unhomed bound into the bed).
Any re-homing failure leaves Z unhomed. Simulator: `configs/sim/trident-eddy.kdl` (the
coil on the EBB36's I2C header, the Z motors on the Manta: the homing stop
goes through the relay); measured numbers in host-architecture.md.
Nothing has run on hardware (hwtests 290, 291).

## Simulator (implemented)

`kiseki_sim::SimEddyProbe`: frequency `3.0 MHz + 0.3 MHz exp(-(h + 2.75 mm) /
2 mm)` (about 2.5 % spread, like a BTT Eddy), ±5 Hz noise, conversions at
Eq. 7 timing averaging the height over each window, 12 MHz / 43.4 MHz
clocks, amplitude-high above 8 mm nozzle height (`ahe_above_mm`: `Far`
when tolerated, else a `Status` error), faults: missing chip, bus error,
amplitude-low, stuck value, silent (stale). `SimConfig::probe` adds it as probe 0; `SimHandle::probe`
gives the height source and fault hooks. The simulated printer
(`kiseki_machine::sim`) gives the config's probe the bed model's gap at
the coil's X/Y (toolhead X/Y plus the probe `offset`) minus
`SimOptions::bed_z` as its height: the plane through the Z motors' own
positions at the `z-tilt` pivots (the toolhead Z when there is no
`z-tilt`), plus `SimOptions::bed_tilt` and `bed_surface` (`Bed::gap`,
the same gap a switch probe sees; `SimPrinter::bed_gap`), so a Z tilt
correction moves what the coil reads; `sim::model_calibration` /
`with_model_calibration` build a calibration from the model for tests and
`--sim` only. The same closure records the gap under the NOZZLE (the
same bed at the toolhead's X/Y) and its minimum over the run
(`SimPrinter::nozzle_gap`, `min_nozzle_gap`, `reset_min_nozzle_gap`; in
virtual time, once reset, also every 100 µs by its own event chain, so
the minimum does not depend on when the coil samples):
the crash check of the travel guard's tests (`tests/integration/eddy_guard.rs`;
`min_height` of the simulated chip is the coil's). Numbers (`crates/kiseki-machine/tests/integration/probe.rs`, virtual
time): a calibration run by the paper procedure fits 51 points with RMS
0.9 µm (largest 2.4 µm); Z homing then agrees with the true height above
the paper-test zero within 1 µm (stated tolerance 10 µm); overshoot 13 µm
at 5 mm/s; a bus error, amplitude flag or silent stream mid-approach stops
Z within 0.11 mm and faults; a start 1 mm above the bed lifts first; a
probe stuck near the bed lifts once (4 mm) and refuses; a noisy (±20 kHz)
or reversed probe's calibration is refused and nothing is written.

## Limits

One probe per device, one channel. Single trigger threshold (no
safe-start-time check as eddy-ng has). No temperature compensation, by
decision (see "Temperature drift": up to about 1 mm, undetected). With Z unhomed a
probe that never sees the bed travels the whole Z travel (accepted
trade-off, user decision 2026-12-02; "Approach bounds"): nothing knows
where the bed is.

## Planned: BTT Eddy USB as a second device (bean ksk-aqh1)

Later work, nothing built: the BTT Eddy USB (an RP2040 with the
LDC1612 on the same board) as a second Kiseki device next to the
mainboard, after the I2C coil board on the SKR has run (user decision
2026-12-01). Z homing would then go through the host relay ("Probe on
another device than the Z motors").
