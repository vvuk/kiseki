# Load cell: samples on the monitor

Status: **design. Everything else of the load cell is built
([load-cell.md](../load-cell.md)): the wire, the device trigger, the
firmware reader, the configuration with the speed check, bring-up and
`LOAD_CELL_READ`, Z homing and probing by the contact fit, and the
sample-delay calibration. The samples on the monitor feed and in
recordings are not.** Lific: K-918 (feature), K-1153 (this slice).
Every choice below is **PROPOSED**.

Read first: [load-cell.md](../load-cell.md), [monitor.md](../monitor.md).

## Monitor

The raw readings of every approach (and of `LOAD_CELL_READ`) on the
monitor feed and in recordings, with their ticks, the tare and the fitted
contact, so a hardware run can be looked at afterwards. No sampled probe
is on the feed yet (the eddy probe neither), so this is a new telemetry
record type: it changes the telemetry format and the web front end.

## Not planned here

Calibration to grams, drift compensation and other load-cell ADCs.
