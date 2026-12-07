---
# ksk-maqx
title: 'Resonance slice 3b: simulated ADXL345 (kiseki-sim::accel), plant event handler and end-to-end stream tests'
status: completed
type: task
priority: normal
created_at: 2026-12-07T01:32:10Z
updated_at: 2026-12-07T02:16:54Z
parent: ksk-2xzs
---

Remainder of ksk-qrcv (docs/handoff/ksk-qrcv.md 'What remains'): kiseki-sim::accel (FIFO 32, rate error default +0.7 %, mounting rotation, gravity, 4 mg Gaussian noise, 3.9 mg quantisation, range clamp, overflow from late polls, missing/bus/stuck faults; truth log), SimHal accels count and the sensor task in CoreN::service (job, accel_run, poll every 8 nominal samples, accel_push/accel_event, flush_accel_batches in the EddyProbeFlush slot), the plant in kiseki-machine::sim (World event at 20 kHz, exact per-step solution of a homogeneous linear system with piecewise-linear commanded position: single mode, two masses with modes from eigenvalues, CoreXY cross term; velocity history for the sensor's box filter; runs only when the config declares an accelerometer), SimOptions for the plant and sensor, end-to-end acceptance tests on configs/sim/corexy-accel-ebb36.kdl for each plant form, host loss and device reboot with a stream running, cargo test-quick time before/after (part 1: 208.7 s for 2011 tests, under load), slow list if >= 10 s.

## Summary of Changes

kiseki-sim::accel: simulated ADXL345 (own oscillator in world time with a rate error, default +0.7 %; window-mean acceleration from a velocity source; mounting rotation; gravity; 4 mg Gaussian noise; 3.9 mg/LSB quantisation; full-resolution range clamp; 32-entry FIFO keeping the newest, overflow reported when a poll finds it full; faults missing, wrong id, bus, stuck; truth log and pushed-entry map). The device task in the simulated device (job, FIFO emptied at every new run, poll every 8 nominal periods, push/event) and the flush in the eddy flush slot; SimHal holds an AccelPort only with a sensor. SimHandle::reboot. kiseki_machine::sim::plant: 20 kHz virtual-time event, exact per-step solution (exp(A h) relative to the piecewise-linear command): single mode, two masses with eigenvalue modes (Faddeev-LeVerrier + Durand-Kerner), CoreXY cross term; runs only for a config with an accelerometer, in virtual time; SimOptions::plant and accel_spec. Five end-to-end tests (tests/accel.rs) and 7 unit tests. The simulator showed that four batch buffers dropped up to 7 samples when a late poll drained a full FIFO on top of a partial batch: ACCEL_BUFS is now 5 (fw-core, squashed into the wire commit). ADXL345 facts verified against datasheet Rev. 0 with pages. cargo test-quick unchanged in time at equal load. Handoff: docs/handoff/ksk-qrcv.md Part 2.
