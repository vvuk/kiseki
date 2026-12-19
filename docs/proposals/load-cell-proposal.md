# Load cell: firmware reader, configuration and probing

Status: **design. The wire, the device trigger in fw-core, the host's
timing, tare and contact fit, the simulator, the firmware reader, the
board-file and printer-config nodes with the speed check, the machine's
configuration of each load cell and `LOAD_CELL_READ` are built
([load-cell.md](../load-cell.md)); homing and probing, the sample delay
calibration and the monitor are not.** Lific: K-918 (feature), K-1146
(reader and configuration), K-1150 (bring-up and `LOAD_CELL_READ`),
K-1151 (the rest). Every
choice below that is not built is **PROPOSED**.

Read first: [load-cell.md](../load-cell.md) (chip facts, wire, device
behaviour, the fit and the sample delay), [eddy-probe.md](../eddy-probe.md)
(the probe integrated the same way), [triggered-stops.md](../triggered-stops.md).

## As built

The firmware reader and the configuration nodes, with the speed check,
are in [load-cell.md](../load-cell.md) "Firmware" and "Configuration";
the machine's configuration at bring-up and recover, and `LOAD_CELL_READ`,
in its "Machine". The printer config's `load-cell` already carries the
approach settings (`probe-speed`, `probe-accel`, `tare-samples`,
`tare-spread`, `sample-delay`) the steps below use. Still to build: the
steps below.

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
