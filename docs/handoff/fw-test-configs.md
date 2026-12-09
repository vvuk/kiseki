# Handoff: firmware test configs (ksk-kxs9), slices 1-4 built

Bookmark `fw-test-configs` (workspace `../kiseki-ws-fw-test-configs`), on
`fw-test-configs-design` (ada88b2dd4df). Not landed. Proposal:
`docs/fw-test-configs-proposal.md`; its new "As built" section has the
details of each slice. The open decisions were settled as the
recommendations (coordinator, 2026-12-08). They are listed in the As built
section, not in decisions.md.

## Commits

1. slice 1: test config mode in `kiseki-fwbuild` (`testcfg`), `--print`
   `test:` and `same as:` lines, flag refusals, `--set opt-level` through
   cargo `--config`.
2. slice 2: the 28 test configs plus 2 refusal options files; fixture
   boards moved to `fw/test-configs/boards/`; `scripts/check-fw.sh [full]
   [--out DIR] [NAME...]` rewritten; `check-tick-code.sh` now requires the
   ELF argument; migration, same-as and fixture tests; AGENTS.md and
   development.md updated.
3. slice 3: `--run` (a `run` flag on the kiseki-flash request, sharing the
   probe-rs pre-flight), `--options-file`, a relative
   `KISEKI_BUILD_OPTIONS`, `fw/rust-analyzer.toml` plus
   `fw/rust-analyzer.options.kdl` and a currency test; user guide 04 and 05,
   the fw/README Editor section; hwtest 352 (ksk-496y); a bean for the
   editor check.

`jj log -r 'fw-test-configs-design..fw-test-configs'` gives the ids.

## Deviations from the proposal

* `Args.test_layer` replaces the `config_nodes` enum. In a test config, a
  device child given twice is an error.
* `--config-node` given with a test config is refused by the argument
  parser, with its own message, which now mentions test configs.
* **Migration:** for every file, the effective options (defaults filled in
  as `build.rs` fills them, bus options compared as pins) equal the old
  variable set's. The text and the build hash of every STM32 image differ
  from the old variable image. Board mode states `link`, `can-bitrate` and
  `neopixel "off"`, and derives `i2c-bus` as resolved pins. Each image's
  hash equals its `same as:` command's, and this is tested for all 28
  files.
* **LED chain:** the 5 SKR files declare a `neopixel` to keep the LED driver
  in the checked images, as the old default did. The H7 images no longer
  hold the RGB pin low.
* `--run` is a `Request.run` flag, not `Method::ProbeRsRun`.
* The golden options file is `fw/rust-analyzer.options.kdl`. Under
  `fw/test-configs/` the check loop would have read it as a test config.
* **rust-analyzer OPEN points:**
  * `cargo check --workspace` fails in fw/ (a `critical-section` feature
    conflict between the two crates) and `--all-targets` fails on the
    no_std binaries. So the toml checks per package with a build-script
    override command, which passes when run by hand.
  * Whether an editor's rust-analyzer reads `rust-analyzer.toml` is
    unverified; the fallback is documented.

## Choices for the user

* `same as:` writes paths relative to the repository root. Multi-line
  nodes are joined onto one line.
* The `test:` line reads `none` when the file asks for no check.
* An `opt-level` other than 2, s or z is refused before cargo runs.
* `--run` exit status: 0 when `probe-rs run` exits 0, else 1.
* The H750 refusal for `--run` happens at plan time.
* The RA view is `skr-i2c-exp1-4`.

## Checks (on slices 1-3)

* `scripts/check-host.sh`: passed. cargo test-quick 3m 55s, clippy 11 s,
  total 4m 14s.
* `scripts/check-fw-config.sh`: passed, total 10 s.
* `scripts/check-fw.sh` (slice 2 state): passed, total 2m 48s. Steps of
  10 s or more:
  * fw-support tests: 16 s
  * ebb36-adxl345: 15 s
  * eddy-usb: 18 s
  * manta-can-bridge: 15 s
  * zero-main-drv-spi: 15 s
* `scripts/check-fw.sh full`: passed, total 2m 20s, no step of 10 s or
  more.
