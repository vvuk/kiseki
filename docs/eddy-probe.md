# Eddy-current Z probe (LDC1612)

Status (2026-11-27, bean ksk-g84e): **PROPOSED design; wire types, fw-core
logic, the simulated chip, the config, host calibration and Z homing
implemented and tested end to end on the simulator; the STM32 driver NOT
YET.** Nothing has run on hardware (`docs/hardware-test-queue.md`).

Scope (user decision 2026-11-27): basic support only. Z homing by a
frequency threshold and a calibration run that records the frequency to
height map. No tap detection, bed mesh/scanning or temperature
compensation (beans).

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

## Wire (keys hand-assigned, `docs/protocol.md`)

| message | kind | body |
|---|---|---|
| `kiseki/probe/cfg` (0x30) | request -> `Result<ProbeChipId, ProbeError>` | `ProbeConfig { probe, bus, address, channel, rcount, settlecount, clock_dividers, idrive, clock, deglitch, sample_offset_ticks, stale_ticks }` |
| `kiseki/probe/stream` (0x31) | request -> `Result<(), ProbeError>` | `ProbeStream { probe, decimate }` (0 = off, boots off) |
| `kiseki/probe/batch` (0x4c) | topic device -> host | `ProbeBatch { probe, dropped, count, samples: [ProbeSample { tick, reading }; 4] }` |
| `kiseki/trigger/arm` | (existing) | new `TriggerCondition::Probe { probe, above, threshold, count }` |

