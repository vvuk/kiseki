# Firmware test configs: every image through `cargo build-fw` (built)

Status: built (all four slices; "As built" at the end, with every
deviation from the design). User decisions of 2026-12-08 are marked DECIDED
(also in `docs/decisions.md`). What the design text below marks PROPOSED,
and the decisions it lists as needed, were settled as recommended
(coordinator, 2026-12-08: "As built"); the marks are kept as the design's
record.
Bean: ksk-kxs9 (feature, the four slices as its checklist).

## 1. What it is and is not

It replaces the firmware build's individual `KISEKI_*` environment
variables (the "development path": `cd fw && KISEKI_BOARD=... cargo
build-h7`) with **test config files**: one image per file, built by `cargo
build-fw <file>`, looped over by `scripts/check-fw.sh`. After it, every
firmware image, whether for a printer, a bench or a check, is built by
the tool from KDL. There is one way to build an image, and one build hash
rule for all of them.

It is not:

* a change to what an image contains. Every check image keeps its option
  set, so firmware code, flash and RAM stay the same. One exception: the
  ELF bytes change once because the crates lose their `default` feature
  (section 5.3). The build hash does not change.
* a change to printer-config or board mode. A test config becomes a board
  mode or printer mode command through a thin layer (section 4.1).
* a loop inside the tool. `cargo build-fw` builds one image per call and
  never runs the tick-code guard. The script does the looping and the
  guard (DECIDED 3).
* a change to `KISEKI_BUILD_OPTIONS`. It stays as the tool-to-`build.rs`
  transport (DECIDED 1).

## 2. User decisions (DECIDED, 2026-12-08)

1. Every firmware image is built through `cargo build-fw`. The individual
   `KISEKI_*` build variables are removed and refused with a message naming
   `cargo build-fw`, as `build_options::REMOVED` does today.
   `KISEKI_BUILD_OPTIONS` stays. There are no hidden defaults: `DEFAULT_BOARD`
   goes from both `build.rs`, the `default = ["stm32g0b1re"]` (and
   `["rp2040"]`) feature goes, and so do the per-chip aliases (`build-small`,
   `build-h7`, `build-h750`, `build-f1`, `build-rp` and their `clippy-`/`run-`
   forms). A bare `cargo build` in `fw/` fails at once and names `cargo build-fw`.
2. Test images are files `fw/test-configs/<name>.kdl` (normal set) and
   `fw/test-configs/full/<name>.kdl` (full set). Each is a board-mode config
   with one header node first, `test-build`, followed by ordinary
   `--config-node` nodes. `board=` takes what build-fw takes. `config=` with
   `device=` builds a printer config's device instead.
3. `cargo build-fw <test-config.kdl>` recognises the header and builds that
   one image. `--print` adds a line naming the header's checks for the
   script. build-fw never loops over files and never runs the tick check.
4. `scripts/check-fw.sh [full] [--out DIR] [NAME...]` loops over the files:
   `--print`, build, `--clippy` if asked, `check-tick-code.sh` on the reported
   ELF straight after its build. Keeping images is opt-in: only `--out DIR`
   copies each image to `DIR/<name>/`. fmt and the fw-support tests stay
   fixed steps. The script uses the `checks-lib.sh` helpers.
5. rust-analyzer: a checked-in `fw/rust-analyzer.toml` names one test config.
   build-fw gains a small way to write the options file for it (section 9).
6. build-fw gains `--run`: build, then `probe-rs run` with defmt log
   streaming. It replaces the `run-*` aliases and keeps the flash path's
   safety posture where it applies (section 4.5).
7. Clippy is opt-in per file, by the header's `clippy` child.
8. The fixture boards move from `fw/check-boards/` to
   `fw/test-configs/boards/`. A test config names one by a path relative to
   the test config file (`board="boards/stm32f103-usb-check.board.kdl"`).

## 3. The file format

### 3.1 Shape

```kdl
// fw/test-configs/ebb36-i2c-spi-adxl.kdl
// EBB36 CAN with the eddy-probe bus and the on-board ADXL345: the tightest
// image (size budget) and the accelerometer's tick path.
test-build board="btt-ebb36-v1.2" {
    tick-code
}
i2c-bus "probe" scl="main:I2C.3" sda="main:I2C.4"
spi-bus "accel" from="main:SPI2"
accelerometer "a" from="main:ADXL345" bus="accel"
```

```kdl
// fw/test-configs/full/skr-bench-precise-interrupt-mirror.kdl
test-build board="btt-skr-mini-e3-v3.0" {
    features "bench-stream"
    set "step-mirror" "PB5,PB8,PB9"
}
firmware { step-output "precise-interrupt"; }
```

```kdl
// fw/test-configs/trident-tool.kdl: one real printer image, the tightest
test-build config="../../configs/printers/trident-manta-ebb36.kdl" device="tool"
```

### 3.2 The header node `test-build` (settled; DECIDED where marked)

| part | form | meaning |
|---|---|---|
| position | the first node of the file (comments before it are fine) | DECIDED. A `.kdl` input whose first node is `test-build` is a test config. Any other `.kdl` is a printer config, as today |
| `board=` | board id (no `/`, not ending `.kdl`: `configs/boards/<id>.board.kdl`) or a path **relative to the test config file** | DECIDED. Board mode on that board |
| `config=` | path to a printer config, relative to the test config file | printer mode. PROPOSED: the same base as `board=`, so the file has one path rule (the brief's example wrote it repo-relative; decision 2) |
| `device=` | device name | with `config=` only. May be left out when the config has one device, as `--device` may |
| child `clippy` | no arguments | DECIDED 7: the script also runs `--clippy` |
| child `tick-code` | no arguments | the script runs `fw/check-tick-code.sh` on the ELF |
| child `features` | one or more strings | cargo features, the same rules as `--features` (chip features refused) |
| child `set` | `set "<key>" <value>` (string, or an integer for the numeric keys), repeatable | bench options, the same rules as `--set` |

The rest of the file:

* with `board=`: config nodes exactly as `--config-node` takes them (device
  children such as `link`, `bootloader`, `firmware {}`; `i2c-bus`,
  `spi-bus`, `eddy-probe`, `neopixel`, `accelerometer`, `remove`; and
  `bridge`, which is a device child).
* with `config=`: nothing. To vary a printer config, write a board-mode test
  config or a machine config that includes it.

### 3.3 Validation errors

Each error gives the file, line and column (the `kiseki-kdl` diagnostics)
and, where it applies, a did-you-mean.

| case | error |
|---|---|
| `test-build` present but not first | "`test-build` must be the first node of a test config" |
| a second `test-build` | "one `test-build` per file" |
| neither `board=` nor `config=`, or both | "`test-build` needs `board=` or `config=` (one of them)" |
| `device=` with `board=` | "`device=` belongs to `config=`; board mode's device is `main`" |
| unknown property or child, or an argument | "unknown ... (expected board, config, device / clippy, tick-code, features, set)", with did-you-mean. `clippy "x"`: "`clippy` takes no value" |
| `clippy` or `tick-code` twice | "duplicate `...`" |
| `features`: a chip feature, or a bad name | the `--features` message ("chip features are chosen from the board's mcu") |
| `set`: unknown key, a firmware option, empty value, given twice | the `--set` messages. A firmware option reads "`watchdog` is a firmware option: write `firmware { watchdog #false }` in this file" |
| `tick-code` on an H7 or RP2040 image | "`tick-code`: the tick code guard covers the STM32G0 and STM32F1 images (fw/check-tick-code.sh)". The family comes from the board, so this is checked after resolving |
| `config=` file plus further nodes | "a printer-config test build takes no config nodes: edit the config, or use `board=`" |
| `board=`/`config=` file missing | the board mode / printer mode messages, with the path resolved against the test config's directory |
| the node errors (`device` node, unknown node, a bad `link`) | board mode's own messages, at the test config's line (section 4.1) |
| a test config given with `--board`, `--device`, `--config-node`, `--set`, `--features`, `--board-dir`, `--include-dir` | "`<file>` is a test config: it names its board, nodes, features and bench options itself (one source)" |

File names: `[a-z0-9-]+.kdl`, unique across the normal and full sets. The
script checks both; build-fw does not care about names.

## 4. `cargo build-fw` changes

### 4.1 Test config mode: a thin layer (settled)

`args::parse` stays as it is. When the input ends in `.kdl` (and not
`.board.kdl`), `--board` is absent, and the file's first node is
`test-build`, a new `crate::testcfg` module:

1. parses the header (section 3.2) and checks the flags (section 3.3);
2. blanks the header's span (the `board::blank` function, so every later
   line and column is unchanged);
