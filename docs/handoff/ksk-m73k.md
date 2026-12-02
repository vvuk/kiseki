# Handoff: ksk-m73k (build tool slice 2: board-level eddy-probe, `from=`)

## What is built

* `kiseki-board`: `eddy-probe "<n>" bus="<i2c-bus>" { ... }` board node
  (`model::BoardEddyProbe`, `Board::eddy_probes`). Children limited to
  `chip`, `reference-clock`, `i2c-khz`, `i2c-internal-pull-ups` (names only,
  each once); printer-only children refused as "a printer setting, not a
  board fact"; at most one per board; bus must exist and be an `i2c-bus`;
  replace/remove through `based-on`. Hash: canonical child text; boards
  without a probe keep their hash (field omitted when empty).
* `kiseki-config` (`eddy_probe.rs`): `from="<device>:<board probe>"`,
  exclusive with `sensor=`/`scl=`/`sda=`; per-child parser factored into
  `apply_child`; `merge_board_probe` at resolve (full load and firmware view)
  applies the board children the printer node did not write, with
  diagnostics at the board file's lines; `chip` required after the merge;
  `check_board_probes(&Board)` for `board check`.
* `kiseki-fwbuild` board mode: adds `eddy-probe "<N>" from="main:<N>" { }`
  for a board probe unless a `--config-node` value has an `eddy-probe`.
* `kiseki-cli board check`: prints the probe, fails on a bad board value.
* `configs/boards/btt-eddy-usb.board.kdl`: `eddy-probe "LDC"` with 0x2A
  (test 213), external 12 MHz (user-stated), `i2c-khz 400`,
  `i2c-internal-pull-ups #false` (test 217: external pull-ups exist, 400 kHz
  ran 60 s clean). Header note 1 marked settled.
* `configs/printers/ender3-eddy-usb-hwtest.kdl`: `from="eddy:LDC"`, bus mode
  overridden to 100 / internal until ekpa (same options as the flashed image, but NOT the same build hash: see Fix round, finding 1).
* Sim tests `kiseki-machine` `eddy_probe` and `liveness` Eddy USB configs
  switched to `from=`.

## Deviations / PROPOSED

* PROPOSED: board mode skips the generated probe when a `--config-node`
  has any `eddy-probe` (same name overrides, other name stands instead).
* PROPOSED: Eddy USB board defaults 400 / external, so a plain board-mode
  image changes from 100 / internal to 400 / external.
* impl: merge reads printer children first, then the missing board ones
  (equivalent result). Board check prints canonical children (`address=42`).
* The `--print` source line for a bus-mode option points at the printer
  node even when the value came from the board (cosmetic, not changed).

## ksk-ekpa

NOT fixed. `canonical_value` still folds 400 / external as defaults, so the
board-mode Eddy USB image (400 / external) has the same hash as a no-option
direct build and as a board-mode build with the probe removed (both 100 /
internal). This slice makes the Eddy's bus mode always explicit in the
options file, but the hash folds it away, so the collision stays. It goes
away with ksk-i5di (options removed) or with a small `canonical_value`
change (fold nothing for these two keys; changes the hash of every image
built with explicit 400 / external). Recommend fixing ekpa before test 245.

## Tests

* `kiseki-board` `tests::board_eddy_probe_parses_names_only`,
  `board_eddy_probe_refusals`, `board_eddy_probe_based_on_replace_and_remove`.
* `kiseki-config/tests/board_probe.rs` (6): merge, override (whole child,
  incl. firmware view), refusals (`sensor=`/`scl=` with `from=`, unknown
  board probe, board without probe, firmware view), bad board value at the
  board file's line and replaced by the printer, `check_board_probes`,
  `chip` from one side, unnamed probe invisible.
* `kiseki-fwbuild/tests/tool.rs` `board_mode_compiles_the_boards_probe_in`,
  `board_mode_probe_hash_is_the_printer_configs` (board mode vs
  `ender3-eddy-usb-hwtest.kdl` device eddy: same options text, hash and
  `expected_build`; and a printer copy without the override vs plain board
  mode).

## Check results

* `cargo test-quick`: 1399 passed, 19 skipped.
* `cargo nextest run --profile gate --workspace -E 'binary(eddy_probe) & test(eddy_probe_on_an_eddy)'`: 1 passed.
* `cargo test --workspace --doc`: all ok.
* `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: clean.
* build-fw `--print` block (boards, every printer device, ender3-eddy-usb-hwtest eddy, flash plans): all ok.
* `cargo build-fw btt-eddy-usb --board`: built (UF2 409 blocks).
* Not run: the fw/ check block (no fw code changed; RP image built), web, Miri, test-gate.

## Untested / remaining

* Nothing on hardware: hardware test 245 queued (board-mode image at 400 / external).
* ksk-ekpa open (above). Byte-identical image comparison board mode vs printer
  file not repeated for the Eddy (hash/options equality tested only).

## Fix round

* 1 (major, bench image hash): confirmed (`cargo build-fw configs/printers/ender3-eddy-usb-hwtest.kdl --device eddy --print`: `0xbc3f0b21d5f5e158` on the branch, `0x6292c50c8b8ecf28` before, same options). The "image unchanged" claim is corrected here, in the proposal's slice 2 text and in the bench config header (options unchanged, build hash not: the board hash folds in the probe node). Hardware test 245 prerequisites now carry the reflash of the bench image once after landing, with the `--flash --print` plan shown first. The decisions row records the hash change. SKR, EBB36 and H723 hashes unchanged (reviewer's measurement).
* 2 (minor, override wording): decisions row and proposal now say the override is only by `from="main:<N>"`. The "needs its I2C bus" refusal's help now names the board's probe, the `from="main:LDC"` form and that board mode drops the generated probe when a same-named node is written. Semantics unchanged. Test `board_mode_same_named_probe_without_from_says_how`.
* 3 (minor, 0x2A assumed): board file header note 3 and the node comment, and test 213's preamble, now say the address was confirmed by #213; ADDR level and SD/INTB stay open.
* 4 (minor, `--print` source): `RawEddyProbe`, `EddyProbeConfig` and `FirmwareProbe` record the origin of `i2c-khz` and `i2c-internal-pull-ups` (`*_origin`, `None` when defaulted); `firmware_options` prints that line (board file line for a board child, `--config-node #N:L` for the printer's). Test `board_probe_option_sources_name_the_side_that_wrote_them`.
* 5, 6, 7 (notes): no change (5 is ksk-ekpa, already in 245; 6 and 7 as the reviewer concluded).
* New PROPOSED choices: none beyond the existing row. Outside the branch area: none (kiseki-config's own eddy_probe/lib/firmware_options, which this branch already touches).
* Checks: `cargo test-quick` 1401 passed, 19 skipped; `cargo test --workspace --doc` ok; clippy clean; fmt clean; the build-fw `--print` block (4 boards, every printer device, the Eddy USB bench device) ok. No `--flash` run, no fw/ block, no web, no Miri.
