# Load cell: firmware reader, configuration and probing

Status: **design. The wire, the device trigger in fw-core, the host's
timing, tare and contact fit, and the simulator are built
([load-cell.md](../load-cell.md)); everything below is not.** Lific:
K-918 (feature), K-1146 (this part). Every choice here is **PROPOSED**.

Read first: [load-cell.md](../load-cell.md) (chip facts, wire, device
behaviour, the fit and the sample delay), [eddy-probe.md](../eddy-probe.md)
(the probe integrated the same way), [triggered-stops.md](../triggered-stops.md).

## Firmware reader

A thread-mode task per load cell, in images built with the load-cell
option:

- It reads the configuration and its generation
  (`LinkCtx::load_cell_config`) and resets the chip whenever the
  generation changes: PD_SCK high well over 60 µs (power-down), then low
  (reset to channel A, gain 128), then the settling time before the first
  reading is trusted.
- It polls DOUT. On data-ready (DOUT low) it clocks out 24 bits, MSB
  first, plus 1 to 3 more pulses for the gain of the next conversion
  (`LoadCellGain::pulses`). Each high phase is about 1 µs with interrupts
  masked only while PD_SCK is high (`critical_section`), so an interrupt
  can never stretch a high phase towards the 60 µs power-down; low phases
  are at least 1 µs with interrupts allowed.
- After the last pulse DOUT must read high; if it does not, the reading
  is `DoutStuckLow` (an open input with a pull-down reads "ready" and all
  zeros).
- With no data-ready for `ready_timeout_us`, it reports `NoDataReady`.
- It passes every reading to `LinkCtx::load_cell_sample` with the read
  tick and the generation it read under.

## Configuration

Board-file and printer-config nodes: the two pins, gain, rate (the RATE
pin's level, which the board fixes), the direction of a press, the
trigger threshold and `count`, the force limit, the number of tare
samples and their allowed spread, the probe speed, and the sample delay
once measured. The SV06 ACE toolhead's cell: PD_SCK PB13, DOUT PB15 with
a pull-down.

**Speed against rate.** Config validation refuses a probe speed whose
travel before the device's stop exceeds an allowed over-travel:
`speed x stop_delay_s(config, rate, tick_rate, count)` at most the
allowed over-travel (a printer-config value with a default of a few
tenths of a millimetre). At 80 SPS and 3 mm/s the longest case is
0.23 mm; at 10 SPS the same speed travels 1.8 mm, so a 10 SPS cell needs
a much slower approach.

## Homing and probing

Z homing, probing, bed mesh and Z tilt through the load cell:

1. Tare right before each approach, at rest (`tare`).
2. Arm `TriggerCondition::LoadCell` and approach at the probe speed.
3. Take the samples read before the stop (`read_before_stop`), with
   their positions from the commanded motion at each sample's tick,
   windowed from the trigger position back by a set travel.
4. Fit the contact (`fit_contact`); a refusal is a probing error, not a
   number.

## Sample delay calibration

The delay from the force to a reading is not in the datasheet
([load-cell.md](../load-cell.md), "Sample delay"). A calibration command
probes one point at two speeds, computes the delay error with
`delay_error_from_two_speeds`, and saves the corrected delay with the
machine's data. Until it has run, the host uses
`assumed_sample_delay_s`; a fixed probe speed keeps the error a
constant offset that the Z offset calibration absorbs.

## Monitor

The samples on the monitor feed and in recordings, as for the eddy
probe.

## Not planned here

Calibration to grams, drift compensation and other load-cell ADCs.