`bus` = `ProbeBus::Board(n)` (the board file's n-th `i2c-bus`) or
`ProbeBus::Pins { scl, sda }` (pin codes `(port << 4) | number`, `PB8` =
0x18): the printer config's choice; the device refuses a bus its image
cannot drive with `ProbeError::Bus` (added in the host round, PROPOSED).

`ProbeReading` = `Data(u32)` (MSB << 16 | LSB as read, flags in 31:28),
`Status(u16)` (STATUS with an error bit), `Bus` (I2C failure). New
`GroupError::ProbeNotReady`, `StopCause::ProbeFault`,
`FaultSource::Probe(p)`, `FaultCode::{ProbeError, ProbeStale}`. Worst
batch 52 bytes with header (fits `MIN_LINK_MESSAGE`, one CAN message of 8
frames). Stream bound: at most one batch per `PROBE_BATCH_MIN_MS` = 20 ms
(200 samples/s, about 2.6 kB/s); excess samples are dropped and counted
(`dropped`), so the stream cannot flood the link.

## Device behaviour (fw-core, implemented)

* `kiseki/probe/cfg` checks the register values (ranges above, IDRIVE <=
  31, deglitch in {1, 4, 5, 7}, `stale_ticks` from 1 ms to 2^31), refuses
  while a probe trigger is armed (`Armed`) or a job runs (`Busy`), marks
  the probe unconfigured, and queues a job. Board code takes it
  (`take_probe_job`), writes the registers outside the device lock and
  finishes it (`finish_probe_job`, which sends the reply): only then are
  samples accepted. A failed job (`NoChip`, `WrongChip`, `Bus`) leaves it
  unconfigured.
* Board code pushes every new conversion or error with `probe_sample`
  (constant work under the lock); fw-core stamps it `read_tick -
  sample_offset_ticks` (the host's estimate of the conversion mid-point).
* **Arm** (`TriggerCondition::Probe`): refused with `ProbeNotReady` unless
  the probe is configured and its latest sample is error-free and at most
  `stale_ticks` old; `AlreadyTriggered` if that sample is already past the
  threshold (nozzle already near the bed: the host lifts first);
  `BadParameter` for `count` 0 or > 16 or a threshold >= 2^28.
* **Check** (every motion tick, in `poll` after the motion samples): a new
  sample past the threshold extends the run (the trigger tick is the run's
  first sample tick), one not past resets it; `count` in a row fires
  exactly like a switch (local stop on the same poll, `Triggered`). A new
  sample with any error, or no new sample for more than `stale_ticks`,
  stops the group (`ProbeFault`) and latches a `StopMotion` fault
  (`ProbeError` with the reading's code, or `ProbeStale` with the age):
  never continue blind towards the bed. As strict as the switch path's
  keepalive (that also stops and latches).

## Firmware (STM32, NOT YET)

Planned: async I2C (DMA + interrupts) in a thread-mode task, never in the
motion interrupt; the build includes it when the board file has an
`i2c-bus` (`KISEKI_PROBE=off` leaves it out; EBB36 has none, so its builds
are unchanged). Per poll (1 ms): read STATUS; on UNREADCONVx read
DATAx_MSB then DATAx_LSB; push the reading under the lock with the read
tick. Init per job: RESET_DEV, read the ids (NACK -> `NoChip`), CONFIG
with SLEEP_MODE_EN = 1, the channel registers, ERROR_CONFIG = 0xF8FC
(UR/OR/WD/AH/AL to DATA, the same plus ZC to STATUS), MUX_CONFIG =
0x0208 | deglitch, CONFIG = ACTIVE_CHAN | RP_OVERRIDE_EN | AUTO_AMP_DIS |
REF_CLK_SRC | INTB_DIS | 0x0001 with sleep cleared.

**I2C1 on the SKR Mini E3 V3.0** (PB6 SCL / PB7 SDA, 4.7 kOhm pull-ups,
board file) also carries the on-board AT24C32 EEPROM at 0x50; the firmware
never uses the EEPROM, so the probe task is the bus's only master and the
addresses (0x2A/0x2B) do not collide. No header in the board file exposes
PB6/PB7 ([PIN]): UNVERIFIED where the coil board is wired (EEPROM pads?).
The STM32G0B1 can also route I2C1 to PB8/PB9 (EXP1 pins 4/5); that would
be a board/device-instance change, not done (hardware test entry).

**Reference clock**: a board/config fact. Coil boards made for printers
with an LDC1612 (BTT Eddy Coil style) carry a 12 MHz oscillator on CLKIN
(eddy-ng's generic default; it runs the BTT Eddy at FREF_DIVIDER 2);
others tie CLKIN to GND and need `internal` (43.4 MHz typ., wide
tolerance, still fine because the calibration is in the same units).
VERIFY on the user's board.

## Latency budget and overshoot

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
| poll period + the reads | 1.0 + 0.35 ms |
| thread-mode task latency (executor busy with USB, estimate) | 0.5 ms |
| motion tick (fw-core check, then the same poll stops) | 0.05 ms |
| each extra consecutive sample (`count` > 1) | + 4.0 ms |
| **total, count 1** | **about 8 ms** |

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
monotonic fit.

Procedure, for a machine with no other Z reference: home X and Y, move
to the probe's calibration XY (coil over the bed), the user lowers the
nozzle onto a sheet of paper with a **guarded manual Z jog** (allowed
only in this session, Z unhomed, steps of at most 1 mm at 2 mm/s, a bound
on the total descent; risk: the user can still press the nozzle into the
bed by jogging too far: documented), accepts: that position is Z = 0.
Then the host moves Z up in steps (default 0.1 mm to 5 mm, always
upwards so lead-screw backlash is taken out the same way), dwells 50 ms,
averages 100 ms of samples per height, fits, reports residuals, and
writes the calibration file atomically (temp file + rename).

Calibration data (PROPOSED): a generated `<printer>.probe.kdl` next to
the config, named by the probe node (`calibration "..."`, default that
name); the hand-written config is never rewritten. It records the chip
settings it was made with; a calibration whose settings differ from the
config's is refused, as is a missing one ("run probe-calibrate").

## Z homing (host, implemented; PROPOSED)

Config: `probe "eddy" sensor="main:I2C1" { ... }` plus `axis "z" {
endstop probe="eddy"; homing { direction "min"; speed 5; xy-position ...
} }`. Sequence: X and Y homed, move to the safe XY (coil offset applied),
read the probe stationary: below trigger height + 1 mm (eddy-ng's safe
start offset) -> lift first (bounded); fast approach with the trigger at
the trigger height's DATA, at most (axis travel + 2 x retract), stop;
stationary averaged reading (100 ms) through the map -> set Z from it
(more accurate than the trigger instant: no motion, no timing; expected
within the calibration's RMS plus repeatability, a few µm on the
simulator, tens of µm expected on hardware); retract. Refusals: no or
mismatched calibration, probe not configured or failing, already near the
bed after lifting.

Implementation details (sequence, refusals, error mapping):
`docs/host-architecture.md`, "Homing", and `crates/kiseki-machine/src/probe.rs`.
Wire values the host computes: RCOUNT `round((f_REF / rate - 4) / 16)`
(3000 at the defaults: t_C = 4.0003 ms), SETTLECOUNT `ceil(settle x f_REF
/ 16)` (750), `sample_offset_ticks` = t_C / 2 + 0.5 ms, `stale_ticks` = 4
t_C + 10 ms (26 ms: at most about 0.13 mm of blind travel at 5 mm/s
before the device stops on a stalled probe). Samples are read with the
stream at decimate 1 and only those whose whole conversion lies inside the
dwell window are averaged.

## User procedure (PROPOSED; nothing run on hardware)

Commands are `kiseki-cli --config printers/<x>.kdl machine "<commands>"`
(or the interactive `machine` prompt; `;` separates commands).

1. Check the probe: `machine "probe"` prints the chip ids (0x5449
   0x3055), the calibration state and a reading (frequency, samples,
   errors). Errors here: wiring, `chip address=`, `reference-clock`,
   `drive-current` (hardware tests 90, 91).
2. Before calibrating, the nozzle should be within `max-descent` (20 mm)
   of the bed: `disable`, turn the Z lead screw by hand to about 5 to 10
   mm above the bed (Z is unknown until calibrated: nothing can home it).
3. `machine "home x y; probe-calibrate start"`: homes X and Y, moves to
   `calibration-xy` (the coil over the bed); Z is now unhomed.
4. Paper test: a sheet of paper under the nozzle; `zjog -1` until close,
   then `zjog -0.1`, then `zjog -0.02` until the paper just drags (each
   prints the reading). A step is at most 1 mm; the total descent of the
   session at most `max-descent`. **WARNING: zjog is blind; each step goes
   down by what you type; going too far presses the nozzle into the bed.**
   End with a small upward step if you went too far (it also takes out
   lead-screw backlash in the sweep's direction).
5. `probe-calibrate accept`: this position is Z = 0; the machine sweeps up
   in 0.1 mm steps to 5 mm (settle 50 ms, 100 ms sampling each), fits,
   prints RMS and largest residual, refuses an RMS above 0.05 mm, a map
   that is not monotonic, too small a range or a reading with errors, and
   writes `<printer>.probe.kdl` next to the config (atomically).
   `probe-calibrate abort` gives up (Z stays unhomed).
6. `home z` (or `home`, G28): Z homes with the probe; `probe` at a known Z
   should read that height.

On `--sim` the probe uses a calibration from the simulator's own model
(never the machine's file), and a calibration run writes
`$TMPDIR/kiseki-sim-<printer>.probe.kdl`, never next to the config. Try
it: `kiseki-cli --config printers/ender3-skr-mini.kdl --sim --sim-start
30,30,6 machine "home x y; probe-calibrate start; zjog -1; ...;
probe-calibrate accept; home z"`.

## Simulator (implemented)

`kiseki_sim::SimProbe`: frequency `3.0 MHz + 0.3 MHz exp(-(h + 2.75 mm) /
2 mm)` (about 2.5 % spread, like a BTT Eddy), ±5 Hz noise, conversions at
Eq. 7 timing averaging the height over each window, 12 MHz / 43.4 MHz
clocks, faults: missing chip, bus error, amplitude flag, stuck value,
silent (stale). `SimConfig::probe` adds it as probe 0; `SimHandle::probe`
gives the height source and fault hooks. The simulated printer
(`kiseki_machine::sim`) gives the config's probe the toolhead Z minus
`SimOptions::bed_z` as its height; `sim::model_calibration` /
`with_model_calibration` build a calibration from the model for tests and
`--sim` only. Numbers (`crates/kiseki-machine/tests/probe.rs`, virtual
time): a calibration run by the paper procedure fits 51 points with RMS
0.9 µm (largest 2.4 µm); Z homing then agrees with the true height above
the paper-test zero within 1 µm (stated tolerance 10 µm); overshoot 13 µm
at 5 mm/s; a bus error, amplitude flag or silent stream mid-approach stops
Z within 0.11 mm and faults; a start 1 mm above the bed lifts first; a
probe stuck near the bed lifts once (4 mm) and refuses; a noisy (±20 kHz)
or reversed probe's calibration is refused and nothing is written.

## Limits

One probe per device, one channel. Single trigger threshold (no
safe-start-time check as eddy-ng has). No temperature compensation: a
hot bed shifts the map (eddy-ng recommends calibrating at 50 to 60 °C).
