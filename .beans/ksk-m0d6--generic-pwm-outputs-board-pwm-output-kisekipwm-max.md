---
# ksk-m0d6
title: 'Generic PWM outputs: board pwm-output, kiseki/pwm/*, MAX_PWM_OUTPUTS (fan and led become config roles)'
status: completed
type: task
priority: normal
created_at: 2026-12-05T03:09:50Z
updated_at: 2026-12-05T03:26:21Z
---

User decision 2026-12-04. A board's switched, PWM-capable outputs are a generic resource; `fan` and `led` are printer-config roles placed on one. Today they are called fans at every layer below the config.

Cross-cutting (wire, board files, fw-core, firmware): lands on main before other work in these crates.

- Board files: `fan "FAN0" ...` -> `pwm-output "FAN0" ...` (silkscreen names stay). kiseki-board resource kind, docs/board-definition.md.
- Wire: `kiseki/fan/cfg` -> `kiseki/pwm/cfg`, `kiseki/fan/set` -> `kiseki/pwm/set` (endpoint ids may stay; SCHEMA_HASH changes). FanSet/FanConfig and their `fan` index fields renamed generically. `FanLink` (the device-side force-to-full while an ADC channel reads hot) keeps its name (user). ThermalInfo's fan count likewise. PROTOCOL_VERSION not bumped.
- fw-core / firmware: MAX_FANS -> MAX_PWM_OUTPUTS and the fan PWM driver names; kiseki-config MAX_FAN_OUTPUTS likewise.
- Host: everything below the config's `fan`/`led` roles uses the generic name; the `fan` role (with-motors, cool, heater link, M106) keeps its name.
- Docs: protocol.md, thermal.md (led section: drop the 'reuses the fan path' framing), config.md, board-definition.md, dev guide.
- Needs a reflash of SKR main and Eddy after landing (schema hash); hwtest bean for the reflash check.
- Record the decision in docs/decisions.md.


Hardware test: hwtest 262 (ksk-cfzv), reflash SKR main and Eddy with the new schema and check fans, the heater-linked fan force-on and an led.

## Summary of Changes

A rename with no change in behaviour (user decision 2026-12-04, recorded in `docs/decisions.md` "Boards, firmware build, flashing").

- **Board files** (`configs/boards/*`, `configs/sim/*.board.kdl`): `fan "FANn" ...` is now `pwm-output "FANn" ...`. Silkscreen names are unchanged. In kiseki-board, `ResourceKind::Fan` is now `ResourceKind::PwmOutput` (node type `pwm-output`). The `pwm=`/`pwm-hz=` checks and error messages now say `pwm-output`. The old keyword `fan` (and `remove "fan"`) is an error, with a help line that names `pwm-output`; test `old_fan_keyword_is_an_error`. All six pinned board hashes were bumped on purpose.
- **Wire** (kiseki-proto), endpoint ids kept:
  - `kiseki/fan/cfg` (0x2a) is now `kiseki/pwm/cfg`; `kiseki/fan/set` (0x69) is now `kiseki/pwm/set`.
  - Types: `FanSet`/`FanConfig`/`FanConfigReq` are now `PwmSet`/`PwmConfig`/`PwmConfigReq`; `FanConfigEp`/`FanSetTopic` are now `PwmConfigEp`/`PwmSetTopic`.
  - Fields: `fan: u8` is now `output: u8`; `ThermalInfo::fans` is now `pwm_outputs`; `ThermalReport::fans_forced` is now `outputs_forced`.
  - `FanLink` keeps its name and fan wording (user).
  - `SCHEMA_HASH` changes; `PROTOCOL_VERSION` is not bumped.
- **fw-core**:
  - Constants: `MAX_FANS` is now `MAX_PWM_OUTPUTS`; `FAN_PWM_HZ` is now `PWM_OUTPUT_HZ`.
  - `Thermal` trait: `fan_count`/`set_fan`/`fan_hw`/`set_fan_duty` are now `pwm_output_count`/`set_pwm_output`/`pwm_output_hw`/`set_pwm_output_duty`.
  - `ThermalCore` keeps its logic unchanged, including the force-on, under the new names `pwm_config`/`pwm_set` and `PwmOutputState`.
- **fw/** (fw-support tables, stm32 HAL, build.rs): `fan_pwm*` are now `hw_pwm*` (`hw_pwm_render`, `hw_pwm_init!`, `hw_pwm_write`, `hw_pwm_safe`, `hw_pwm_park`, `HW_PWM`), `hal::fan_pwm_timer!` is now `pwm_timer!`, `FanPwm` is now `PwmChannel`, `FAN_COUNT` is now `PWM_OUTPUT_COUNT`, `fans()` is now `pwm_outputs()`, and `fan_period` is now `pwm_period`. Build-time messages and defmt strings follow.
- **kiseki-config**: `MAX_FAN_OUTPUTS` is now `MAX_PWM_OUTPUTS`. A `fan` or `led` role must name a board `pwm-output`. Printer config syntax is unchanged.
- **Host**:
  - Client: `set_fan`/`configure_fan` are now `set_pwm`/`configure_pwm`.
  - Simulator: `SimThermalSpec::fans` is now `pwm_outputs`; `SimThermal::fan_on` is now `pwm_on` (`fan_failed` is kept: it is the physical fan).
  - kiseki-device: the subcommand `fan` is now `pwm <index> <duty>`.
  - Fan role names are kept: `FanConfig`, `FanRt`, `Machine::set_fan`, M106, CLI `fan`, telemetry, API and web.
- **Build options** (user decision 2026-12-04, fix round): `fan-pwm "board"|"software"` is now `hardware-pwm #true|#false` in the printer config's `firmware` node (`OptionKey::HardwarePwm`, `KISEKI_HARDWARE_PWM=on|off`, default on as before). The bench option `test-fans` is now `test-pwm-outputs` (`OptionKey::TestPwmOutputs`, `KISEKI_TEST_PWM_OUTPUTS`, `tables::test_pwm_outputs`/`test_pwm_outputs_hash`; the hash salt keeps the bytes `kiseki-test-fans` so test image hashes do not move). No alias: the old names are refused with the new one (`fan-pwm` in the `firmware` node; `fan-pwm`/`test-fans` in an options file; `KISEKI_FAN_PWM`/`KISEKI_TEST_FANS` set; tests `renamed_pwm_options_are_refused_with_the_new_name`, `firmware_node_errors_have_hints`). A `hardware-pwm #false` build hashes as `hardware-pwm "off"` instead of `fan-pwm "software"`; the default build hash is unchanged.
- **Review fixes**: `remove "fan"` in a board file gets the same dedicated `pwm-output` hint as the `fan` node (test checks the text); "switched output" wording is now "PWM output" (config error message, thermal.md heading, doc comments); board-definition.md's index rules name `pwm-output`s.
- **Pinned hashes**: the kiseki-fwbuild hashes were bumped, and so was the user-guide example.
- **Docs**: protocol.md, dev 03/05/07/10/11/README/01, thermal.md (led section: an led is a light on a PWM output; section renamed "PWM outputs: hardware timer or software"), config.md, board-definition.md (section "Hardware PWM"), fw/README.md, and the user guide chapters 04, 05 and 08. Also rp2040.md and hwtest 175's command line.