3. fills in an `Args` that is exactly the equivalent command line:
   * `board=`: `input` = the board id or the resolved absolute path,
     `board_mode = true`, `config_nodes` = one layer (the file's text with
     the header blanked), `features`, `options` from `set`;
   * `config=`: `input` = the config's resolved path, `device`, `features`,
     `options`.
4. calls the existing `plan::plan`. From there it is board mode or printer
   mode unchanged.

The one change inside board mode: `config_nodes` entries become a small
enum, `Text(String) | File(String) | Layer { name: PathBuf, text: String }`.
`Layer` is the test config body, named by its path for diagnostics. Today
the `@` prefix decides. Nothing else in `board.rs`, `printer.rs` or
`plan.rs` changes.

The test config is one layer, while `--config-node` flags are one layer
per flag. The single difference: two nodes of the same type and name in one
test config are an error ("duplicate"), where two flags would replace one
another with a warning. The options and the hash are otherwise identical.

### 4.2 `--print` additions

Two lines, after `hash:`:

```text
test:     clippy tick-code            (or: test:     none)
same as:  cargo build-fw btt-ebb36-v1.2 --board --config-node 'i2c-bus "probe" scl="main:I2C.3" sda="main:I2C.4"' ...
```

* `test:` lists the header's checks in a fixed order (`clippy`,
  `tick-code`). The script reads this one line. It appears only for a
  test config.
* `same as:` is the equivalent command line, one `--config-node` per node.
  Bench briefs and hwtest beans can quote it, and it is the claim the
  build hash test (section 12) checks.

### 4.3 Flags with a test config

| flag | with a test config |
|---|---|
| `--print`, `--clippy`, `--out DIR` | as today |
| `--flash` and its flags | allowed: a bench image is flashed from its file (`--flash --flash-method probe-rs`, ...) |
| `--run` (4.5), `--options-file` (section 9) | allowed |
| `--board`, `--device`, `--config-node`, `--set`, `--features`, `--board-dir`, `--include-dir` | refused (section 3.3) |
| `--elf` | allowed with `--flash` or `--run`, as for any input: the hash is checked against the file's options |

### 4.4 Build hash identity

A test config image carries the same build hash as the equivalent
board-mode command, and as the equivalent printer-mode command for a
`config=` file. The reason is structural: the `Args` are the same, the
board-mode derivation is the same, and the hash (`image_build_hash`) holds
the board's content, the link, the options, the features and the bench
terms, never a layer's name or path. Tested for every file in
`fw/test-configs/` (section 12).

### 4.5 `--run` (settled; the write and the unreachable board changed in the review round: "As built", slice 3)

`cargo build-fw <input> --run [--probe VID:PID[:SN]] [--force-release]
[--accept-unknown-state] [--dead-board] [--yes] [--port TTY]`

| step | what |
|---|---|
| 1 | build the image (or take `--elf`, with its identity check) |
| 2 | the flash step's **pre-flight for the probe-rs method**, unchanged: refused while a daemon owns the device, while it moves, while a heater is on, while a driver is enabled (unless `--force-release`), while its state is unknown (unless `--accept-unknown-state` or `--dead-board` with `--yes`); the probe chosen and named; the chip UID read through the probe and compared with the UID the board reported |
| 3 | instead of `probe-rs download` + `reset` + the come-back check: `probe-rs run --chip <mcu> --probe <sel> <elf>` in the foreground, stdout and stderr passed through (the defmt log), until the user stops it. Exit status is probe-rs's |

How it relates to `--flash --flash-method probe-rs`:

* `--run` is that same flow with the last step replaced. It is a
  `kiseki-flash` method variant (`Method::ProbeRsRun`) that shares the
  pre-flight. It is not a second safety implementation.
