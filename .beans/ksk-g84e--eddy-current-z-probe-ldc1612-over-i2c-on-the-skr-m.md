---
# ksk-g84e
title: 'Eddy-current Z probe: LDC1612 over I2C on the SKR Mini (frequency-threshold homing, calibration run)'
status: completed
type: feature
priority: normal
created_at: 2026-11-28T01:37:13Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

User request 2026-11-27. The Ender 3 has X/Y switches but Z is an eddy-current sensor: a bare LDC1612 coil board wired to the SKR Mini's I2C pins. Scope now: basic support only: (1) firmware I2C driver for the LDC1612 and a sampling task, (2) a frequency-threshold trigger usable as a homing trigger source (stop groups), (3) a calibration run that moves Z and records the frequency-to-height map, (4) Z homing with it from the printer config. No tap support for now.

Reference (user decision 2026-11-27): the user's own eddy-ng at ~/proj/k/ng/eddy-ng may be read in full as a reference (user-granted exception to the clean-room rule; the user chose 'whole directory' knowing three files there also carry Klipper/BIQU copyright). Coordinator's handling: code is written fresh for Kiseki, nothing ported line by line from the three mixed-copyright files (sensor_ldc1612_ng.c, ldc1612_ng.py, probe_eddy_ng.py); chip facts cited from TI's LDC1612 datasheet. Nothing else under ~/proj/k may be read (it is a Klipper tree).

## Progress (round 1, 2026-11-27)

- [x] Design note `docs/eddy-probe.md` (chip facts with SNOSCY9A refs, latency budget, calibration model, homing plan)
- [x] Wire types: `kiseki/eddy-probe/cfg` 0x30, `kiseki/eddy-probe/stream` 0x31, `kiseki/eddy-probe/batch` 0x4c, `TriggerCondition::Probe`, probe faults
- [x] fw-core: probe job/finish, samples, bounded stream, probe trigger (count, stale, error -> stop + StopMotion fault), unit tests
- [x] Simulated LDC1612 (`kiseki_sim::SimProbe`) with faults
- [x] Docs: protocol, triggered-stops, decisions, AGENTS.md (status, index, eddy-ng rule), hardware tests 90-96; deferred beans ksk-6i7g, ksk-3is6, ksk-azb8, ksk-b255, ksk-83g0, ksk-z4ke
- [x] STM32 LDC1612 driver (async I2C task, build.rs probe bus `KISEKI_EDDY_PROBE`, fw-support ldc1612 logic + bus recovery, hardware tests 90a-90f, sizes; bit-bang/INTB deferred to ksk-7j8t)
- [x] Config: `probe` node, `endstop eddy-probe=`, calibration file load/validate
- [x] Host: client probe API, bring-up configuration, `machine "eddy-probe"` readout
- [x] Host: calibration session (guarded manual Z jog, sweep, fit, atomic write)
- [x] Host: probe Z homing (lift-first, approach, stationary read, set Z, retract)
- [x] Sim printer wiring (height source from toolhead Z), ender3 config update, end-to-end tests (calibrate, home within tolerance, error mid-approach, already near bed, no calibration, full print)
- [x] Docs: config.md vocabulary, host-architecture homing, final numbers (host side; STM32 numbers still owed)

## Progress (round 2, host, 2026-11-27, bookmark eddyhost)

Wire change: `ProbeConfig.bus: ProbeBus { Board(n) | Pins { scl, sda } }`
(the printer config's I2C bus choice; the device answers `Bus` for one it
cannot drive). Calibration fit is degree 9 Chebyshev (degree 5 left 16 um
RMS). Sim: Z homing within 1 um of truth; probe faults mid-approach stop
within 0.11 mm and fault. Hardware tests 97-99 ([probe-host]).

## Fix round (2026-11-27, review REVIEW-eddy.md, bookmark eddy)

- [x] 1 Chip flags: `far-flags` (default amplitude-high), ERROR_CONFIG 0xE0FC, `ProbeReading::Far`, `ProbeConfig.far_status`, fw-support `StatusLatch`, fw-core/sim/host handling and tests (VERIFY hw 94)
- [x] 2 No metal: coil-based xy-position + config errors, NotTriggered faults (no retry), sim test, docs and Ender VERIFY comment; bean ksk-qp36 for an early no-change check
- [x] 3 Temperature drift documented (docs, config, ksk-azb8)
- [x] 4 Calibration sweeps top-down (downward approach, never below Z=0), plan unit-tested
- [x] 5 zjog budget across sessions (down, net up, total up), `eddy-probe-calibrate reset-jog`, reset on Z homing
- [x] 6 Re-arm lift: clamped when Z homed, trigger + 1 mm when not; fresh far reading before the retry
- [x] 7 Minors: with_timeout on every bus await, batch bound 15 ms + decimation, reference-clock required, QR fit + derivative check, fsync'd atomic write + writability at start, hardware tests renumbered 90-105, probe-on-another-device sim test
- [ ] Delta review of the fix round
- [ ] Hardware tests 90-105



Delta review round: homed probe approach floor (trigger - 1.5 mm, min 0.3 mm) with fault and advice; probe readout shows far explicitly; procedure step to check a numeric reading near the bed; zjog up bounded by the axis top when Z was known; broken-coil VERIFY plus hardware tests 101 (cut/shorted coil, homed floor), 94 expected fixed, 95 top note; one-sample flag lag documented; offset and far-rehome sim tests; fw-support test command in fw/README.md.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 090 (ksk-tt7q, todo)
- hwtest 098 (ksk-4zed, todo)
