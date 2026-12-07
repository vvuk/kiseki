---
# ksk-po2c
title: Accelerometer state costs 228 B flash / 280 B RAM on images without the sensor
status: completed
type: task
priority: normal
created_at: 2026-12-07T01:32:12Z
updated_at: 2026-12-07T02:16:54Z
parent: ksk-2xzs
---

ksk-qrcv measured the EBB36 CAN image (cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool): text 88 684 -> 88 912, bss 13 224 -> 13 504. Decision 5 asks for no cost without the sensor. The AccelState array lives in LinkCore whatever Accelerometers::ACCEL says, and batch_min_ticks runs in LinkCore::new. Options: board-owned state passed into the entry points (as the LED port), or size the array from the HAL. Measure again after.

## Summary of Changes

The stream state moved out of LinkCore into a board-owned kiseki_fw_core::AccelPort that the HAL lends through Accelerometers::accel_port (default None), as the LED buffers live in the board's LedPort; every accelerometer entry point of LinkCtx takes the HAL; the batch minimum is computed where it is used instead of in LinkCore::new. The three empty impls in fw/ are unchanged (no port, no behaviour). EBB36 CAN image (cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool): base of the branch 88 684 / 168 / 13 224 (text/data/bss), before this fix 88 912 / 168 / 13 504, after 88 772 / 168 / 13 224: RAM back to the base, +88 B of read-only data left, the two ENDPOINTS rows that host_liveness scans on every device (removing them is a protocol-framework change: draft ksk-7rtz). New fw-core test a_board_that_lends_no_port_has_no_accelerometer. Squashed into the wire/fw-core commit.