* `--run` and `--flash` together are refused ("`--run` flashes and runs;
  give one"). So are `--run --flash-method katapult|rp2040-rom` and `--run
  --clippy`.
* There is no come-back check: probe-rs holds the core, and the log is the
  evidence. A user who wants the hash check uses `--flash`, then `probe-rs
  attach` for the log (documented in fw/README).
* Chips: whatever probe-rs knows by the board's `mcu`. The flash step's
  window check applies. The H750's Katapult slot (`0x0802_0000`) is outside
  the flash map probe-rs has for the part, so `--run` on the H750 is
  refused with that reason (today: no `run-h750` alias, fw/README
  "STM32H750").
* This is stricter than the `run-*` aliases it replaces, which checked
  nothing. The bench's "flash a bench image with the drivers held off" use
  is unchanged, because a held-off driver is not enabled.
* An hwtest bean for `--run` on the SKR is created by the slice that builds
  it.

### 4.6 `--set opt-level` without the development path (settled)

Today an `opt-level` experiment needs `CARGO_PROFILE_<P>_OPT_LEVEL` beside
`KISEKI_OPT_LEVEL`, and the tool strips `CARGO_PROFILE_*`. With the
development path gone, the tool passes `--config
'profile.<profile>.opt-level="<v>"'` to cargo when `opt-level` is set. That
is cargo's own flag, built by the tool, so it is not the caller's
environment. This is what hwtests that use a profile override (the sweep
image) need.

## 5. Removing the variables

### 5.1 `kiseki-board::build_options`

* `from_env_with`: no `KISEKI_BUILD_OPTIONS` (or an empty one) is an error:
  "no build options: firmware images are built with `cargo build-fw`
  (fw/README.md); a bare `cargo build` in fw/ builds nothing".
* Any `OptionKey::env_name()` variable non-empty is an error, first and
  whatever else is set: "`KISEKI_STEP_OUTPUT` is no longer read (user
  decision 2026-12-08): build with `cargo build-fw`; this option is
  `firmware { step-output ... }` in the config" (bench keys: "`--set
  step-mirror=...` or `set` in a test config"). The replacement text comes
  from one table. It is today's `args::REMOVED_FLAGS` node texts plus the
  bench keys, moved to `kiseki-board` so both refusals read it. The old
  `REMOVED` rows stay.
* `OptionsSource::Env` goes. `env_name()` stays, for the refusal and the
  rerun lines. Every name keeps a `rerun-if-env-changed` line, so setting
  one triggers the refusal at once.
* `KISEKI_BUILD_OPTIONS` relative path: resolved against the `fw/`
  workspace root (`CARGO_MANIFEST_DIR/..`). That is section 9's one need.
  Today the path must be absolute. Absolute paths keep working.
* Only option names are refused. Other `KISEKI_*` variables (`KISEKI_VCAN`,
  `KISEKI_REMOTE_HOST`, `KISEKI_UPDATE_FIXTURE`) are not build options, and
  `build.rs` ignores them. OPEN, noted while designing: `cargo build-fw`'s
  own `check_env` refuses every non-empty `KISEKI_*` today, so a shell with
  `KISEKI_VCAN` or `KISEKI_REMOTE_HOST` set cannot run the tool. Slice 4
  narrows it to the option names and `KISEKI_BUILD_OPTIONS`.

### 5.2 Both `build.rs`

* `DEFAULT_BOARD` goes. A missing `board` option is an error: "the options
  file has no `board`: write it with `cargo build-fw`".
* The bare-`cargo build` failure (DECIDED "at once"): PROPOSED as the first
  statement of `main()` in both scripts. It fails before any firmware crate
  compiles, but after the scripts' host build-dependencies (`kiseki-board`,
  `kiseki-fw-support` with `build`) have compiled. Warm, that is about a
  second; cold, it is tens of seconds (unmeasured). Alternative: Decision
  5.
* Messages: every `KISEKI_X=v` in an error or warning names the option as
  the config spells it (`step-output "precise-interrupt"`, `firmware { status-pin }`,
  `--set steps-per-tick-limit`). The "Build it from fw/ with: KISEKI_BOARD=...
  cargo build-h7" hints (target, chip feature, opt level, log) become "build
  it with `cargo build-fw`": those mismatches only happen for a hand-run
  cargo. That is about 80 message strings in `kiseki-fw-stm32/build.rs` and
  about 15 in `kiseki-fw-rp/build.rs`, text only.
* `ChipFamily::build_command` and `BuildTarget::build_command`
  (`kiseki-board::build_target`) go with the aliases.

### 5.3 Cargo features, aliases, `fw/.cargo/config.toml`

* `default = ["stm32g0b1re"]` and `default = ["rp2040"]` go.
  `plan::assemble` always passes `--features <chip>` (no
  `--no-default-features` needed). `BuildTarget::build_feature` keeps its
  rule: the family's base feature when the part fits it, so the EBB36's
  G0B1CB builds with `stm32g0b1re`. `crate_default_feature` is renamed
  `crate_base_feature`. The ELF bytes change once, because the feature set
  enters the crate's symbol hash. The **build hash does not change**:
  `extra_features` already drops the chip features and `default`. Images
  on the bench boards stay accepted.
* `[alias]` loses every entry. `[target.*] runner` lines go (`--run` names
  the chip itself).
* PROPOSED to keep `[build] target = "thumbv6m-none-eabi"`, the
  `rustc-wrapper` and `[env] DEFMT_LOG`. The tool passes `--target` and
  `DEFMT_LOG` itself, so for images they are not defaults. They serve
  `fw/step-time-bench/run.sh` (its own workspace under `fw/`, a plain
  `cargo build`) and give RA's cargo calls a target. Alternative: Decision
  6.
* `fw/Cargo.toml` `default-members` stays (`kiseki-fw-stm32`,
  `kiseki-fw-support`), and only its comment changes. A bare `cargo build`
  then reaches the firmware build script and fails there.

### 5.4 Expected refusals that need `build.rs` itself

Two `full` steps today prove the firmware's own refusals of USB beside a
CAN bridge on the F103. `cargo build-fw` refuses that combination earlier,
at plan time (`check-fw-config.sh` covers it), so these two steps must
bypass the tool. They stay raw cargo lines in `check-fw.sh`, fed by
checked-in **options fixtures**, not test configs:

| file | content | used by |
|---|---|---|
| `fw/test-configs/refusals/f1-usb-can-bridge.options.kdl` | `board "fw/test-configs/boards/stm32f103-usb-check.board.kdl"`, `status-pin "PC13"`, `can-bridge "can"` | `expect_refusal 'share one 512-byte packet SRAM' env KISEKI_BUILD_OPTIONS=$ROOT/fw/test-configs/refusals/f1-usb-can-bridge.options.kdl DEFMT_LOG=off cargo build --profile release-small -p kiseki-fw-stm32 --target thumbv7m-none-eabi --features stm32f103cb` |
| `fw/test-configs/refusals/f1-usb.options.kdl` | `board ...`, `status-pin "PC13"` | the `compile_error` line, unchanged except the variable: `... cargo rustc -p kiseki-fw-stm32 --profile release-small --target thumbv7m-none-eabi --features stm32f103cb -- --cfg link_can` |

The `board` value is repo-relative, as `build.rs` joins it with the repo
root. These are the only raw cargo builds left in the repo. A comment in
the script says why. Every other expected refusal (bridge plus USB at plan
time, bus options, flash plans) is already a `--print` line in
`check-fw-config.sh` and stays there.

## 6. `scripts/check-fw.sh`

```text
scripts/check-fw.sh [full] [--out DIR] [NAME...]
```

| part | behaviour |
|---|---|
| fixed steps | `cargo fmt --check` and the fw-support tests in `fw/`, as now. With `full`, also the two refusal steps (5.4). Skipped when NAMEs are given (only those images) |
| files | `fw/test-configs/*.kdl`, plus `fw/test-configs/full/*.kdl` with `full`, sorted by name. `boards/` and `refusals/` are not matched. NAME: a stem, looked up in the normal set and then the full set (`full/NAME` is accepted too), at any level |
| per file | (1) `expect_out 'test:' cargo build-fw F --print`: keep the `test:` and `elf:` lines from its output; (2) `step cargo build-fw F [--out DIR/<name>]`; (3) if `tick-code`: `step fw/check-tick-code.sh <elf>` **at once**, before the next build can overwrite it; (4) if `clippy`: `step cargo build-fw F --clippy` |
| `--out DIR` | the tool copies `<board>-<link>.elf` (and `.uf2`) into `DIR/<name>/`. The script also writes `DIR/<name>/print.txt` (the `--print` text: options, hash, `same as:`). Without `--out`, nothing beyond `fw/target` is kept |
| checks | a name in both sets, or a malformed name, fails the script before anything is built |
| helpers | `step`, `expect_out`, `expect_refusal`, `finish` from `checks-lib.sh`. The per-step durations print as now |

The old first step, "one real image through the tool" (the Trident
toolhead), becomes the test config `trident-tool.kdl`. The RP2040 UF2 step
(`cargo run -p kiseki-uf2`) goes, because build-fw writes the UF2 itself
(`run.rs`), next to the ELF as `kiseki-fw-rp.uf2`.

`fw/check-tick-code.sh` loses its default ELF path (the default image is
gone): the path argument becomes required.

**Artifacts.** cargo writes one ELF per crate, target and profile, and each
build overwrites the last:

| ELF in `fw/target/` | written by (in the mapping below) |
|---|---|
| `thumbv6m-none-eabi/release/kiseki-fw-stm32` | `skr*` |
| `thumbv6m-none-eabi/release-small/kiseki-fw-stm32` | `ebb36*`, `g0-lis2dw`, `trident-tool` |
| `thumbv7em-none-eabihf/release/kiseki-fw-stm32` | `manta*`, `octopus*`, `zero-main*` |
| `thumbv7m-none-eabi/release/kiseki-fw-stm32` | `f1-usb`, `zero-toolhead*` |
| `thumbv6m-none-eabi/release/kiseki-fw-rp` (+ `.uf2`) | `eddy-usb*` |

After a run, `fw/target` holds whichever file of each group came last. That
is why the tick check runs straight after its build, and why anything worth
keeping goes through `--out`.

## 7. Mapping: every current `check-fw.sh` step

Board-mode node shorthands: `I2C(a,b)` = `i2c-bus "probe" scl="main:a"
sda="main:b"`; `SPI(x)` = `spi-bus "<n>" from="main:x"`; `ACC(k)` =
`accelerometer "a" from="main:k" bus="accel"`; `FW{..}` = `firmware {..}`.
Checks: b = build (every file), c = `clippy`, t = `tick-code`.

| current step(s) | set | file | header / nodes | checks |
|---|---|---|---|---|
| `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool` | normal | `trident-tool` | `config="../../configs/printers/trident-manta-ebb36.kdl" device="tool"` | b |
| `cargo fmt --check`; fw-support tests | normal | fixed steps | | |
| `cargo build --release` + tick | normal | `skr` | `board="btt-skr-mini-e3-v3.0"` | b t |
| `STEP_OUTPUT=precise-interrupt` build + tick; its clippy | normal | `skr-precise-interrupt` | `FW{step-output "precise-interrupt"}` | b c t |
| `I2C_BUS=EXP1.4,EXP1.5` clippy (normal), build (full) | normal | `skr-i2c-exp1-4` | `I2C(EXP1.4,EXP1.5)` | b c (the build moves to normal, Decision 1) |
| `I2C_BUS=EXP1.8,EXP1.6` build | full | `skr-i2c-exp1-8` | `I2C(EXP1.8,EXP1.6)` | b |
| timed + `STEP_MIRROR=PB5,PB8,PB9` + `bench-stream` build | full | `skr-bench-precise-interrupt-mirror` | `features "bench-stream"; set "step-mirror" "PB5,PB8,PB9"`; `FW{step-output "precise-interrupt"}` | b |
| EBB `I2C.3,I2C.4` + `SPI2` + `ADXL345` build-small + tick | normal | `ebb36-i2c-spi-adxl` | `board="btt-ebb36-v1.2"`; `I2C(I2C.3,I2C.4)`, `SPI(SPI2)` named `accel`, `ACC(ADXL345)` | b t |
| EBB `SPI2` + `ADXL345` clippy-small | normal | `ebb36-adxl345` | `SPI(SPI2)`, `ACC(ADXL345)` | b c (now also built, Decision 1) |
| LIS2DW fixture build-small + clippy-small | normal | `g0-lis2dw` | `board="boards/stm32g0b1-lis2dw-check.board.kdl"`; `SPI(SPI2)`, `ACC(LIS2DW)` | b c |
| EBB build-small; EBB clippy-small | full | `ebb36` | | b c |
| EBB `LINK=usb` build-small | full | `ebb36-usb` | `link "usb"` | b |
| EBB `I2C.3,I2C.4` build-small | full | `ebb36-i2c` | `I2C(I2C.3,I2C.4)` | b |
| EBB `SPI1` build-small + tick; its clippy | full | `ebb36-spi1` | `SPI(SPI1)` | b c t |
| EBB `UNUSED_MOTORS=E` build-small + tick; its clippy-small (ksk-0dnm) | full | `ebb36-unused-e` | `FW{unused-motors "E"}` | b c t |
| Manta `MOT-SPI` + `SOCKET_MODULES=M1=tmc2209,M2=tmc5160` build-h7 + clippy | normal | `manta-sockets` | `board="btt-manta-m8p-v2.0"`; `SPI(MOT-SPI)`, `FW{socket-modules "M1=tmc2209" "M2=tmc5160"}` | b c |
| Manta `CAN_BRIDGE=can` build-h7 + clippy | normal | `manta-can-bridge` | `bridge "can" interface="can0"` | b c |
| G0 UART bus + SPI TMC5160 fixture build + tick + clippy (ksk-0dnm) | normal | `g0-uart-spi` | `board="boards/stm32g0b1-uart-spi-check.board.kdl"`; `FW{status-pin "PC13"}`, `SPI(SPI1-BUS)` | b c t |
| Octopus `SPI1` + mixed socket modules build-h7 + clippy (ksk-0dnm) | full | `octopus-mixed-modules` | `SPI(SPI1)`, `FW{socket-modules "MOTOR0=tmc2209" "MOTOR1=tmc5160" "MOTOR2=tmc2209@1"}` | b c |
| Manta `MOT-SPI`, no socket modules, build-h7 + clippy (ksk-0dnm) | full | `manta-mot-spi` | `SPI(MOT-SPI)` | b c |
| Manta, one TMC2209 module and every `comm-pin-idle` state build-h7 + clippy (ksk-d7w0) | full | `manta-comm-pin-idle` | `FW{socket-modules "M1=tmc2209"; comm-pin-idle "M2=low" "M3=float" "M4=untouched" "M5=pull-down" "M6=high" "M7=pull-up"}` | b c |
| Octopus build-h7 + clippy | full | `octopus` | `board="btt-octopus-v1.1-h723"` | b c |
| Manta build-h7 + clippy | full | `manta` | | b c |
| Octopus `SPI1` build-h7 + clippy | full | `octopus-spi1` | `SPI(SPI1)` | b c |
| Manta `SPI3` build-h7 + clippy | full | `manta-spi3` | `SPI(SPI3)` | b c |
| Zero main `DRV-SPI` build-h750 + clippy | normal | `zero-main-drv-spi` | `board="sovol-zero-main"`; `SPI(DRV-SPI)` | b c |
| Zero main build-h750 + clippy | full | `zero-main` | | b c |
| Zero main `CAN_BRIDGE=can` build-h750 + clippy | full | `zero-main-can-bridge` | `bridge "can" interface="can0"` | b c |
| F1 USB fixture + `STATUS_PIN=PC13` build-f1 + clippy | normal | `f1-usb` | `board="boards/stm32f103-usb-check.board.kdl"`; `FW{status-pin "PC13"}` | b c |
| Zero toolhead + `SPI2` + `LIS2DW` build-f1 + tick + clippy (ksk-iwoq, added on the rebase onto it) | normal | `zero-toolhead-lis2dw` | `board="sovol-zero-toolhead"`; `FW{unused-motors "E"}`, `SPI(SPI2)`, `ACC(LIS2DW)` | b c t |
| Zero toolhead + `SPI2` build-f1 + clippy | full | `full/zero-toolhead-spi2` | `board="sovol-zero-toolhead"`; `FW{unused-motors "E"}`, `SPI(SPI2)` | b c |
| Zero toolhead build-f1 + clippy | full | `zero-toolhead` | `FW{unused-motors "E"}` | b c |
| F1 USB + `CAN_BRIDGE` refused by `build.rs` | full | raw step, `refusals/f1-usb-can-bridge.options.kdl` (5.4) | | refusal |
| F1 USB `--cfg link_can` refused by `compile_error` | full | raw step, `refusals/f1-usb.options.kdl` (5.4) | | refusal |
| RP `I2C_BUS=LDC-I2C` build-rp + UF2 + clippy-rp | normal | `eddy-usb` | `board="btt-eddy-usb"` (board mode declares the board's probe and its `LDC-I2C` bus) | b c |
| `cargo clippy-rp` (no I2C) | full | `eddy-usb-no-probe` | `remove` nodes for the board's probe and its bus (names from the board file) | b c (now also built, Decision 1) |

Normal set: 14 files. Full set adds 18 files and 2 refusals (32 in all since ksk-0dnm added the G0 UART + SPI fixture image to the normal set and two H7 images to the full set; 29 before, since the rebase onto ksk-iwoq, which added the toolhead's LIS2DW image to the normal set and moved the plain `SPI2` one to the full set). The total
number of images built rises by 3 (`skr-i2c-exp1-4` moves into normal, and
`ebb36-adxl345` and `eddy-usb-no-probe` are now built). That cost is
Decision 1.

**Migration check (slice 2):** for each file, the `--print` options text
must equal the options the old variable set gave (`BuildOptions` built from
the old variables, through the code path slice 3 removes). This is a
one-time test in slice 2. It is recorded in the as-built section and
dropped in slice 3, together with the env path it calls. Any difference,
such as a board-mode default the variables did not set or a bus name
spelled differently, is fixed in the file or reported.

## 8. Fixture boards move to `fw/test-configs/boards/` (DECIDED 8)

**Bases.** Neither fixture uses `based-on`. `stm32g0b1-lis2dw-check` is a
full copy of the EBB36 file with its accelerometer replaced, and
`stm32f103-usb-check` stands alone. `Board::load` looks up bases in the
board file's own directory only. `build.rs` loads with `Board::load` and
watches that directory (`rerun-if-changed` on the parent). The tool and
`kiseki-config` (`board_dirs` = the board file's directory in board mode)
do the same. So the move needs no loader change.

PROPOSED rule: fixture boards are self-contained (no `based-on`), enforced
by a test that loads each `fw/test-configs/boards/*.board.kdl` with only
its own directory as the search path (it fails on a base, with "copy the
base or add the search path"). If a fixture ever needs a base from
`configs/boards/`, the alternative (Decision 7) is a second search
directory, `configs/boards`, in `build.rs` (with a `rerun-if-changed` on
it), the tool's board mode and the config loader. All three already take a
search list (`Board::load_with_search_path`, `LoadOptions::board_dirs`).

**Board option value.** A fixture is not under `configs/boards`, so its
`board` option is the absolute path (`plan::board_option_value`). The build
hash holds the board's content and link, never its path, so moving the
files changes no hash.

**References to update** (each in the slice that moves the files, slice 2):

| file | reference |
|---|---|
| `scripts/check-fw.sh` | `F1_USB=`, `LIS2DW=` (replaced by the test configs) |
| `scripts/check-fw-config.sh` | `F1_USB=` (line 19); the LIS2DW `--print` line (line 74) |
| `crates/kiseki-fwbuild/tests/printer.rs` | line 1291 |
| `crates/kiseki-config/tests/bridge.rs` | line 272 (`board_dirs`) |
| `crates/kiseki-config/tests/config.rs` | lines 3863 (doc comment), 3883 (`board_dirs`) |
| `fw/kiseki-fw-support/src/tables.rs` | line 3920 (`/../check-boards/...` becomes `/../test-configs/boards/...`) |
| `AGENTS.md` | repo map `fw/` row (line 74) |
| `fw/README.md` | lines 449, 1840, 1842, 2213, 2218 |
| `docs/dev/12-status.md` | lines 155, 203 |
| `docs/resonance-measurement-proposal.md` | line 2512 |
| the fixture files' own comments | `KISEKI_STATUS_PIN` and `KISEKI_BOOTLOADER`/`KISEKI_CAN_BITRATE` texts |
| `.beans/ksk-uwvy` (hwtest 343, open) | the build command |
| `.beans/ksk-bthe`, `.beans/ksk-pirk`, `docs/handoff/ksk-bthe.md` | completed records: left as written (Decision 8) |

## 9. rust-analyzer (DECIDED 5; mechanism settled)

The problem: RA runs `cargo check` and the build scripts in `fw/`. Without
`DEFAULT_BOARD` and the variables, it needs `KISEKI_BUILD_OPTIONS`, the
chip feature, the target and a matching `DEFMT_LOG`. A checked-in file
cannot hold an absolute path.

Mechanism:

1. **`cargo build-fw <input> --options-file PATH`**: resolve as `--print`
   would, write the options text to PATH (relative to the caller), build
   nothing. Print:

   ```text
   options:  fw/test-configs/rust-analyzer.options.kdl (written)
   env:      KISEKI_BUILD_OPTIONS=<that path> DEFMT_LOG=info
   cargo:    --target thumbv6m-none-eabi --features stm32g0b1re --profile release
   ```

   It works with any input. It is refused with `--print`, `--clippy`,
   `--flash`, `--run` and `--out`.
2. **A checked-in golden options file**, `fw/test-configs/rust-analyzer.options.kdl`,
   written by that command from the test config `fw/rust-analyzer.toml`
   names. Its text is canonical and holds no paths for a `configs/boards`
   board (`render`: the board id), so it is the same in every checkout.
3. **`fw/rust-analyzer.toml`** (checked in):

   ```toml
   # Firmware view for rust-analyzer: the image of fw/test-configs/skr-i2c-exp1-4.kdl.
   # Regenerate after changing that file or the build options:
   #   cargo build-fw fw/test-configs/skr-i2c-exp1-4.kdl --options-file fw/test-configs/rust-analyzer.options.kdl
   # (test rust_analyzer_view_is_current in kiseki-fwbuild checks this file and the options file)
   [cargo]
   target = "thumbv6m-none-eabi"
   features = ["stm32g0b1re"]
   extraEnv = { KISEKI_BUILD_OPTIONS = "test-configs/rust-analyzer.options.kdl", DEFMT_LOG = "info" }
   [check]
   command = "clippy"
   ```

   The relative `KISEKI_BUILD_OPTIONS` is resolved by `build.rs` against
   `fw/` (5.1). A fresh clone works without running anything.
4. **Test** `rust_analyzer_view_is_current` (kiseki-fwbuild): parse the
   comment's test config name, resolve it, and compare the target, the
   feature list (`[build_feature]`), `DEFMT_LOG` (from the `log` option)
   and the golden file's text. On a mismatch it fails and names the
   regenerate command.

Limits, stated:

* RA analyses one chip family at a time. With a G0 view, `kiseki-fw-rp`'s
  build script fails ("board is not an RP2040 board"). RA shows that, and
  the RP crate is not analysed. To work on it, point the file at
  `eddy-usb.kdl` and regenerate. The choice of `skr-i2c-exp1-4` (USB link,
  I2C, G0 512 KiB) is PROPOSED.
* `rust-analyzer.toml` support is "work in progress" in RA's manual
  (rust-analyzer.github.io/book/configuration, read 2026-12-08), which does
  not say which `cargo.*` keys it honours. OPEN, to be checked in slice 3
  on the RA in use. If the file is ignored, the same four keys go into the
  editor's settings, documented in fw/README. The golden options file and
  the relative path work the same either way.
* With `--workspace` and `features = ["stm32g0b1re"]`, cargo must accept a
  feature only one selected package has (resolver 3). OPEN, to be checked
  in slice 3.

## 10. Bench work afterwards

* **Images**: `cargo build-fw <board> --board --config-node ... --set ...
  --features ...` as today, or a test config file: `cargo build-fw
  fw/test-configs/full/skr-bench-precise-interrupt-mirror.kdl --out <results>/img`.
  `--print`'s `same as:` line is the one-line form to paste into a bean.
* **Run under the probe**: `cargo build-fw <input> --run [--probe ...]`
  replaces `cd fw && cargo run --release` / `cargo run-h7`. The SWD
  last-resort command of hwtest 17 becomes `cargo build-fw
  btt-skr-mini-e3-v3.0 --board --config-node 'bootloader "none"'
  --config-node 'firmware { watchdog #false }' --run --dead-board`
  (asked on the terminal; without one `--accept-unknown-state --probe
  <sel> --yes` too).
* **Profile override**: `--set opt-level=s` (4.6) replaces
  `KISEKI_OPT_LEVEL=s CARGO_PROFILE_RELEASE_OPT_LEVEL=s`.
* `.claude/agents/bench.md` step 1: the sentences "A brief that still spells
  the old `KISEKI_*` variables is built with the equivalent config node" and
  "The direct `fw/` builds with variables are the development path ...; use
  them only where the tool has no equivalent (`cargo run` under the probe,
  a cargo profile override)" are replaced by: test configs, `--run`, `--set
  opt-level`, and "there is no direct build: a `KISEKI_*` variable is
  refused". The opencode agent copies are regenerated
  (`scripts/sync-opencode-agents.sh`).
* `docs/hardware-test-queue.md` "Common setup": the paragraph at lines
  57-67 (the `cargo build-f1` image line, "The direct builds with
  `KISEKI_*` ... only where the tool has no equivalent") and line 163 (`cargo
  run --release` in `fw/` for the defmt log) are rewritten to `--run` and
  test configs.
* Open hwtest beans that spell `KISEKI_*` commands (16 of the 40 beans that
  contain such a command) are rewritten to the tool command for the same
  image. Completed ones stay as records (Decision 8).

## 11. Fault, stop, host loss, restart

No run-time behaviour changes. No image changes except its ELF bytes
(5.3). The one new board-touching path is `--run`. Its refusals are the
flash step's (4.5): a moving, heating or energised board is refused before
the probe resets it, and the chip UID is checked before writing. A `--run`
killed by Ctrl-C leaves the chip running the new image, as `probe-rs run`
does. That is the same as the aliases.

## 12. Testing

All on the host. Nothing needs the simulator or virtual time, because no
host run-time code changes.

| test | where |
|---|---|
| header parse: every row of 3.3, with file:line | `kiseki-fwbuild` unit tests (`testcfg`) |
| a test config's plan equals the plan of its `same as:` command: options text and build hash, **for every file in `fw/test-configs/`** (normal and full) | `kiseki-fwbuild/tests/testcfg.rs` |
| `--print` has `test:` and `same as:`; a printer config has neither | same |
| relative paths resolved against the file; a board id stays an id | same |
| `--run` flag combinations refused; `Method::ProbeRsRun` command line; pre-flight shared (the existing flash tests with the run variant) | `kiseki-flash` tests, `kiseki-fwbuild` args tests |
| `--set opt-level` adds the cargo `--config` | `kiseki-fwbuild` plan tests |
| `--options-file` writes the canonical text; RA view current | `kiseki-fwbuild` |
| fixture boards self-contained | `kiseki-board` or `kiseki-fwbuild` test over `fw/test-configs/boards/` |
| any option variable refused with its replacement; none at all refused naming `cargo build-fw`; a relative `KISEKI_BUILD_OPTIONS` resolved against fw/; non-option `KISEKI_*` ignored | `kiseki-board` `tests_build.rs` (rewrite of the env-source tests) |
| `every_kiseki_variable_in_the_firmware_build_is_in_the_table` | kept |
| migration: each file's options equal the old variable set's | slice 2 only (7) |
| the images | `scripts/check-fw.sh` and `full`, once per slice that touches them |

## 13. Costs

* Flash, RAM, wire, CPU on the device: none. Firmware code is unchanged.
* Check time: each file costs 2 or 3 tool calls (`--print`, build,
  `--clippy`). Each call is `cargo run -q -p kiseki-fwbuild` (warm) plus
  `cargo metadata` in `fw/`, estimated at 0.3 to 1 s (unmeasured), so
  about 15 to 40 s per normal run and 30 to 90 s per full run. The 3 extra
  images (Decision 1) add roughly 1 to 2 minutes, also unmeasured. Slice 2
  reports the script's measured durations against today's.
* Code: `testcfg` module about 250 lines plus tests; `--run` about 150
  lines across `kiseki-fwbuild` and `kiseki-flash`; `--options-file` about
  60; `build_options` about 80 changed; `build.rs` message edits about 100
  strings; `check-fw.sh` rewritten, about 120 lines. Plus 28 test configs
  and 2 options fixtures.

## 14. Every text that changes

| file | change | slice |
|---|---|---|
| `AGENTS.md` | docs index row (this doc); repo map `fw/` row (`fw/test-configs/`, fixture boards moved); the checks-table rows for `check-fw.sh` (arguments, `--out`) | 0, 2 |
| `docs/decisions.md` | the 2026-12-08 bullet (done in this design commit); the 2026-12-01/02 bullet's sentence "direct `fw/` builds ... stay as the development path" marked superseded | 0 |
| `docs/development.md` | check-fw usage (lines 13-14, 171-177); the firmware commands block (274-286) becomes `cargo build-fw` lines | 2, 4 |
| `fw/README.md` | "Build" (403-480: commands, ELF list, "every image", the variable table) rewritten to the tool and test configs; "Build options file" (481-515: two sources become one, relative path); "The build tool" (byte-identical claims become history); every section naming a `KISEKI_*` variable or an alias (about 195 mentions); "Flash and run with a debug probe" (2304-2352) becomes `--run`; RP2040 UF2 path | 4 |
| `docs/dev/11-build-system.md` | alias table (29-35), data-flow diagram (49), steps (62-68), variable table (113-144) becomes the options-file table, line 183, 273 | 4 |
| `docs/dev/12-status.md` | build lines in the size table (155 and others) as tool commands; status row for this work | 2, 4 |
| `docs/user/04-building-firmware.md` | line 182 ("built directly in `fw/` with `KISEKI_*`"): removed; test configs and `--run` described | 3, 4 |
| `docs/user/05-flashing.md` | "Debug probe": `--run` beside `--flash --flash-method probe-rs` | 3 |
| `docs/hardware-test-queue.md` | section 10 | 4 |
| `.claude/agents/bench.md`, `implementer.md` (+ opencode copies) | section 10; implementer line 18 | 4 |
| `docs/firmware-build-proposal.md`, `docs/board-mode-config-proposal.md` | pointer to this doc (done in this design commit) | 0 |
| other docs naming variables as option names (`can-bridge-proposal`, `driver-table-proposal`, `eddy-probe`, `rp2040`, `tmc5160`, `thermal`, `protocol`, `motion`, `config`, `board-definition`, `resonance-measurement-proposal`, `katapult-interface`, `daemon-proposal`, `step-timing-proposal`, user 02 and 06, dev 05 and 09) | each `KISEKI_X` written as the option or config node it is; history sections left alone | 4 |
| host messages naming variables: `kiseki-machine` `devices.rs:109`, `machine.rs:1320,1327`, `peripherals.rs:219-227`; `kiseki-device` `main.rs:212` (`cargo build-rp` + `kiseki-uf2`) | worded with config nodes / `cargo build-fw` | 4 |
| fw source comments: `logger.rs`, `outbox.rs`, `adc.rs` ("`cargo build-rp && cargo clippy-rp`") | the `eddy-usb` test config | 4 |
| `fw/check-tick-code.sh` | ELF argument required; comment naming "default `cargo build --release`" | 2 |
| `fw/Cargo.toml`, both crates' `Cargo.toml` feature comments, `fw/.cargo/config.toml` | 5.3 | 3 |
| `kiseki-fwbuild` `USAGE` | test config form, `--run`, `--options-file`; the closing "the variables are for building by hand in fw/" sentence | 1, 3 |
| tests: `kiseki-board/src/tests_build.rs` (`build_command` asserts at 129-132, 504-553; env-source tests at 300-360; 979-987), `kiseki-fwbuild/tests/tool.rs` (213 default-feature comment; 300-316), fixture paths (section 8) | rewritten | 2, 3 |

## 15. Older text that disagrees

* `docs/decisions.md` (2026-12-01 and 2026-12-02): "The direct `fw/`
  builds with `KISEKI_*` variables stay as the development path." This is
  superseded by the 2026-12-08 decision. The old bullet gets a pointer;
  its text is not deleted.
* `docs/firmware-build-proposal.md` Decision 4 (a), "keep all as overrides
  for direct `fw/` builds", and Decision 7 (a), "keep direct `fw/` builds"
  in the check block: superseded. A pointer is added at the top of its
  "Decisions" section.
* `docs/board-mode-config-proposal.md` 2.6: "The 'generic-board image'
  (empty option set) is now only a direct `fw/` build with no `KISEKI_*`."
  After this work that image does not exist: a bare build fails. The
  host's refusal text naming it is reworded in slice 4. A pointer is added.
* `fw/README.md` "Build options file": "Measured: the images from the file
  and from the variables are byte-identical". That stays true as history,
  but there is no second source any more.

## 16. Slices

| slice | content | crates / files | size |
|---|---|---|---|
| **1. Test config mode** | `testcfg` (header, errors, blanking, `Args`), `Layer` config-node entry, `--print` `test:`/`same as:`, flag refusals, `--set opt-level` via cargo `--config`, USAGE; tests of section 12 rows 1-4 and 6 on a few in-test files | `kiseki-fwbuild` | about 500 lines with tests |
| **2. Files and script** | the 28 test configs and 2 options fixtures; fixture boards moved (section 8 list); `check-fw.sh` rewritten (normal, `full`, `--out`, NAME); `check-tick-code.sh` argument; migration check (7); hash-equality test over every file; fixture self-containment test; AGENTS.md and development.md check text; run `check-fw.sh` and `full` once each, durations against the old script | `fw/test-configs/`, `scripts/`, `kiseki-fwbuild` tests, `kiseki-config` and `fw-support` test paths | about 28 small files + 150 lines of script and tests |
| **3. `--run`, `--options-file`, RA** | `Method::ProbeRsRun` in `kiseki-flash` sharing the pre-flight; `--run` in args and main; `--options-file`; relative `KISEKI_BUILD_OPTIONS` in `build_options`; `fw/rust-analyzer.toml`, golden options file, RA test; check the two OPEN points of section 9 on the RA in use; user guide 04/05; hwtest bean for `--run` | `kiseki-fwbuild`, `kiseki-flash`, `kiseki-board`, `fw/` | about 300 lines |
| **4. Remove the development path** | variables refused (5.1), `DEFAULT_BOARD`, default features, aliases and runners gone, `build.rs` messages, `build_command` removed, host messages; the whole doc sweep of section 14; open hwtest beans rewritten; bench.md and hardware-test-queue | both `build.rs`, `kiseki-board`, `kiseki-fwbuild`, `kiseki-machine`, `kiseki-device`, `fw/`, docs, `.beans/` | large in text (about 500 lines of docs), small in logic |

Slices 1-3 add capability with the development path still in place. Slice
4 is the one removal, after `--run` and the RA view exist. Slices 2 and 4
touch `fw/`, so they run the firmware checks (slice 4 with `full`: it
changes build options and board selection). Slice 2 touches
`fw/kiseki-fw-support` (a test path in `tables.rs`), so its gate runs Miri.

## Decisions that were needed (settled 2026-12-08: "As built")

1. **Clippy-only steps.** Three current steps run clippy on an option set
   without building it. Options: (a) every test config builds, so the three
   become build plus clippy; (b) a header child `build #false` for
   clippy-only files. Recommend (a): one file is one image (`--out` and the
   hash claim hold for every file), at a cost of about 1-2 minutes
   (unmeasured).
2. **Path base for `config=`.** (a) relative to the test config file, like
   `board=` (decided); (b) relative to the repository root, as the brief's
   example wrote it. Recommend (a): one path rule per file, the same as
   `include`.
3. **rust-analyzer's options.** (a) a checked-in golden options file plus a
   relative `KISEKI_BUILD_OPTIONS` resolved against `fw/`; (b) a file
   generated under `fw/target` by a command run before opening the editor;
   (c) absolute paths only, set in each user's editor settings. Recommend
   (a): it works on a fresh clone, and a test keeps it current.
4. **`--run` safety.** (a) the flash step's probe-rs pre-flight (board
   state, UID), then `probe-rs run`; (b) build then plain `probe-rs run`,
   as the old aliases did. Recommend (a): one safety implementation, and
   the bench's held-off-driver images still pass.
5. **Where a bare `cargo build` fails.** (a) the first statement of both
   `build.rs` (after the host build-dependencies compile; cold, tens of
   seconds); (b) a tiny dependency-free guard crate that both firmware
   crates depend on (fails within a second or two, even cold). Recommend
   (a): nothing new to maintain; the delay is only on a cold cache.
6. **`fw/.cargo/config.toml` leftovers.** (a) keep `[build] target`, the
   rustc wrapper and `[env] DEFMT_LOG` (images never use them as
   defaults); (b) drop `[build] target` and `[env]` too, and give
   `step-time-bench/run.sh` an explicit `--target`. Recommend (a): they
   are not hidden image defaults, and RA and the bench script use them.
7. **Fixture boards and `based-on`.** (a) fixtures are self-contained,
   enforced by a test; (b) add `configs/boards` as a second base search
   directory in `build.rs`, the tool and the config loader. Recommend (a):
   neither fixture uses a base today, and (b) can come when one needs it.
8. **Old bean commands.** (a) rewrite the 16 open beans that spell
   `KISEKI_*` commands and leave the completed ones as records; (b)
   rewrite all 40. Recommend (a): completed beans record what was run.

## As built

The open decisions above were settled as their recommendations
(coordinator, 2026-12-08): 1 (a) every test config builds, 2 (a) `config=`
relative to the test config file, 3 (a) a checked-in golden options file
and a relative `KISEKI_BUILD_OPTIONS`, 4 (a) `--run` reuses the flash
step's probe-rs pre-flight, 5 (a) a bare `cargo build` fails at the first
statement of both `build.rs`, 6 (a) `fw/.cargo/config.toml` keeps
`[build] target`, the rustc wrapper and `[env] DEFMT_LOG`, 7 (a) fixture
boards are self-contained, 8 (a) only open beans are rewritten.

### Slice 1: test config mode

* `kiseki-fwbuild::testcfg`: `detect` (a `.kdl` input, not a board file,
  that parses and holds a `test-build` node), `parse` (section 3.3's
  errors, each with file:line:column; did-you-mean on properties and
  children), `TestConfig::args` (the equivalent `Args`) and
  `TestConfig::same_as` (the `same as:` line), `plan` (flag refusals, the
  plan of the equivalent command, the `tick-code` family check). The
  dispatch is the first statement of `plan::plan`, so `--elf` and `--flash`
  go through it too.
* Deviation from 4.1: instead of turning `config_nodes` into an enum,
  `Args` has one more field, `test_layer: Option<(PathBuf, String)>` (the
  file's path and its text with the header blanked), which board mode
  takes as the first layer before any `--config-node`. Same effect, the
  existing `config_nodes` tests unchanged. A device child (`firmware`,
  `link`, ...) given twice in that layer is an error ("duplicate");
  top-level duplicates were already one.
* `same as:` writes each body node on one line (a multi-line node's lines
  joined with `; `, or a space after `{` and before `}`), single-quoted
  for the shell; paths inside the repository are written repo-relative.
* `--config-node` without `--board` is still refused by the argument
  parser (before a file is read), so a test config given `--config-node`
  gets that message, which now also says "a test config holds its nodes
  itself". Every other flag of 3.3 gets the test config message.
* `--set opt-level=V` adds `--config profile.<profile>.opt-level=V` to the
  cargo command (`2`, or `"s"`/`"z"`); any other value is refused before
  cargo runs.
* Tests: `testcfg` unit tests (header, every error row, blanking,
  `same as:` quoting) and `tests/testcfg.rs` (a board-mode and a
  printer-config test config each plan to the options, hash and cargo
  command of their `same as:` line; relative paths; refused flags; node
  errors at the test config's line; `tick-code` family; `opt-level`).

### Slice 2: files and script

* The 29 test configs of the section 7 table (13 normal, 16 full; 28 before
  the rebase onto ksk-iwoq) and the
  two refusal options files; the fixture boards moved to
  `fw/test-configs/boards/` (their `KISEKI_*` comments reworded).
* **Migration check** (`migration_each_test_config_reproduces_its_old_variable_set`
  in `kiseki-fwbuild/tests/testcfg.rs`, removed in slice 4 with the
  variables): for each file, the options the build script acts on, with
  every default the old variables left out filled in as `build.rs` fills
  it, equal those of the old step's variables. The **text** is not equal,
  and so the **build hash** of every STM32 image differs from the old
  variable image's (the two RP2040 images keep theirs), because board mode
  states what the variables left to the build script: `link` (the board's
  first link), `can-bitrate "1000000"` on CAN, and `neopixel "off"` when
  the device has no `neopixel`; and an `i2c-bus` given by pins is derived
  as the pins it resolves to (`@PB8,@PB9` where the variable said
  `EXP1.4,EXP1.5`). Found and fixed in the files: the old default on a
  board above 128 KiB was the board's LED chain (`neopixel` unset =
  `board`), which only the SKR's (a G0 chain with a timer) drives; so the
  five SKR files declare `neopixel "led" output="main:Neopixel1" { count 1;
  }` to keep the LED driver in the checked images. On the H7 boards the
  old default built no driver either but held the RGB pin low; the new
  images leave it alone (accepted).
* The build hash of each file equals that of its `same as:` command
  (`every_test_config_is_its_same_as_command`, all 29 files; also checks
  the names and that `--clippy` plans clippy). Fixture boards
  self-contained: `fixture_boards_are_self_contained`.
* `scripts/check-fw.sh [full] [--out DIR] [NAME...]` as section 6; the
  per-file `--print` runs as a timed step that keeps its output.
  `fw/check-tick-code.sh` takes the ELF as a required argument.
  `check-fw-config.sh` gained four test config lines (`test:`, `same as:`
  for both modes, a refused flag).
* Durations (warm cache, this machine): normal 2m 48s (steps of 10 s or
  more: the fw-support tests 16 s, `ebb36-adxl345` 15 s, `eddy-usb` 18 s,
  `manta-can-bridge` 15 s, `zero-main-drv-spi` 15 s); full 2m 20s with
  the normal images' dependencies warm (no step of 10 s or more). Each
  `--print` call takes under a second.

### Slice 3: `--run`, `--options-file`, rust-analyzer

* `--run`: deviation from 4.5's `Method::ProbeRsRun`: a `run` flag on
  `kiseki_flash::Request` instead of a fourth method. `plan` forces the
  probe-rs method for it (refusing another `--flash-method`, the other
  methods' flags and the STM32H750), the flow is the probe-rs flow
  unchanged up to the write, where `probe-rs run --chip C --probe P
  --non-interactive ELF` replaces download, reset and the come-back check
  (a private copy of an `--elf` image as for `--flash`). One safety
  implementation, as decided; the flash plan's `--print` says "run".
  `--run` takes the probe-rs flags (`--probe`, `--port`,
  `--force-release`, `--accept-unknown-state`, `--dead-board`, `--yes`)
  and `--elf`; with `--flash` or `--clippy` it is refused. Its exit status
  is 0 when `probe-rs run` exits 0, else the flash step's "failed" (1).
  Tests: `kiseki-flash` (the pre-flight order, no download or reset, the
  shared refusals, the refusals of `plan`), `kiseki-fwbuild` (flags).
  Not run on hardware: hwtest 352 (ksk-496y).
* Review round (findings 1 and 3), on top of the above:
  * **A board `--run` cannot reach on its link** (a CAN or UART link,
    which `--run` does not search; an image without a device id and no
    `--port`: every board-mode and test-config image) was refused at plan
    time, so the EBB36, the Sovol Zero toolhead and every bench image could
    not run under the probe as the old `run-*` runners did. Now `--port`
    finds a board-mode image's board (its state read as for `--flash`), and
    `--dead-board` takes the probe-only path (`Finding::ProbeOnly`): no
    lock, no Identify, state and identity unknown, the dead-board rules
    unchanged (a terminal question; without one `--accept-unknown-state`
    and `--probe` with `--yes`). Without either flag the plan refuses,
    naming them. Where the board can be reached nothing changed. `--flash`
    is unchanged (it needs the come-back check, so still an id or a port).
  * **The write is `--flash`'s**: `probe-rs download --verify` with its
    interrupt handling (the first Ctrl-C held until the write ends, then
    nothing more is done and the board is not reset; a second stops the
    write), then `probe-rs run --preverify` (reads the image back, no second
    write; it resets and streams the log from the boot). `probe-rs run`
    cannot be told not to write, and a cut-off write could not be told from
    a stop of the log, hence the split; the cost is one read-back.
  * **Ctrl-C during the log** is passed on to probe-rs's process group as
    SIGINT (probe-rs's own way out, the board left running); the run then
    ends with exit 0, "stopped (interrupt)". A second interrupt, or no end
    within the stop grace, stops the group (SIGTERM, then SIGKILL).
  * Tests: `run_without_an_id_or_on_can_takes_the_dead_board_route`,
    `run_shares_the_probe_preflight_then_runs_instead_of_download`
    (`kiseki-flash`), `run_and_options_file_flags` (`kiseki-fwbuild`, the
    repo's board-mode, test-config and CAN images), and on a pty with a
    fake probe-rs `run_ctrl_c_during_the_write_is_held_as_flash` and
    `run_ctrl_c_during_the_log_is_passed_on_and_ends_normally`. How the
    real probe-rs behaves on SIGINT is hwtest 352.
* `--options-file PATH` (relative to the caller): writes the options text,
  prints `options:`, `env:` and `cargo:` lines, builds nothing; refused
  with `--print`, `--clippy`, `--flash`, `--run`, `--out` and `--elf`.
* `KISEKI_BUILD_OPTIONS` may be relative: resolved against the parent of
  `CARGO_MANIFEST_DIR` (`fw/`); relative with no `CARGO_MANIFEST_DIR` is
  an error.
* The golden options file is `fw/rust-analyzer.options.kdl`, beside
  `fw/rust-analyzer.toml`, not under `fw/test-configs/` (where the
  check script's `*.kdl` loop would take it for a test config). The toml
  names `test-configs/skr-i2c-exp1-4.kdl`; `rust_analyzer_view_is_current`
  checks the options text, target, feature, `DEFMT_LOG` and the
  build-script command.
* The two OPEN points of section 9: `cargo check --workspace --features
  stm32g0b1re` in `fw/` **fails** (accepted by cargo, but the STM32 and
  RP2040 crates' dependencies unify into a conflicting `critical-section`
  feature set), and `--all-targets` fails on the no_std binaries' test
  target. So the toml also sets `cargo.allTargets = false`,
  `check.workspace = false` and a `cargo.buildScripts.overrideCommand`
  (`cargo check -p kiseki-fw-stm32 -p kiseki-fw-support --target ...
  --features stm32g0b1re`); that command was run by hand with the relative
  options path and passes. Whether an editor's rust-analyzer honours
  `rust-analyzer.toml` was not verified (no editor session here): the
  editor-settings fallback is in fw/README "Editor (rust-analyzer)", and a
  bean tracks the check.

### Slice 4: the development path removed

* `kiseki-board::build_options`: `from_env_with` first refuses every former
  option variable (`refused_vars`: the 30 option names and the 5 removed
  ones) that is set and non-empty, all at once, each with
  `OptionKey::config_spelling` (the `--config-node` the option is now; bench
  options: `--set name=...` or a test config's `set`). The table is
  `FORMER_FLAGS`, moved from `kiseki-fwbuild::args::REMOVED_FLAGS` (now a
  re-export); options without a former flag have their own text. Then no
  `KISEKI_BUILD_OPTIONS` (or an empty one) is the error of 5.1.
  `OptionsSource::Env` is `OptionsSource::Memory` (`BuildOptions::empty`).
  Rerun lines unchanged. `check_log` lost its command argument: a
  mismatch names the `DEFMT_LOG` value that fits and `cargo build-fw`.
* Both `build.rs`: `from_process_env()` is the first statement;
  `DEFAULT_BOARD` gone ("the options file has no `board`"); every message
  that named `KISEKI_X=v` names the option (`step-output "precise-interrupt"`, `--set
  steps-per-tick-limit=N`); target, chip feature and opt-level mismatches name
  `cargo build-fw`. The same rewording in `kiseki-fw-support` (`chip.rs`,
  `tables.rs`), the firmware's boot log strings and comments.
  `ChipFamily::build_command`, `BuildTarget::build_command` and
  `kiseki_fw_support::chip::Family::build_command` removed;
  `crate_default_feature` is `crate_base_feature`.
* **Deviation (5.2, "at once"):** with the `default` features gone, a bare
  `cargo build` failed first in `stm32-metapac`'s build script ("No stm32xx
  Cargo feature enabled"), not in ours, since the HAL compiles beside the
  build script's host dependencies. So `embassy-stm32` and `embassy-rp` are
  optional dependencies that the chip features switch on (`dep:`, which adds
  no cargo feature, so `extra_features` and every build hash stay as they
  were). A bare `cargo build` in `fw/` (and `cargo build -p kiseki-fw-rp`)
  now stops in our build script with the 5.1 message: 0.7 s on a warm cache,
  measured here.
* Cargo features: no `default` in either crate; `plan::assemble` always
  passes `--features <chip>[,extra]`. `fw/.cargo/config.toml`: `[build]
  target`, the rustc wrapper and `[env] DEFMT_LOG` only (Decision 6 (a)).
  `check-fw.sh` full's two refusal steps lose `--no-default-features`.
  `tests/pinned_hash.rs` passes unchanged: no build hash moved.
* `kiseki-fwbuild`: `check_env` refuses only the build variables
  (`is_build_var`: `KISEKI_BUILD_OPTIONS` and `refused_vars`), each option
  variable with its config spelling; `env_to_remove` removes the same set
  (other `KISEKI_*` reach cargo, which ignores them). USAGE's closing
  sentence reworded. The slice 2 migration test and its helper removed;
  in the review round its place as a standing guard was taken by
  `test_config_options_are_pinned`: every test config's options text
  (repository paths made relative), crate, target, profile, cargo features
  and build hash pinned in `crates/kiseki-fwbuild/tests/test-configs.pinned`,
  rewritten on purpose with `KISEKI_PIN_TEST_CONFIGS=write`. Also in the
  review round: `same as:` is rebuilt from the parsed nodes (no source
  comment or slashdashed part can reach it; strings quoted, children as
  `{ a; b }`), the removed options' refusals name config nodes instead of
  refused variables, a build script's file diagnostic is no longer printed
  as `error: ...: error:`, and `check-fw.sh NAME` takes only a file stem
  (or `full/<stem>`).
  `check-fw-config.sh`: `KISEKI_LINK=usb cargo build-fw ... --print`
  refused, `KISEKI_VCAN=x` accepted.
* Host messages: `kiseki-machine` (`devices.rs` "no firmware options",
  `machine.rs`, `peripherals.rs` watchdog texts), `kiseki-host` (heater
  refusal), `kiseki-config` (CAN bit rate help), `kiseki-device` (the
  RP2040 BOOTSEL hint: `cargo build-fw ... --flash`, or `--out` and copy
  the UF2).
* Text sweep of section 14 (slice 4 rows): fw/README (Build, Build options
  file, the build tool's history made past tense, every command line and
  option mention), dev guide 11 (alias table replaced by the family table,
  diagram, steps), development.md, user guide 04, the option docs,
  `hardware-test-queue.md`, `bench.md` and `implementer.md` (and their
  `.opencode` copies), `12-status.md` (the F1 USB row, a status row), and
  the open beans (decision 8 (a)). Kept as records: the history table in
  fw/README "The build tool", the as-built sections and handoffs, this
  proposal and `firmware-build-proposal.md`, completed beans and dated
  measurement notes in open beans.
