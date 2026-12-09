---
# ksk-mzha
title: 'Test flake: config_text shares one file per name across parallel test processes'
status: todo
type: bug
created_at: 2026-12-09T01:13:14Z
updated_at: 2026-12-09T01:13:14Z
---

crates/kiseki-machine/tests/common/mod.rs config_text(test, text) writes CARGO_TARGET_TMPDIR/machine-<test>/printer.kdl and loads it. sensorless_z_config() (tests/sensorless.rs) calls it with the fixed name "sensorless-z" from 4 tests; nextest runs them as parallel processes, so one can read the file while another rewrites it: PrinterConfig::load fails (common/mod.rs:88 unwrap). Seen once in cargo test-quick (stall_tune_on_z_does_not_move_x_or_y, 2026-12-09, ksk-on50 branch; passes alone and in its binary). Fix: write to a unique file (process id or a temp dir per call), or write atomically (temp file + rename). Check other fixed-name config_text callers.
