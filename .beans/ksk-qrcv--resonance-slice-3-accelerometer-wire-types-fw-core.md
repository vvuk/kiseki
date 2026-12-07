---
# ksk-qrcv
title: 'Resonance slice 3: accelerometer wire types, fw-core module, simulated plant and sensor'
status: completed
type: task
priority: normal
created_at: 2026-12-06T20:46:28Z
updated_at: 2026-12-07T03:57:40Z
parent: ksk-2xzs
---

Slice 3 of docs/resonance-measurement-proposal.md (sections 3.3, 3.4, 3.7, 5). kiseki/accel/cfg, kiseki/accel/stream, topic kiseki/accel/batch with first/left/tick (64 B worst, SCHEMA_HASH changes), fw-core accel module, kiseki-host client, the sim plant as a World event handler at 20 kHz (single mode, two coupled masses, CoreXY cross-axis term), kiseki-sim::accel, config accelerometer and resonance-test nodes with their bounds. No dependency on other slices.

## Progress (part 1, handed over at the context budget)

Built and green: wire (kiseki/accel/cfg 0x3c, /stream 0x3d, topic /batch 0x50; SCHEMA_HASH changed), fw-core accel module (4 batch buffers, token bucket, stop rules) with 10 tests, kiseki-host client and accel::AccelStream (4 tests), config accelerometer/resonance-test (4 tests), configs/sim/corexy-accel-ebb36.kdl, docs (protocol, config, proposal section 13, 12-status). Remaining in ksk-maqx (sim sensor, plant, end-to-end tests); flash cost on images without the sensor in ksk-po2c. Handoff: docs/handoff/ksk-qrcv.md.

## Summary of Changes

Slice 3 built on the simulator and host (part 1 here, the rest in ksk-maqx and ksk-po2c): accelerometer wire (kiseki/accel/cfg 0x3c, /stream 0x3d, topic /batch 0x50; SCHEMA_HASH changed), fw-core accel module (board-owned AccelPort, five batch buffers, token bucket, stop rules), kiseki-host client and AccelStream assembler with its timing fit, config accelerometer and resonance-test nodes, configs/sim/corexy-accel-ebb36.kdl, simulated ADXL345 and device task, the simulated printer's mechanical plant and end-to-end stream tests; ADXL345 facts verified against datasheet Rev. 0 (slice 5 checks the current revision). Docs: proposal section 3.1 and 13, protocol, developer guide chapters 2, 10 and 12, handoff docs/handoff/ksk-qrcv.md.

## Fix round 1 (review ksk-qrcv-review.md, F1 to F10)

F1: a stream and an armed trigger exclude each other (start refused TriggerArmed; arming ends the stream with a TriggerArmed last batch, unsent batches dropped); bound for the device's own Fault: 6 batches (60 frames), at most 16.2 ms at 1 Mbit/s and 32.4 ms at 500 kbit/s with one frame in flight, measured on the simulated CAN link. F2: AccelStream.seconds, clamped to 120 s, TimeLimit last batch, 0 refused. F3: the device refuses a rate above 50 % of its own CAN bus (BusShare; bit rate from Accelerometers::accel_bus_bit_rate, fails closed on CAN) and its bucket holds that share. F4: Client::accel_start drops old batches; AccelEnd::NewStream. F5, F6 (tightened, mutations proven), F7, F8 (average, per bus), F10 done. Images without the sensor unchanged (EBB36 eddy 392 B left). Details: proposal section 13.1 to 13.4, handoff Fix round 1.
