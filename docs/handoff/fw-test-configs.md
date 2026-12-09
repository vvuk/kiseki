# Handoff: firmware test configs (ksk-kxs9), slices 1-3 built, slice 4 open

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

## Not done: slice 4 (remove the development path)

Nothing of slice 4 is started. A fresh implementer should do it in this
workspace, as one commit on top. The brief:

**A. kiseki-board build_options (proposal 5.1)**

* With `KISEKI_BUILD_OPTIONS` missing or empty, `from_env_with` fails with
  this error: "no build options: firmware images are built with
  `cargo build-fw` (fw/README.md); a bare `cargo build` in fw/ builds
  nothing".
* Check this first: any option variable that is set and non-empty is
  refused, naming its replacement.
  * The replacements come from one table, moved into kiseki-board: today's
    `args::REMOVED_FLAGS` node texts, plus the bench keys, which point to
    `--set` or a test config's `set`.
  * The `REMOVED` rows stay.
* Drop `OptionsSource::Env`. `BuildOptions::empty()` gets an in-memory
  source instead.
* Rerun lines stay for every variable name.
* Rewrite the env-source tests in `tests_build.rs`.

**B. Both build.rs**

* `from_process_env()` becomes the first statement of `main()`.
* Remove `DEFAULT_BOARD`. A missing `board` option is an error.
* About 95 messages name `KISEKI_X=v`: reword each to the config
  spelling.
* The "Build it from fw/ with: ..." hints become "build it with
  `cargo build-fw`".
* Remove `ChipFamily::build_command` and `BuildTarget::build_command`.
* Rename `crate_default_feature` to `crate_base_feature`.

**C. Cargo features and fw/.cargo/config.toml**

* Remove the `default = [...]` feature from both firmware crates.
  `plan::assemble` then always passes `--features <chip>`.
* `fw/.cargo/config.toml`: remove the aliases and the runners. Keep
  `[build] target`, the rustc wrapper and `[env] DEFMT_LOG`.
* Drop `--no-default-features` from the two refusal steps in
  `check-fw.sh`.

**D. kiseki-fwbuild**

* `check_env` and `env_to_remove` cover only the option variable names
  and `KISEKI_BUILD_OPTIONS`.
* Reword the closing sentence of USAGE.
* Remove the migration test and its helper `effective` from
  `tests/testcfg.rs`.

**E. Host messages and fw comments (proposal section 14)**

* Host messages in kiseki-machine (devices.rs, machine.rs,
  peripherals.rs).
* kiseki-device main.rs.
* fw comments in logger.rs, outbox.rs and adc.rs.

**F. The doc sweep of proposal section 14 (slice 4 rows)**

* fw/README.md
* docs/dev/11-build-system.md
* docs/development.md, the firmware commands block
* docs/dev/12-status.md, including a status row for this work
* docs/hardware-test-queue.md
* .claude/agents/bench.md and implementer.md, then run
  scripts/sync-opencode-agents.sh
* The other docs listed in section 14

**G. Open beans**

Rewrite the open beans that spell `KISEKI_*` commands or the aliases.
Completed beans stay as they are.

**H. Records**

* Add an "As built" slice 4 section to the proposal.
* Complete bean ksk-kxs9. Only hwtest ksk-496y remains after it.

**Checks**

* check-host.sh
* check-fw-config.sh
* check-fw.sh
* check-fw.sh full
* By hand: `cd fw && cargo build` fails at once.
* By hand: `KISEKI_LINK=usb cargo build-fw ... --print` is refused, while
  `KISEKI_VCAN=x` is accepted.
* `tests/pinned_hash.rs` must still pass: build hashes do not change.

## Untested

* `--run` on hardware: hwtest 352 (ksk-496y).
* rust-analyzer reading `fw/rust-analyzer.toml` in an editor: a todo bean.
* Running the image of every file: it is built only.
