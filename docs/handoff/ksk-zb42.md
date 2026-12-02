# ksk-zb42 handoff: build tool slice 1, board mode as an in-memory config

Branch: bookmark `zb42` (workspace `../kiseki-ws-zb42`), one commit on `main` (cd18713f).

## Built

* `cargo build-fw <board> --board [--config-node KDL | --config-node @FILE]...`:
  `crates/kiseki-fwbuild/src/board.rs` makes a config (base layer
  `format-version 1` + `device "main" board="<id>" { link "<first link>" }`),
  merges every device child of every value into the device by name (jumper by
  its name; later replaces), and passes each value's remaining nodes as a layer
  (device children blanked out of the text, so lines/columns stay).
* `kiseki-config`: `PrinterConfig::load_firmware_layers(path, layers, opts)`
  (include-layer rules: replace by type+name, `remove` must find its node;
  `include`/`format-version` refused in later layers), `DEVICE_CHILD_NAMES`;
  a board-mode load needs no link `path=`/`interface=`/`id=`.
* `printer::plan_view` is shared by both modes after the view: one derivation,
  same options text, options file and build hash.
* `args.rs`: the 17 generic flags removed; each refused by name
  (`--X is gone: say it in the config: --config-node '...'`), in both modes;
  `--set <firmware key>` points at `--config-node`; `--config-node` without
  `--board` refused; `device`/`format-version`/`include` nodes refused.
* `--print` shows the config made, each device child with its origin.
* Host refusal text of an empty-options image reworded ("a direct `fw/` build
  without the `KISEKI_*` variables"); tests in kiseki-machine and kiseki-daemon.
* Callers migrated: AGENTS.md check block and status, `docs/hardware-test-queue.md`
  (all 20 commands), `docs/user/02-building-firmware.md` (new board-mode section
  and node table), `03-flashing.md`, `docs/dev/11-build-system.md`, `12-status.md`,
  `fw/README.md`, `.claude/agents/bench.md`, history pointers in
  `docs/firmware-build-proposal.md` 4.2 / slice 2, "Slice 1 as built" in the proposal.

## Deviations from the proposal (PROPOSED rows in docs/decisions.md)

* Generated link has no `interface="can0"`: instead board-mode loads accept a
  link without path/interface/id.
* A device child's diagnostic names its line in the generated config
  (`board mode config:4:16`), and the error prints that config with origins;
  top-level nodes keep `--config-node #N:line:col` / `file:line`.
* Board-mode flash target: no config path; the CAN interface is the `--config-node` link's `interface=` or `--can-interface` (disagreement refused; fix round).

## Tests (crates/kiseki-fwbuild/tests/tool.rs)

New: `removed_flags_name_their_config_node`, `config_nodes_are_placed_replaced_and_removed`,
`config_node_diagnostics_and_files`, `board_mode_hash_is_the_equivalent_configs_expected_hash`
(Ender 3 main, Trident main and tool: options text, options file and hash equal
to printer mode and to `PrinterConfig::expected_build`). Rewritten: grammar,
argument errors, check-block resolution, options file, offset, flag values.
`tests/printer.rs`: the generic-flag refusal assertions updated.

## Check results

* `cargo test-quick`: 1383 passed, 19 skipped.
* `cargo test --workspace --doc`: ok.
* `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: clean.
* build-fw `--print` block of AGENTS.md (boards, configs, flash plans): all pass.
* Slow `kiseki-daemon` `binary(devices)` (message changed): 7 passed.
* One real image: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool`
  built (text 106 948 B). Byte-identical (cmp, sha256 3c950932...) to
  `btt-ebb36-v1.2 --board --config-node 'link "can" interface="can0" id="trident-ebb36"'`
  and to the direct `KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_LINK=can KISEKI_DEVICE_ID=trident-ebb36
  KISEKI_CAN_BITRATE=1000000 KISEKI_EDDY_PROBE=off KISEKI_NEOPIXEL=off cargo build-small`.
* Not run: the fw/ firmware block (no firmware code changed), web, Miri, test-gate.

## Not verified / open

* Nothing on hardware; migrated hardware-test commands were checked with
  `--print` for the shapes used (watchdog, status-pin, spare-pins, bootloader
  offset, eddy-probe by pins and by sensor, Eddy USB probe with i2c-khz), not
  every queue line individually.
* Plain board-mode G0 images no longer build the I2C1 probe bus or the LED
  chain driver (decision 1); sizes of those images not re-measured
  (`docs/dev/12-status.md` size rows keep their old numbers).
* Stage 2 (board `eddy-probe`, `from=`) is ksk-m73k.

## Fix round (review of f8742fa812f5)

1. Non-ASCII blanking panic: `blank` now blanks byte for byte (`rest.len() == src.len()`); regression test `config_node_with_non_ascii_text_blanks_byte_for_byte` (the reviewer's two repros plus a jumper and neopixel after the multi-byte comments, and a hash equal to the ASCII twin).
2. Removed flags in prose: migrated every use in `docs/hardware-test-queue.md` (all 52 hits, incl. eddy-probe, bitrate, device-id, watchdog, spare-pins, unused-motors, status-pin, step-output), `docs/user/03-flashing.md`, `docs/user/08-safety-and-limits.md`, `AGENTS.md` (line 141 and the repo-map row), and the two `canflow.rs` refusal texts. Where a command merged two flags into the same `firmware { }` node (status-pin + watchdog, unused-motors + status-pin) I wrote one node, since a second `firmware` replaces the first. Remaining mentions are historical/explanatory (`docs/user/02-building-firmware.md:135`, `fw/README.md` "old flags" note and the old-vs-new comparison table, proposals, `docs/decisions.md` rows, `docs/firmware-flash-proposal.md:549`) and were left. Grep checked over `docs AGENTS.md fw/README.md .claude crates/*/src crates/*/tests configs`.
3. Board-mode CAN flash: the node's `interface=` is kept in the flash target; `--can-interface` that disagrees is refused by the existing check (message now names `--config-node`); neither given: the refusal names the `--config-node` form. Test `config_node_interface_stray_nodes_and_empty_file`. Decisions row updated.
4. Second `firmware` (or any replaced device child) now prints a `warning:` on stderr naming both origins; not merged (documented include-layer semantics). The generated base link being replaced does not warn.
5. A top-level node other than a device child, `eddy-probe`, `neopixel` or `remove` is refused with a message naming the allowed ones (tested).
6. `@FILE` names: control characters are replaced by `?` in the generated `// from` comment.
7. `--config-node @` is refused with its own message (tested).

Checks: see the final report in the coordinator message (cargo test-quick, clippy, fmt, build-fw --print block).