* Slice 3 changed nothing `fw/` builds except adding the two
  rust-analyzer files, so check-fw was not rerun.
* The old script's durations were not measured, so there is no
  before/after comparison.
* No slow tests are listed for kiseki-fwbuild, kiseki-board or
  kiseki-flash.

## Slice 4 (remove the development path): built

One commit on top of slice 3's handoff commit. Details in the proposal's
"As built" slice 4 section. In short:

* `kiseki-board`: no options file fails with the 5.1 message; every former
  option variable (and the 5 removed ones) set is refused first, all at
  once, with `OptionKey::config_spelling`. The table is `FORMER_FLAGS`,
  moved from `kiseki-fwbuild` (`args::REMOVED_FLAGS` re-exports it).
  `OptionsSource::Env` became `Memory`. `build_command` (both) removed,
  `crate_base_feature` renamed. `check_log` names `cargo build-fw`.
* Both `build.rs`: options read first, no `DEFAULT_BOARD`, about 95
  messages in config spelling, hints name `cargo build-fw`.
* No `default` features; `fw/.cargo/config.toml` keeps target, wrapper,
  `DEFMT_LOG`. `plan::assemble` always passes the chip feature.
* `cargo build-fw`: `check_env`/`env_to_remove` cover only the build
  variables; USAGE reworded; migration test removed.
* Host messages: kiseki-machine, kiseki-host, kiseki-config,
  kiseki-device. fw comments in logger.rs, outbox.rs, adc.rs and the
  fw-support messages.
* Doc sweep, agents (+ `.opencode` copies), hardware-test-queue,
  12-status (status row), open beans. Bean ksk-kxs9 completed; only
  hwtest ksk-496y remains.

### Deviations in slice 4

* **embassy-stm32 and embassy-rp are optional dependencies** switched on
  by the chip features (`dep:`). Without it, removing the default
  features made a bare `cargo build` stop in `stm32-metapac`'s build
  script ("No stm32xx Cargo feature enabled"), before ours. `dep:` adds no
  cargo feature, so no build hash moved (`pinned_hash.rs` passes). A
  wire, evaluator or firmware behaviour change it is not: a manifest
  change only.
