---
# ksk-npum
title: 'Shrink the EBB36 firmware image: compile out unserved endpoints, logging off by default'
status: completed
type: feature
priority: normal
created_at: 2026-12-06T01:24:41Z
updated_at: 2026-12-06T01:57:58Z
---

Shrink the EBB36 (128 KiB STM32G0B1CB, CAN) firmware image. Approved
2026-12-05.

Two parts:

- **Part 1** (every board, no wire change, SCHEMA_HASH unchanged): compile
  out endpoints an image cannot serve: the eddy probe config and stream
  endpoints (no probe bus), the sensor configuration endpoint and the
  sensor chore (no sensors), and the pin-toggle schedule (no host pins).
  They answer `UnknownKey` (user decision 2026-12-05: no special error).
- **Part 2**: defmt logging off by default on boards with flash <= 128
  KiB; back on through `firmware { log }` / `KISEKI_LOG`. The EBB36
  returns to the common 85 % budget.

hwtest beans: ksk-nsy9 (265), ksk-ck9n (266). Idea beans: ksk-awie
(leaner codec), ksk-khi4 (classic-only CAN).

- [x] Part 1: eddy probe config/stream endpoints gated on `EddyProbes::EDDY_PROBE`
- [x] Part 1: `Sensors::SENSORS` const; sensor endpoint + chore gated
- [x] Part 1: pin-toggle schedule gated on zero host pins (`PIN_SLOTS` 0)
- [x] fw-core tests: no-probe / no-sensor / no-pin HAL answers as decided
- [x] Part 2: `OptionKey::Log` (KISEKI_LOG), config `firmware { log }`, hash
- [x] Part 2: DEFMT_LOG default by flash size; build.rs check; tool + direct path byte-identical
- [x] Part 2: logger/panic/status compiled out as far as defmt allows
- [x] EBB36 budget back to 85 %; measure probe image
- [x] Docs (fw/README.md, config.md, user guide, status, decisions)
- [x] Checks green

## Summary of Changes

Part 1 (fw-core, every board): `link.rs` answers `kiseki/eddy-probe/cfg`
and `/stream` only when `EddyProbes::EDDY_PROBE` (stats already was),
`kiseki/sensor/cfg` only when the new `Sensors::SENSORS` (default false;
the simulator and the sensor test mock set true), `kiseki/pin/toggle` only
when the schedule has slots (`P > 0`); the house and motion cores' arms
for those commands and the sensor chore are compiled out the same way.
STM32 `PIN_SLOTS` is 0 without `KISEKI_SPARE_PINS`; RP2040 `PIN_SLOTS` 0.
Others answer `UnknownKey`. No host change (user decision 2026-12-05).

Part 2: `OptionKey::Log` (`KISEKI_LOG`, options-file `log`, `on`/`off`),
in the build hash, always derived (`firmware { log #true|#false }`, else
the default by resolved flash size: `kiseki_board::build_options::
log_default`, `SMALL_FLASH_KIB` = 128). `cargo build-fw` sets `DEFMT_LOG`
(`off`/`info`) next to `KISEKI_BUILD_OPTIONS`; both firmware build
scripts call `BuildOptions::check_log`, emit `cfg(log)` and fail on a
`DEFMT_LOG` that does not fit, naming the command. Without `cfg(log)` the
logger module is replaced by a stub (`enter_panic` false), the 10 s
statistics are not compiled; panic/fault handlers unchanged in order.
EBB36 90 % budget exception removed; a `KISEKI_LOG=on` image on a small
board is a debug image, not held to the budget. AGENTS.md fw block: the
EBB36 lines carry `DEFMT_LOG=off`.

Sizes (flash bytes, region 122 880): EBB36 CAN 107 312 -> 88 668 (on:
104 848), USB 105 188 -> 85 880 (on: 102 692), CAN + probe 122 940 (did
not link) -> 104 192 (on: 121 700); SKR 160 388 -> 158 784; H723
141 124 -> 137 504. Tool and direct EBB36 CAN builds byte-identical when
the direct build sets every variable `--print` shows (`KISEKI_LOG=off`
included); a plain direct build no longer matches the tool's hash.

**Every existing image must be rebuilt:** `log` is always in the derived
options and the build hash (pinned hashes `PIN_SKR`, `PIN_TOOL` changed),
so each config refuses an image built before ksk-npum until it is rebuilt
and reflashed (the Ender 3's SKR and Eddy USB included).

Choices for the user (open, not decisions): option values `on`/`off`
(`on` = `DEFMT_LOG=info` from the tool; a direct logging-on build accepts
any level but `off`, so such images share one build hash: documented, not
enforced); a logging-on image on a small board is not held to the size
budget (PROPOSED; EBB36 CAN logging on is 85.3 %); the EBB36 + probe
exception (100 %) is kept although the image now fits 85 % by 256 bytes
(ksk-k1u0); the RP2040 honours `log` too (default on) and has no pin
schedule slots. Where a user can now see `UnknownKey`: the bring-up
warning for an eddy probe on a device whose image has no probe bus (the
build-hash check refuses such an image first unless
`--allow-firmware-mismatch`) and `kiseki-device sync-toggle` against an
image without spare pins; no host code sends `kiseki/sensor/cfg`.

Implementation notes: the logger is gated at its `mod` declaration in
both firmware crates (a stub with `enter_panic() -> false` without
`cfg(log)`), so `logger.rs` stays shared and unchanged; the motion core's
`Toggle` arm is gated with the link arm. A host mapping of `UnknownKey` to
the old messages was written and removed after the user decision.

Tests: fw-core `an_image_without_pin_slots_answers_toggle_as_an_unknown_key`,
`an_image_without_the_eddy_probe_answers_config_and_stream_as_unknown_keys`,
`an_image_without_sensors_answers_as_an_unknown_key`; kiseki-board
`log_default_follows_the_flash_size_and_the_option_overrides_it`,
`check_log_wants_defmt_log_to_fit_and_names_the_command` (and the key and
rerun-line counts); kiseki-config
`log_is_derived_by_flash_size_and_overridden_by_the_firmware_node`;
kiseki-fwbuild `resolution_of_the_check_block_images` (log, `DEFMT_LOG`,
hash difference with `log #true`, `flash-kib 128`).

Not verified: nothing on hardware (hwtest 265 ksk-nsy9, 266 ksk-ck9n).
