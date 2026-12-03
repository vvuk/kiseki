# Handoff: ksk-xnrj, one namespace per board and per printer config

Branch `xnrj` (workspace `../kiseki-ws-xnrj`), based on main 710ec789
(main has moved since; the integrator rebases).

## What is built

- `crates/kiseki-kdl/src/lib.rs`: `NamedNode`, `check_namespace(nodes,
  scope, reserved)` and `a_kind`. Runs on the RESOLVED node list (after
  layering), so a replace of the same type and name is one node and a
  `remove` frees a name; each clash is reported once at the later node:
  `name `S` is used twice: spi-bus "S" at base.board.kdl:7:1 and i2c-bus "S" here`.
  The per-file `check_duplicates` (same type and name twice in one file)
  is unchanged.
- `crates/kiseki-board/src/lib.rs` `build`: namespace over every named
  top-level node (NAMED_TYPES), reserved: any well-formed MCU pin name
  (`Pin::parse`). The old resources-only check is gone. `Board::kind_of`,
  `found`, `wrong_kind` for references (lookup, eddy-probe `bus=`,
  stepper `uart-bus`, device `spi-bus`/`i2c-bus`).
- `crates/kiseki-config/src/lib.rs`: `namespace_errors` in `build` and
  `build_firmware` (the firmware view only sees the nodes it reads);
  `Errs` now carries the name->type table, `Errs::found` appended to the
  "no stepper/heater/i2c-bus named" messages (kinematics, z-tilt, stall,
  eddy bus, fan heater); board-reference messages append `board.found`.

## Inventory

Board: link, uart-bus, spi-bus, i2c-bus, stepper, heater, fan, thermistor,
rtd, input, output, led, neopixel, eeprom, sd-card, accelerometer, header,
jumper, shared, eddy-probe, plus MCU pin names. Not in it: board, mcu,
header pin numbers, stepper parts, the chip peripheral inside a bus,
jumper positions. Config: device, stepper, axis, heater, fan,
temperature-sensor, led, neopixel, i2c-bus, eddy-probe (macros when built).

## Renames (PROPOSED)

- `btt-skr-mini-e3-v3.0`: `spi-bus "SPI1"` -> `"SPI1-BUS"` (header SPI1 kept).
- `btt-eddy-usb`: `i2c-bus "LDC"` -> `"LDC-I2C"` (probe LDC kept).
- `btt-ebb36-v1.2`: inputs `PB6`/`PB5`/`PB7` -> `ENDSTOP-PB6`/`-PB5`/`-PB7` (pin names reserved).
- Configs: steppers `x`/`y`/`z` -> `stepper-x`/`-y`/`-z` where an axis has the
  letter (ender3-skr-mini, ender3-hwtest, ender3-eddy-hwtest, sovol-zero-sim
  z); `ender3-eddy-usb-hwtest` probe `eddy` -> `probe` (device `eddy`).
- Board hashes: SKR 0x583d05fa6f9f6104, EBB36 0x6ab66634a7f1c94d; pinned
  build hashes SKR main 0xa64d6258a34481a8, Trident tool 0x8aaf465218dc6a54;
  Eddy USB bench image 0xfcc9680d7f4dea56.

## Tests added

kiseki-kdl `namespace_clashes`; kiseki-board
`namespace_clash_across_types_names_both_lines`,
`namespace_refuses_mcu_pin_names`, `namespace_survives_based_on_layering`,
`references_resolve_by_name_and_check_the_kind`; kiseki-config
`namespace_clash_names_both_nodes_and_lines`,
`namespace_follows_include_replace_remove`,
`a_reference_to_another_kind_says_what_it_found`. Many existing tests
renamed to the new names.

## Checks (once, on this branch)

- `cargo test-quick`: 1415 passed, 19 skipped.
- `cargo test --workspace --doc`: ok. clippy workspace: clean. fmt: clean.
- thumbv6m core build, build-fw `--print` block (boards and printer
  devices): ok. Real image `trident-octopus-ebb36.kdl --device tool`: ok.
- fw block: fmt, SKR release + tick check, EXP1.4 probe, EBB36 small (CAN,
  USB), H723, timed bench/clippy/build + tick check, clippy G0/EBB36/H7/RP,
  build-rp + UF2, fw-support tests (230): ok. NOT run: the EBB36 eddy-probe
  line (ksk-k1u0, per brief); flash `--print` lines (brief: no --flash).
  (Before the rebase onto main the two AGENTS.md lines that set the
  removed `KISEKI_EDDY_PROBE_KHZ`/`_PULLUPS` failed; main's AGENTS.md no
  longer has them, so that claim and bean ksk-8l3k are scrapped.)

## Untested / open

- Nothing on hardware: hardware test 247 (reflash after the hash change),
  245 updated.
- Historical proposals (`docs/board-mode-config-proposal.md`,
  `docs/firmware-build-proposal.md`) and handoffs keep the old names.
- Main moved after the base (i2c-bus work landed): expect conflicts in
  kiseki-config/i2c_bus and the eddy tests when rebasing.

## Fix round

- 1 (and 6): `Errs::found(name, wanted)` says nothing when the node found is of the wanted kind (it failed to build, its own error is reported). Test `a_reference_to_a_node_that_failed_to_build_makes_no_kind_claim` (board_probe.rs). The position-less cascade of note 6 is not removed, only no longer contradictory.
- 2: the firmware view keeps every named node it skips as a name-only item (`Top::Skipped`), so `check_namespace` runs over all of them; `remove` of any named type is now kept in the firmware view (frees the name; a remove of a missing node is refused as in the full load, a stricter behaviour than before for skipped types). Tests in tests/firmware.rs. `docs/config.md` says so.
- 3, 4: user guide sample output and the ender3-eddy-hwtest comment fixed; grep for old stepper names found nothing else (axes keep `x`/`y`/`z`, correct).
- 5: `a_kind` gives "a" for uart/usb/uni words (unit test); the five "is a {}" messages now use `a_kind`.
- 7: left as PROPOSED.
- Bean edits from the rebase agent (ksk-8l3k scrapped, ksk-xnrj summary) included.
- Checks: `cargo test-quick` 1419 passed, 19 skipped; `cargo test --workspace --doc` ok; clippy clean; fmt clean; build-fw --print block ok (no --flash). No new PROPOSED choices. Not run: fw/ block, web, Miri/gate.