* The bare build's error prints as `error: KISEKI_BUILD_OPTIONS: error:
  no build options: ...` (the diagnostic's file prefix is the variable
  name, as for the other build-option errors).
* `check-fw-config.sh` gained two lines: `KISEKI_LINK=usb` refused,
  `KISEKI_VCAN=x` accepted.
* Boot log strings changed (`` `device-id` + chip suffix ``, `watchdog
  "off"`), so the images' bytes change once; the build hashes do not.

### Choices for the user (slice 4)

* The refusal text: "`KISEKI_X` is no longer read (user decision
  2026-12-08): firmware images are built with `cargo build-fw`
  (fw/README.md)", help "unset it; the option `x` is <config node>". All
  set variables are reported at once.
* Messages spell an option as the options file does (`step-output
  "timed"`, `--set burst-limit=25`), not always as the full config node.
* `cargo build-fw` no longer refuses non-option `KISEKI_*` variables
  (`KISEKI_VCAN`, `KISEKI_REMOTE_HOST`) and passes them to cargo.

### Checks (slice 4, this machine)

* `scripts/check-host.sh`: passed. cargo test-quick 2m 45s (2482 tests
  passed, 41 skipped), total 2m 58s.
* `scripts/check-fw-config.sh`: passed, total 10 s.
* `scripts/check-fw.sh`: passed, total 1m 37s (no step of 10 s or more).
* `scripts/check-fw.sh full`: passed, total 2m 20s (no step of 10 s or
  more).
* By hand: `cd fw && cargo build` fails in 0.7 s (warm) in our build
  script with the "no build options" message; `cargo build -p
  kiseki-fw-rp` the same. `KISEKI_LINK=usb cargo build` in fw/ is refused
  naming `link "usb"`. `KISEKI_LINK=usb cargo build-fw ... --print` is
  refused, `KISEKI_VCAN=x` is accepted.
* Remnants of `KISEKI_[A-Z_]*=` in docs/, fw/, scripts/, .claude/agents/,
  AGENTS.md: `KISEKI_BUILD_OPTIONS` (check-fw.sh refusal steps, the
  proposal); `check-fw-config.sh`'s two env lines; non-option variables
  (`KISEKI_REMOTE_HOST`, `KISEKI_UPDATE_FIXTURE`, `KISEKI_LOCK_DIR`);
  hardware-test-queue.md and bench.md (how an old bean's variable maps);
  records: fw/README's history table, this proposal,
  `firmware-build-proposal.md`, handoffs, `can-bridge-proposal.md` slice 2
  row, `resonance-measurement-proposal.md` "Built with" record. Open
  beans: ksk-i1so, ksk-k1u0 (dated measurements of the removed
  `KISEKI_EDDY_PROBE`), ksk-7j8t (the removed option named).

## Untested

* `--run` on hardware: hwtest 352 (ksk-496y).
* rust-analyzer reading `fw/rust-analyzer.toml` in an editor: a todo bean.
* Running the image of every file: it is built only.

## Fix round (review docs/handoff/review-fw-test-configs.md, not committed)

Rebased onto `main` ca997791 (ksk-iwoq, the agent sync script, the
commit-message doc). Conflicts in `scripts/check-fw.sh`, both `build.rs`,
`fw/README.md`, dev guide 11 and 12 and `tests/testcfg.rs` resolved
keeping both sides; no conflicted commit. Hwtest numbers: main ends at 351,
this branch's 352 (ksk-496y) does not collide on main (the unlanded
`driver-table-2` branch also uses 352 and 353: the second to land
renumbers).

* **2 (major, behind main).** Rebased. ksk-iwoq's F1 normal step is
  `fw/test-configs/zero-toolhead-lis2dw.kdl` (clippy, tick-code; `spi-bus
  "s" from="main:SPI2"`, `accelerometer "a" from="main:LIS2DW" bus="s"`);
  `zero-toolhead-spi2.kdl` moved to `full/` without tick-code, as main's
  full set. Slice 2's migration test got the LIS2DW entry and passes at
  that commit (the options equal main's variable set). `check-tick-code.sh`
  F1 comment, the proposal's mapping table and counts (29 files: 13 normal,
  16 full). iwoq's new texts in config spelling: the STM32 `build.rs`
  accelerometer failure (`` `accelerometer`: board ...``), the RP2040
  `spi-bus` refusal, dev guide 11's `accelerometer` row, fw/README's F1
  LIS2DW build command (now the test config).
* **1 (major, `--run`).** `kiseki_flash::plan`: in run mode a board the
  tool cannot reach on its link (CAN or UART link; USB without an id, a
  config path or `--port`) is refused naming `--port` (USB) and
  `--dead-board`; with `--dead-board` the new `Finding::ProbeOnly`: no
  identity lock (none can name a CAN device without its interface), no
  Identify, state unknown and identity not checked, so the existing
  dead-board rules apply unchanged (terminal question; without one
  `--accept-unknown-state` plus `--probe` with `--yes`). `--port` with a
  CAN/UART link is refused. A board-mode image with `--port` is found and
  checked as `--flash` does. Nothing changed where the board is reachable,
  nor for `--flash`. `--print` for the probe-only plan says so (lock none,
  check none, identity not checked) and names `--run` as the reason for
  the method. Docs fixed: fw/README (SKR and Octopus commands), the SWD
  last resort in `docs/katapult-interface.md` (`--dead-board`),
  ksk-3rb3's hwtest 108 command (`--port`, or `--dead-board`), the
  proposal's hwtest-17 command, `bench.md` (and its OpenCode copy),
  user guide 05, `hardware-test-queue.md`.
* **3 (minor, Ctrl-C).** `--run` now writes with `probe-rs download
  --verify` exactly as `--flash` (first interrupt held until the write
  ends, then nothing more and no reset, exit 1; a second stops it), then
  `probe-rs run --preverify` (reads the image back and skips the write;
  resets and streams the log from boot; probe-rs 0.31 has no "do not
  flash" flag for `run`). During `run` the first interrupt is forwarded to
  probe-rs's group as SIGINT; the run then ends with exit 0, "stopped
  (interrupt): ... runs the new image"; a second interrupt, or no exit
  within the stop grace, stops the group (SIGTERM, then SIGKILL). The
  cost is one read-back of the image. hwtest 352 has the expected
  messages, a Ctrl-C-during-the-write step, the board-mode steps and an
  optional EBB36 step.
* **4 (minor, `same as:` comments).** The one-line node is rebuilt from
  the parsed node (format cleared): comments and slashdashed parts are
  gone, strings quoted, children `{ a; b }` (a repo file's line differs
  from before only where the source had `;` before `}`).
* **5 (minor, stale docs).** Dev guide 10 (tick guard commands),
  `hardware-test-queue.md` (defmt log), fw/README: the direct-build
  sentences, the removed-variable set (only the build variables; other
  `KISEKI_*` pass), the tool's own refusal, the bootloader check, `log`'s
  hash and `DEFMT_LOG` default, the tick guard paragraph, and the flash
  image change of slice 4 (note 11).
* **6 (minor, refusal text).** `REMOVED` help texts name config nodes
  (`eddy-probe` -> `--config-node 'i2c-bus ...'`, `fan-pwm` -> `firmware {
  hardware-pwm #false }`, `test-fans` -> `--set test-pwm-outputs=`); a
  test checks that no refusal names another refused variable.
* **Guard (brief item 3).** `test_config_options_are_pinned`
  (kiseki-fwbuild): every test config's options text (paths relative),
  crate, target, profile, features and build hash in
  `crates/kiseki-fwbuild/tests/test-configs.pinned`; rewritten on purpose
  with `KISEKI_PIN_TEST_CONFIGS=write` (development.md, the proposal).
* **Notes.** 7: the config comments (board files, `configs/sim`, the
  test fixture) and ksk-uwvy now name nodes and `fw/test-configs/boards`
  (comments are outside the board hash: it hashes the parsed board). 8:
  the proposal's title and status line say built, the PROPOSED headings
  "settled", the decisions heading "settled 2026-12-08". 9: `check-fw.sh
  NAME` takes only `[a-z0-9-]+` or `full/<stem>`. 10: a build script's
  file diagnostic prints without the second `error:`. 11: fw/README now
  says the flash image changed once too (same code, other layout).
* Not done: the reviewer's "not checked" rust-analyzer remark
  (`cargo.features = ["stm32g0b1re"]` also applied to a file in
  `kiseki-fw-rp`): an editor behaviour, left to the existing editor-check
  bean.

### Choices for the user (fix round)

* `--run --dead-board` on a CAN board takes no lock at all (a daemon on
  the CAN bus is not detected); the state is "unknown", so the run asks
  (or needs `--accept-unknown-state`), as `--flash --dead-board` does.
* `--run` writes twice over the probe link in time (download, then a
  read-back by `run --preverify`) to keep `--flash`'s interrupt rule
  during the write.
* A Ctrl-C ending the log is success (exit 0).

### New tests

`kiseki-flash`: `run_without_an_id_or_on_can_takes_the_dead_board_route`,
`run_shares_the_probe_preflight_then_runs_instead_of_download` (updated),
pty `run_ctrl_c_during_the_write_is_held_as_flash`,
`run_ctrl_c_during_the_log_is_passed_on_and_ends_normally`;
`kiseki-fwbuild`: `same_as_drops_comments_inside_a_node`,
`test_config_options_are_pinned`, `run_and_options_file_flags` (the
repo's board-mode, test-config and CAN images under `--run`);
`kiseki-board`: refusal texts in `every_option_variable_is_refused_with_its_config_spelling` and the
two removed-option tests.

### Checks (fix round, final state, this machine)

* `scripts/check-host.sh`: passed; cargo test-quick 2m 08s (2487 passed,
  41 skipped), total 2m 17s.
* `scripts/check-fw-config.sh`: passed, total 10 s.
* `scripts/check-fw.sh`: passed, total 1m 42s (13 images, 4 tick checks;
  no step of 10 s or more).
* `scripts/check-fw.sh full`: passed, total 2m 24s.
