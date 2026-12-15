# Firmware build tool (PROPOSAL)

Status: accepted 2026-12-01 (epic ksk-2fxf, first slice ksk-r7vy). The user accepted all eight recommendations of the
question list at the end and decided the device id rule (section 4.3); they are DECIDED in `docs/decisions.md`. The
explicit id being the config's existing `link id=` was decided too (4.3, DECIDED 2026-12-01), and `previous-id=` (4.3). All five slices of section 8 are built ("Slice 2 as built", "Slice 3 as built", "Slice 4 as built"; slice 5 is the switch of the docs, the hardware-test queue and the agent definitions to the tool, below); only `--flash` (bean ksk-qec4) is parked.

## 1. What it is and is not

One host tool, run from the repository root, that builds the firmware
image for **one device of a printer config** (primary) or for **a board
with no printer config** (generic). It reads KDL, resolves every build
option, picks crate, target, chip feature and profile from the board's
`mcu`, and runs cargo inside `fw/`.

| is | is not |
|---|---|
| a thin driver: resolve options, run `cargo build` in `fw/`, report the ELF (and UF2 for RP2040) | a replacement for `build.rs` checks (they stay the last word on pins, timers, budgets) |
| the documented way to build an image for a printer | the only way: `cd fw && cargo build --release` keeps working for development |
| one crate, one binary | a plugin system, a flasher, a firmware updater over the daemon |

User decisions (2026-12-01): options come from KDL, not env vars; the tool
derives family, target, feature, profile and crate from `mcu`; it is a
cargo command of the root workspace that invokes cargo in `fw/`; the
printer config is the primary source; a generic-board mode exists.

## 2. Inventory: today's options and where they go

Destination codes: **(a)** already a board-file fact, **(b)** printer
config device, **(c)** tool flag for generic builds, **(d)** bench/test
only, **(e)** derived by the tool.

### 2.1 `KISEKI_*` variables

| variable | crates | does | default | goes to |
|---|---|---|---|---|
| `KISEKI_BOARD` | stm32, rp | board id or path | stm32: none (fails); rp: `btt-eddy-usb` | (b) `device board=` (exists); (c) positional board path |
| `KISEKI_LINK` | stm32 | which board `link` is built | first link in the board file | (b) `device { link "<name>" }` (exists); (c) `--link` |
| `KISEKI_BOOTLOADER` | stm32 | `none` or `<kind>@<offset>` | board file's | (a) default; (b) `device { bootloader }` (exists); (c) `--bootloader` |
| `KISEKI_FLASH_KIB` | stm32 | flash size override | board file's | (a) default; (b) `device { flash-kib }` (exists); (c) `--flash-kib` |
| `KISEKI_DEVICE_ID` | stm32, rp | fixed device id | from MCU UID | (b) `link ... id=` (exists; baked into the image when set, 4.3; unset: derived from the chip UID); (c) `--device-id` |
| `KISEKI_CAN_BITRATE` | stm32 | CAN bit rate | 1000000 | (b) `link "can" bitrate=` (exists); (c) `--can-bitrate` |
| ~~`KISEKI_EDDY_PROBE`~~ | replaced by `KISEKI_I2C_BUS` (ksk-kery, user decision 2026-12-08) | the I2C bus: `off`, bus name, `<scl>,<sda>`; no default bus | (b) the config's `i2c-bus` declaration on the device, never the probe node; refused if set | - |
| ~~`KISEKI_EDDY_PROBE_KHZ`~~ | removed (ksk-i5di, user decision 2026-12-02) | probe bus clock | now set at run time from the config's `i2c-bus { speed-khz }`; refused if set | - |
| ~~`KISEKI_EDDY_PROBE_PULLUPS`~~ | removed (ksk-i5di) | internal/external pull-ups | now at run time from `i2c-bus { internal-pull-ups }`; refused if set | - |
| `KISEKI_WATCHDOG` | stm32, rp | IWDG on/off | on (every bootloader since 2026-12-03; off with Katapult before) | (b) new `firmware { watchdog }`; (c) `--watchdog` |
| `KISEKI_HEAT_WITHOUT_WATCHDOG` | stm32 | let an image without watchdog heat | 0 | (b) `device { heat-without-watchdog }` (exists; today the config must repeat the env var: one source after) |
| `KISEKI_TICK_IN_RAM` | stm32 | motion tick code in RAM | board `tick-in-ram`, else G0 on, H7 off | (a) default; (b) new `firmware { tick-in-ram }`; (c) `--tick-in-ram` |
| `KISEKI_STEP_OUTPUT` | stm32 | `burst`/`precise-interrupt` (EXPERIMENTAL) | burst | (b) new `firmware { step-output }`; (c) `--step-output` |
| `KISEKI_STATUS_PIN` | stm32 | status LED pin | board's first `led` | (b) new `firmware { status-pin }`; (c) `--status-pin` |
| `KISEKI_SPARE_PINS` | stm32 | header pins as host toggle pins | none | (b) new `firmware { spare-pins }`; (c) `--spare-pins` |
| `KISEKI_UNUSED_MOTORS` | stm32 | steppers kept inert | none | (b) new `firmware { unused-motors }`; (c) `--unused-motors` |
| `KISEKI_FAN_PWM` (now `KISEKI_HARDWARE_PWM` `on`/`off`, 2026-12-04) | stm32 | `board`/`software` fan PWM | board | (b) new `firmware { fan-pwm }` (now `hardware-pwm #true\|#false`); (c) `--fan-pwm` |
| `KISEKI_NEOPIXEL` | stm32 | `board`/`off` LED chain driver | board; off at <= 128 KiB | (b) derived: on iff the config has a `neopixel` on this device (Decision 5); (c) `--neopixel` |
| `KISEKI_TEST_PWM_OUTPUTS` | stm32 | bench: free pins as fans | none | (d) |
| `KISEKI_TEST_NEOPIXEL` | stm32 | bench: LED data on a free pin | none | (d) |
| `KISEKI_BOOT_MARKER` | stm32 | bench: pin toggled at boot stages | none | (d) |
| `KISEKI_STEP_MIRROR` | stm32 | bench: analyser mirror pins | none | (d) |
| `KISEKI_STEPS_PER_TICK_LIMIT` | stm32 | bench: advertised steps/tick | cost model | (d) |
| `KISEKI_ALLOW_PLACEHOLDER` | rp | build a board file with placeholders | 0 | (d) |
| `KISEKI_OPT_LEVEL` | stm32 (rp reads `OPT_LEVEL`) | expected opt level for an experiment | profile's | (d) |
| `KISEKI_SIZE_BUDGET_PCT` | stm32 | size budget override | 85 % (exceptions in `build.rs`) | (d); default stays (e) in `build.rs` |

26 variables; 18 have a printer-config home, 8 are bench/test only (`OptionKey::is_bench`).

### 2.2 Cargo features, aliases, profiles

| item | today | goes to |
|---|---|---|
| chip features `stm32g0b1re` (default), `stm32g0b1rc`, `stm32g0b1cb`, `stm32h723ze`; rp `rp2040` | picked by hand or alias; `build.rs` checks against `mcu` | (e) from `mcu` (table, section 5.3) |
| target `thumbv6m-none-eabi` (fw default) / `thumbv7em-none-eabihf` | alias `build-h7` | (e) |
| profile `release` / `release-small` (flash-kib <= 128) | alias `build-small`; `build.rs` refuses the wrong one | (e) |
| crate `kiseki-fw-stm32` / `kiseki-fw-rp` | alias `build-rp` (`-p`) | (e) |
| aliases `build-small`, `build-h7`, `build-rp`, `clippy-*`, `run-*` | `fw/.cargo/config.toml` | kept for direct `fw/` development |
| `bench-stream`, `bench-lean`, `bench-precise-interrupt`, `tick-profile` | features | (d) `--features` pass-through |
| `panic-test`, `watchdog-test`, `slow-tick-test`, `refused-tick-test`, `boot-*-test`, `log-flood-test`, rp `boot-ramtext-test` | features | (d) `--features` pass-through |
| size budget (85 %, rp 512 KiB) | `build.rs` constants | stays in `build.rs` (the link fails); the tool only reports size |
| `rustc-remap.sh` wrapper, runners | `fw/.cargo/config.toml` | unchanged; the tool runs cargo with `fw/` as cwd so they apply |

## 3. Directives in the printer config

Existing facts are reused; one new child node `firmware` on `device`
carries the rest. Every property is optional; strict KDL through
`kiseki-kdl` (unknown property: error with did-you-mean; each child once).

```kdl
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="jv4d97r6md1r"          // exists: link choice; the id is baked into the image (4.3), no id: from the chip UID
    bootloader "katapult" offset=0x2000   // exists (as today's syntax)
    flash-kib 256                         // exists
    heat-without-watchdog #false          // exists
    firmware {                            // NEW, all children optional
        watchdog #true                    // default: on (user decision 2026-12-03; was a board/bootloader rule)
        tick-in-ram #true                 // default: board file, then family
        step-output "burst"               // "burst" | "precise-interrupt" (EXPERIMENTAL, G0 only)
        status-pin "PB9"                  // MCU pin or header pin
        spare-pins "IO.1" "EXP1.3"        // host toggle pins 0, 1, ...
        unused-motors "MOTOR7"
        hardware-pwm #true                // #true (default) | #false (all PWM outputs software); was fan-pwm "board"|"software"
    }
}

eddy-probe "eddy" scl="main:EXP1.8" sda="main:EXP1.6" {  // exists
    i2c-khz 100
    i2c-internal-pull-ups #true
}
```

Derived without a directive:

| fact | from |
|---|---|
| eddy probe bus on device D | an `eddy-probe` whose `scl`/`sda` name D (pins, khz, pull-ups) ; none: bus off. This **differs from today's STM32 default** (board's first `i2c-bus` is built in): see Decision 5 |
| neopixel driver | a `neopixel` node on this device: on; none: off (Decision 5) |
| CAN bit rate | `link "can" bitrate=` |
| link | the `link` child's name |

**A device with nothing special** (`device "main" board="..." { link "usb" }`)
builds exactly today's default image for that board and link, except the
two derived "off" cases in Decision 5.

`firmware` is the name because these are image properties no other part
of the config reads (eddy-specific facts stay in `eddy-probe`). The config
loader validates pins against the board file as it does today; the host
ignores `firmware` at run time except for the consistency hash (section 6).

## 4. The tool

### 4.1 Name, crate, invocation

| item | proposal |
|---|---|
| crate | `crates/kiseki-fwbuild` (root workspace, binary `ks-fw`) |
| command | `cargo build-fw` (Decision 1) |
| how cargo finds it | root `.cargo/config.toml` (new file): `[alias] build-fw = "run -q --release -p kiseki-fwbuild --"` |

Alias vs `cargo-build-fw` binary on `PATH`:

| | alias to `run -p` | `cargo-<name>` binary |
|---|---|---|
| install step | none; works in any checkout | `cargo install --path` and re-install after every change |
| version skew | none: always this checkout's tool | stale binary vs newer board/config format |
| works outside the repo | no (fine: it needs `fw/`) | yes |
| cost | first run compiles the tool (small, `kiseki-config` already built by tests) | none at run time |

Recommend the alias. Root `.cargo/config.toml` must not set `build.target`
or a rustc wrapper (it would affect the host workspace); only `[alias]`.

### 4.2 Grammar

> Superseded (ksk-zb42, 2026-12-02): the generic firmware-option flags of board mode are removed; board mode builds a config made in memory with `--config-node` layers (`docs/board-mode-config-proposal.md`). This section is history.

> Superseded for board mode by `docs/board-mode-config-proposal.md` (ksk-g6xe, PROPOSAL): `--board` builds an in-memory printer config with `--config-node`; the generic flags below go.

```text
cargo build-fw <printer.kdl> --device <name> [common]
cargo build-fw <board.board.kdl | board-id> --board [generic] [common]

generic:  --link <name>  --bootloader none|<kind>@<off>  --flash-kib N
          --device-id ID  --can-bitrate N
          --eddy-probe off|<bus>|<scl>,<sda>  --eddy-probe-khz 100|400
          --eddy-probe-pullups internal|external
          --watchdog on|off  --heat-without-watchdog
          --tick-in-ram on|off  --step-output burst|precise-interrupt
          --status-pin P  --spare-pins P,..  --unused-motors M,..
          --fan-pwm board|software  --neopixel board|off
common:   --features F,..           (test/bench cargo features, passed through)
          --set key=value           (bench/test options, repeatable: test-pwm-outputs,
                                     test-neopixel, boot-marker, step-mirror,
                                     steps-per-tick-limit, allow-placeholder, opt-level,
                                     size-budget-pct)
          --out DIR                 (copy ELF/UF2 there; default fw/target/...)
          --clippy                  (run clippy instead of build, same options)
          --print                   (resolve and print options + cargo command; build nothing)
```

Rules: `--device` is required when the config has more than one device;
generic flags are refused in config mode (the config is the one source;
override by editing it or an `include`/`replace` layer). With `--board`,
generic defaults are the board file's and today's build defaults. A
`KISEKI_*` variable set in the caller's environment is an error in tool
mode (names it; avoids a silent second source), see Decision 4.

### 4.3 Device id

User decision (2026-12-01): "the config should be able to set an explicit
link ID, or it should auto-generate one from the chip ID (default)".

What an image does today: with `KISEKI_DEVICE_ID` unset it derives its id
from the chip's unique ID (`kiseki_proto::identity::derive_device_id`: a
hash of the MCU UID as 12 base-32 characters; the USB serial number and
the `identify` id), and logs "device id ... (from the UID)". With it set
(1 to 20 characters of a-z, 0-9 and `-`) the image reports that id.
On the host side the config's `link ... id="..."` is how a device is
found (USB serial, CAN discovery) and, for a link given by path, what the
identified device must report (`IdMismatch`); the docs write the
UID-derived id of the board in use there.

Rule:

* **Default**: the config sets no id: the tool bakes nothing, the image
  derives its id from the chip UID. The tool cannot know that id before
  the device is read (`ks` shows it), as today.
* **Explicit** (DECIDED 2026-12-01, "reuse link id=, that's fine and makes sense"): the config's existing `link id="..."` of
  the device's link is the explicit id. The tool bakes it into the image
  (options file `device-id`, today `KISEKI_DEVICE_ID`). One key means "the
  id this device has" for both the image and the host. No new key. Not
  baked for a `sim` link; an id outside the allowed form is a tool error.
  In generic mode `--device-id`.

* **`previous-id`** (DECIDED 2026-12-01): an optional `previous-id="..."` on
  the link: the id the board had before a rename. Never part of an image; the
  host never connects to or uses a device found under it ("if you changed the id,
  you've technically changed the firmware"). The host reports an error when the device
  is not found under `id` but one under `previous-id` is present: this board has old
  firmware, rebuild and flash it for this device. A later flash step (bean
  ksk-qec4, not built) finds the board by id and then by `previous-id`.

Consequence to state: rebuilding and flashing a board whose config `id=`
differs from its current id renames it (USB serial and CAN identity
change); an `id=` that equals the board's current id changes nothing. The
earlier idea of a `device-id-from-config` switch is dropped.

* **Chip suffix** (user decision 2026-12-05, bean ksk-mxnz; as built):
  `link ... id="<prefix>-xxxx" id-suffix="chip"`. The tool derives
  `device-id "<prefix>"` and `device-id-suffix "chip"` (variable
  `KISEKI_DEVICE_ID_SUFFIX`, the only value `chip`), never the suffix itself;
  neither option is in the build hash (`OptionKey::in_build_hash`), so every
  chip-suffixed device with one prefix, board and other options resolves to
  the same options file, image and build hash. Both build scripts check the
  pair with `kiseki_board::build_options::device_id_spec` (suffix needs the
  id, prefix at most 15 characters) and emit `DEVICE_ID_CHIP_SUFFIX`; the
  image forms its id with `kiseki_proto::identity::chip_suffixed_id`:
  prefix, `-`, the first four hex digits of the Katapult CAN UUID
  (`uid_hash` bytes 0 and 1, low first), or `-none` without a usable chip
  unique ID (`uid_hash` 0, or the id all 0x00 or all 0xFF bytes:
  `uid_hash_is_informative`; refused by any config, visible in the device
  list, never a fake `-0000`). The flash step (`Target::chip_suffix`) refuses
  a board whose chip gives another suffix before anything is touched (its
  `uid_hash` after the state read, the UID read through the debug probe when
  the state is unknown, or the first four hex digits of `--katapult-uuid` at
  the plan); a board already in Katapult over USB (`--port`) is checked only
  at the come-back, which names a board of the kind that appears on its USB
  path under another suffix as the wrong board flashed. `--print` adds a
  `device id` line saying so. The
  simulator does the same (`SimConfig::chip_suffix`; the simulated printer
  picks a simulated chip UID with the configured suffix). Docs:
  `docs/config.md` "Chip-suffixed ids", user guide "Flashing".

### 4.4 `mcu` table

One table maps chip to everything cargo needs. It moves from
`fw/kiseki-fw-support/src/chip.rs` (`Family`) into **`crates/kiseki-board`**
(new module `build_target`), which both the tool and every `build.rs`
already depend on; fw-support re-exports or keeps only the per-family
code-generation bits (RAM, ADC channels, reserved timers).

| `mcu` prefix | family | crate | target | chip feature | profile |
|---|---|---|---|---|---|
| `STM32G0B1RE` | g0 | kiseki-fw-stm32 | thumbv6m-none-eabi | `stm32g0b1re` | `release` (`release-small` if resolved flash-kib <= 128) |
| `STM32G0B1RC` | g0 | kiseki-fw-stm32 | thumbv6m-none-eabi | `stm32g0b1rc` | as above |
| `STM32G0B1CB` | g0 | kiseki-fw-stm32 | thumbv6m-none-eabi | `stm32g0b1cb` | `release-small` |
| `STM32H723ZE` | h7 | kiseki-fw-stm32 | thumbv7em-none-eabihf | `stm32h723ze` | `release` |
| `RP2040` | rp2040 | kiseki-fw-rp | thumbv6m-none-eabi | `rp2040` | `release` |

The tool passes `--no-default-features --features <chip>[,extra]`. (Slice 2 changed
this: the tool passes no chip feature for the crate's default one. See
"Slice 2 as built": the EBB36 builds `stm32g0b1re` as `cargo build-small`
does, because `stm32g0b1cb` changes 1865 bytes of the code and the default
features off change the ELF's debug sections.) `build.rs` keeps its checks
but reads the same table, so the two cannot disagree; its error message
names `cargo build-fw` first and the `fw/` alias second.

### 4.5 Outputs

| | |
|---|---|
| ELF | `fw/target/<target>/<profile>/<crate>` (cargo's path, printed) |
| copy | `--out DIR`: `<printer>-<device>.elf` or `<board>-<link>.elf` |
| UF2 | RP2040: always written next to the ELF by `kiseki-uf2` as a library call (that crate gains a `lib.rs`; no subprocess) |
| summary | crate, target, feature, profile, resolved options, image size vs budget, build hash (section 6) |
| flash | out of scope here: `cargo build-fw --flash` (guide: `docs/user/05-flashing.md`); `--print` gives the `probe-rs`/Katapult command line text |

Process: the tool runs `cargo` (from `$CARGO`) with cwd `fw/`, so
`fw/.cargo/config.toml` (rustc wrapper, target default, runner) applies.
It removes from the child environment the variables the outer
`cargo run` sets for itself (`CARGO_MANIFEST_DIR`, `CARGO_PKG_*`,
`CARGO_PRIMARY_PACKAGE`, `CARGO_BIN_NAME`, `CARGO_CRATE_NAME`) and every
`KISEKI_*` other than the one it sets. `CARGO_TARGET_DIR` is passed through
if the user set it.

## 5. The seam between tool and `build.rs`

| | (1) tool sets today's env vars | (2) one resolved-options file, path in `KISEKI_BUILD_OPTIONS` | (3) `build.rs` parses the printer config |
|---|---|---|---|
| rebuild correctness | good (`rerun-if-env-changed` exists) | good: `rerun-if-env-changed=KISEKI_BUILD_OPTIONS` + `rerun-if-changed=<file>`; tool rewrites only when content changes | must track the config, its includes, board files, calibration-free subset: fragile |
| direct `fw/` dev builds | unchanged | unchanged (env vars stay as overrides when the variable is unset) | needs a config for every dev build, or both paths |
| one place for parsing | no: 26 string parsers stay in two `build.rs` | yes: one typed struct in `kiseki-board`, written and read by the same code | yes, but heavy |
| what the build saw | only in cargo's env, not inspectable | a file next to the ELF (`fw/target/.../build-options.kdl`), attachable to a bug report | the config |
| reproducibility, board hash | same as today | same; file contents are canonical (sorted, no paths), so the image does not depend on the file's location; `rustc-remap.sh` untouched | config path and unrelated config edits retrigger builds |
| build-script deps | `kiseki-board` | `kiseki-board` only | `kiseki-config` + `kiseki-thermal` in every firmware build script |
| bench options | env | same file (`--set`) | env |

**Recommend (2).** The file is KDL, written by `kiseki-board`'s new
`BuildOptions` (typed: link, bootloader, flash-kib, device-id, can-bitrate,
eddy-probe pins/khz/pull-ups, watchdog, heat-without-watchdog, tick-in-ram,
step-output, status-pin, spare-pins, unused-motors, hardware-pwm, neopixel, and
the bench keys). `build.rs` resolution order: options file if
`KISEKI_BUILD_OPTIONS` is set, else the individual `KISEKI_*` variables
(mapped into the same struct by one function in `kiseki-board`); setting
both is a build error. So every check in `build.rs` runs against one
struct, whichever way the build started.

## 6. Consistency: what the image says it was built for

Today (`crates/kiseki-machine/src/machine.rs`, bring-up): the host compares
`device_id` (if `id=` given), `board_hash` (board file hash + link name,
+ test PWM outputs/test chain/steps-per-tick limit in bench images; `kiseki-board`
`build_hash`), the link kind, and for an eddy probe the `bus_mode`
(khz, pull-ups) reported on the wire. `heat-without-watchdog` is checked
against the image's flag.

Proposal: fold the canonical text of the resolved **firmware-shaping**
options (everything in `BuildOptions` except bench keys, which keep their
own existing hash terms) into `build_hash`. The host computes the same
value from the config through the same `kiseki-board` function and
refuses a mismatch with `BoardMismatch`, whose message gains "rebuild with
`cargo build-fw <config> --device <d>`". No new wire field, no
`SCHEMA_HASH` change (the field's meaning widens; the value is opaque),
no `PROTOCOL_VERSION` bump. The `bus_mode` check stays (it is a live
fact). Cost: an image built by hand with env vars must match the config
exactly or it is refused: that is the point, but it is user-visible
(Decision 6).

## 7. Testing

Host only, no hardware: unit tests in `kiseki-board` (options round trip,
env-to-struct mapping equal to today's parsing, `mcu` table), in
`kiseki-config` (`firmware` node diagnostics), and in `kiseki-fwbuild`
(`--print` golden output for every `configs/printers/*.kdl` device and every
board, no cargo run). One end-to-end check: `cargo build-fw` for each image
in the AGENTS.md block produces a byte-identical ELF to the env-var build
(slice 2; with `rustc-remap.sh` the images are reproducible).

## 8. Migration (slices)

| slice | content | crates | checks | size |
|---|---|---|---|---|
| 1 | **BUILT** (ksk-r7vy, 2026-12-01): `mcu` table into `kiseki-board`; `BuildOptions` struct + KDL file + env mapping; both `build.rs` read through it (`KISEKI_BUILD_OPTIONS` honoured); no behaviour change | kiseki-board, fw-support, fw-stm32/rp `build.rs` | full fw block; ELFs byte-identical to `main` | ~600 lines |
| 2 | **BUILT** (ksk-tzuv, 2026-12-01): `kiseki-fwbuild` generic mode (`--board`), root `.cargo/config.toml` alias, UF2 via `kiseki-uf2` lib, `--print`, `--features`, `--set` | kiseki-fwbuild, kiseki-uf2 | root tests + clippy; each fw block image via the tool, byte-compared | ~700 |
| 3 | **BUILT** (ksk-i0s8, 2026-12-01): printer-config mode: `firmware` node, derivations (eddy, neopixel, bit rate), refusal of generic flags, `previous-id` | kiseki-config, kiseki-fwbuild, kiseki-machine | config tests, `--print` for every printer device, images byte-identical to the direct builds | ~500 |
| 4 | **BUILT** (ksk-9973, 2026-12-01): consistency hash (section 6) in `build_hash`, host message | kiseki-board, kiseki-machine | machine tests; sim bring-up unchanged | ~150 |
| 5 | **BUILT** (ksk-gxbe, 2026-12-01): docs and check block switch to `cargo build-fw`; env vars kept as dev overrides (Decision 4) | AGENTS.md, fw/README.md, docs/user/02, docs/hardware-test-queue.md, docs/dev, `.claude/agents/*.md` | docs build | docs |

Places that name the variables and change in slice 5: the AGENTS.md check
block and status text, `fw/README.md` (options table, Size), 
`docs/user/04-building-firmware.md` (option tables, examples),
`docs/user/03-*` flashing examples, `docs/hardware-test-queue.md` (every
build command), `docs/dev/` build-system chapter, `docs/eddy-probe.md` and
`docs/rp2040.md` "Firmware", `.claude/agents/bench.md` and
`implementer.md`, `build.rs` error messages.

The check block itself may keep direct `fw/` builds (it tests the dev
path) and add one `cargo build-fw --print` per printer; Decision 7.

### Slice 1 as built

* `crates/kiseki-board/src/build_target.rs`: `ChipFamily` (family by chip
  prefix, crate, target, build command), `BUILD_TARGETS` (one row per exact
  part: chip feature, profile rule), `chip_features`, `feature_fits`.
  `kiseki-fw-support::chip::Family` keeps the per-family code-generation
  data and reads name, target and build command from it.
* `crates/kiseki-board/src/build_options.rs`: `OptionKey` (26 options, 8
  bench-only), `BuildOptions` (`from_process_env`, `from_env_with` for
  tests, `parse`, `render`, `get`/`raw`, `rerun_lines`). Values stay the
  variables' strings and each `build.rs` parses and checks them where it
  uses them (the smaller option: no typed fields yet). The file is read
  with `kiseki-kdl`'s strict machinery; messages and checks of `build.rs`
  are unchanged.
* both `build.rs` files: every `KISEKI_*` read, the `rerun-if-env-changed`
  lines and the chip feature list now go through these.
* Checked: images byte-identical to `main` for the default SKR, SKR with
  the probe bus on EXP1.8/EXP1.6 (100 kHz, internal pull-ups), EBB36 CAN,
  Octopus H723 and the RP2040 (built at one checkout path and one
  target directory: see the `impl` row in `docs/decisions.md` on the target
  directory path). The slice 1 handoff measured an options-file build equal
  to the variable build for the SKR with the probe and the EBB36 only; slice 2
  measured it for nine images (table in `fw/README.md` "The build tool"),
  also at one checkout path and an in-tree target directory.

### Slice 2 as built

> Superseded (ksk-zb42, 2026-12-02): the generic firmware-option flags of board mode are removed; board mode builds a config made in memory with `--config-node` layers (`docs/board-mode-config-proposal.md`). This section is history.

> The generic flags described here are to be replaced by `--config-node` (`docs/board-mode-config-proposal.md`).

* `crates/kiseki-fwbuild` (root workspace; `args.rs` parse, `plan.rs` a pure
  resolution to the options text, cargo command, environment and paths,
  `run.rs` writes the file and runs cargo), root `.cargo/config.toml` with
  only `[alias]` lines `build-fw` and `build-firmware` (`run -q -p
  ks-fw --`, debug build of the tool; no `--release`). Works from
  the top directory and from any subdirectory of the root workspace
  (relative paths are the caller's); from `fw/` cargo looks for the tool in the
  `fw/` workspace and says the package is not found.
* Grammar as in 4.2 for generic mode: `<board file | board id> --board`,
  the generic flags, `--features`, `--set`, `--out`, `--clippy`, `--print`.
  Printer-config mode (`--device`) gives "not built yet". Choices where the
  proposal was silent (PROPOSED in `docs/decisions.md`): a board id is the file
  `configs/boards/<id>.board.kdl` (a value with `/` or `.kdl` is a path,
  relative to the caller's directory); `--link` matches the board's link
  names ignoring case; `--set` takes the bench options only (a firmware
  option has its flag; one source per option), each option once; flags are
  validated only as far as the tool needs (word lists, positive numbers),
  `build.rs` stays the last word; `--out` names copies `<board>-<link>.elf`/`.uf2`;
  the UF2 is `<elf>.uf2` next to the ELF (`kiseki-uf2` gained a library
  function `rp2040_uf2`, the binary uses it too); `--print` also lists the
  output paths; image size and the build hash (slice 4) are not printed.
* The both-set rule: the tool refuses when any non-empty `KISEKI_*` variable
  (the table's variables and `KISEKI_BUILD_OPTIONS`, and any other name with
  the prefix) is in its own environment, naming them (the proposal's 4.2
  rule); the child's environment also has every `KISEKI_*` and the
  outer `cargo run`'s `CARGO_MANIFEST_DIR`, `CARGO_PKG_*`, `CARGO_BIN_NAME`,
  `CARGO_CRATE_NAME`, `CARGO_PRIMARY_PACKAGE` removed, and `CARGO_TARGET_DIR`
  passed (made absolute against the caller's directory).
* Options file: `<cargo target dir>/kiseki-build/options-<FNV-1a of the text,
  16 hex>.kdl`, written only when the content differs. Same options give
  the same text and path; the board is named by its id when it is a file of
  `configs/boards` (so the text is the same in every checkout), else by absolute path.
  The path never reaches the image (measured: images from the file equal
  images from the variables).
* Chip feature: the crate's default chip feature (`stm32g0b1re`, `rp2040`) is
  built with the default features, as every plain command of `fw/README.md`;
  `BuildTarget::build_feature` gives that feature for every part it fits
  (the EBB36's `STM32G0B1CB` too), else the row's feature with
  `--no-default-features` (H723). This differs from 4.4 as first written,
  for two measured reasons: `--no-default-features --features stm32g0b1re`
  changes the crate symbol hash (so the ELF's debug sections, not the flash
  content), and `stm32g0b1cb` changes 1865 bytes of the flash image (one die,
  different chip metadata). An exact-part build stays a by-hand command.
* Slice 1 review fixes: `kiseki-board` test pinning the table against the `fw/`
  aliases and the crates' features (the aliases stay for development; the
  `chip.rs` checklist names the alias step again); a test that every
  `KISEKI_*` name in the firmware build scripts and sources is in
  `OptionKey`; bare integers in an options file only for the numeric options.
* Tests: 10 in `crates/kiseki-fwbuild/tests/tool.rs` (grammar, errors,
  resolution of every check-block image, canonical options file independent of
  flag order and caller directory, target directory, board/mcu/link
  diagnostics, simulated boards refused, environment rules), 3 more in
  `kiseki-board`; no firmware build in `cargo test`.
* Fix round (review of slice 2): build-shaping environment variables removed
  from the child cargo (note printed); target directory from `cargo metadata`;
  empty and flag-like flag values rejected; chip features in `--features`
  rejected; running from `fw/` cannot reach the tool (documented); stale
  options files in `<target>/kiseki-build/` are NOT deleted (another running
  build may use one; they are tiny, `cargo clean` removes them); two
  concurrent builds of the same crate and profile must not run (documented, no
  lock file). `--print` says the options file is not written by it.
* Measured: nine images byte-identical to the direct commands (table in
  `fw/README.md`); an unchanged repeat is not rebuilt.

### Slice 3 as built

* Grammar: `cargo build-fw <printer.kdl> [--device <name>] [--set k=v] [--features f,..]
  [--out DIR] [--clippy] [--print]`; the generic flags are refused here with the config
  node that carries the option; `<board> --board ...` unchanged. A board id or board file
  without `--board` says to add it. `--device` may be left out when the config has exactly
  one device (user decision 2026-12-01). Since K-761 (user decision 2026-12-14) `build`,
  `plan` and `clippy` without `--device` cover every device of the config (one included):
  `build` saves each image as a release package saves it (`<board>-<device>-<build
  hash>.elf` and its `.key`) in `--out DIR`, else in the package's `builds/<release>/`, and
  in a checkout without `--out` it is refused. Since K-735 `flash` without `--device` builds
  every device the same way, then pre-checks every device (`kiseki_flash::precheck`: the
  flow up to its confirmation), then flashes each, CAN devices first, stopping at the first
  failure (`kiseki_flash::flash_every`; an interrupt counted during a pre-check fails it,
  and one counted before any write stops the run there); the flags for one board
  (`plan::one_board_flags`, `kiseki_flash::ONE_BOARD_FLAGS`) are refused without `--device`,
  and a pre-check help naming one says it needs `--device NAME`; `debug-run` and
  `options-file` still take one device. `docs/user/04-building-firmware.md` and `docs/user/05-flashing.md` have the details.
* `kiseki-config`: `device { firmware { watchdog tick-in-ram step-output status-pin
  spare-pins unused-motors hardware-pwm } }` (`FirmwareConfig`, each value with the origin of its
  node; strict, each once, did-you-mean; words, booleans and non-empty name lists checked on
  load); `link previous-id=`; `LinkConfig::{previous_id, origin}`; `PrinterConfig::load_firmware`
  returning a `FirmwareView` (devices, the eddy probe's bus with its `i2c-khz` and pull-ups,
  the `neopixel` nodes). The view skips every other top-level node unread: the first-run
  config `ender3-eddy-hwtest.kdl` (at the time PLACEHOLDERs outside the devices, filled 2026-12-02; its `eddy-probe` node is read
  for the bus, clock and pull-ups only) builds, and its full load then refused (PROPOSED:
  the tool needs the firmware part, the daemon and CLI the whole config). The view shares the
  device, eddy bus and neopixel resolution with the full load (`build_devices`,
  `eddy_probe::resolve_bus`, `neopixel::resolve`); it skips pin claims (two users of one
  pin) and every check of nodes it does not read.
* `kiseki-fwbuild`: `printer.rs`: `derive` (a pure function from the loaded view and a
  device index to `(option, value, source)` rows), `check_stm32` (the board-dependent checks of the
  `firmware` node, by calling `kiseki-fw-support::tables` functions: `status_pin`,
  `resources`, `park_motors`, `eddy_probe_bus`, `eddy_probe_bus_mode`; plus the G0-only rules for
  tick-in-ram and timed output), `plan_printer`. `plan.rs` split into `plan_board`,
  `assemble` (shared tail) and `target_of`. The derivation, per option:

  | option | from |
  |---|---|
  | board | `device board=` (id when it is a file of `configs/boards`) |
  | link | the device's `link` name, always |
  | bootloader, flash-kib | the device's children, when written |
  | device-id | `link id=`, unless the link is `sim` (none: nothing) |
  | can-bitrate | the CAN link's `bitrate=` (default 1000000), always for CAN |
  | eddy-probe | STM32G0: the probe's bus (board bus name, or `scl,sda` as written) when the probe is on this device, else `off`; H7: refused when a probe is on it, else unset; RP2040: the board's first `i2c-bus` only |
  | eddy-probe-khz, -pullups | the probe's `i2c-khz` and `i2c-internal-pull-ups`, explicit whenever a probe is on the device |
  | neopixel (STM32) | `board` when a `neopixel` is on this device, else `off` |
  | heat-without-watchdog (STM32) | `1` when the device says `#true` |
  | watchdog, tick-in-ram, step-output, status-pin, spare-pins, unused-motors, hardware-pwm | the `firmware` node (RP2040: `watchdog` only) |

  `previous-id` is not an option. Refusals: a device on a `simulated` board, a `sim` link, an
  unknown device (did-you-mean), no `--device` with several devices, a config that does not load
  (file:line). A malformed `id=` is an error of the config load (file:line).
* The previous-id error (the host side; `kiseki-machine`): `devices::previous_id_error`,
  `find_usb_for` (USB by id), `resolve_can`/`open_can_bus` take the previous ids
  (`can_previous`), and bring-up refuses a device that answers Identify with its `previous-id`
  as `MachineError::PreviousId`, always the same whole message: `ERROR: a device with the
  previous id `P` is present, and device `D` is `ID` now: this board has old firmware. Rebuild
  and flash the firmware for this device (`cargo build-fw <printer config> --device D`)`. It
  replaces the generic not-found text (no `cannot open ...` prefix). In `ks --config`
  it is the printed error; in the daemon it is `last_error` and one log line of `no-device`
  (the text is constant, so the retry logs it once); no API shape changed. On a `path=` link
  there is no id lookup: the host opens the port, sends Identify (and nothing else: the id
  check comes directly after it, before any clock sample), and refuses the device.
* Measured: images built by the tool and by the direct commands with the equivalent variables
  are byte-identical (same checkout path and target directory):

  | image | tool | direct (`fw/`, variables) | result |
  |---|---|---|---|
  | ender3-skr-mini-test-fixture, main | `configs/printers/ender3-skr-mini-test-fixture.kdl --device main` | `KISEKI_BOARD=btt-skr-mini-e3-v3.0 KISEKI_LINK=usb KISEKI_DEVICE_ID=replace-with-your-id KISEKI_EDDY_PROBE=EXP1.4,EXP1.5 KISEKI_EDDY_PROBE_KHZ=400 KISEKI_EDDY_PROBE_PULLUPS=external KISEKI_NEOPIXEL=board cargo build --release` | identical |
  | ender3-hwtest, main | `ender3-hwtest.kdl --device main` | `... KISEKI_DEVICE_ID=jv4d97r6md1r KISEKI_EDDY_PROBE=off KISEKI_NEOPIXEL=off` | identical |
  | ender3-eddy-hwtest, main | `ender3-eddy-hwtest.kdl --device main` | `... KISEKI_EDDY_PROBE=EXP1.8,EXP1.6 KISEKI_EDDY_PROBE_KHZ=100 KISEKI_EDDY_PROBE_PULLUPS=internal KISEKI_NEOPIXEL=off` | identical |
  | trident, main (H723) | `trident-octopus-ebb36.kdl --device main` | `KISEKI_BOARD=btt-octopus-v1.1-h723 KISEKI_LINK=usb KISEKI_DEVICE_ID=trident-octopus KISEKI_NEOPIXEL=off cargo build-h7` | identical |
  | trident, tool (EBB36 CAN) | `... --device tool` | `KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_LINK=can KISEKI_DEVICE_ID=trident-ebb36 KISEKI_CAN_BITRATE=1000000 KISEKI_EDDY_PROBE=off KISEKI_NEOPIXEL=off cargo build-small` | identical |
  | Eddy USB (a scratch config; no example config has one) | `eddy-usb.kdl` (`device "eddy" board="btt-eddy-usb"`, `link "usb" id="eddy-usb-1"`, `eddy-probe sensor="eddy:LDC"`) | `KISEKI_BOARD=btt-eddy-usb KISEKI_DEVICE_ID=eddy-usb-1 KISEKI_EDDY_PROBE_KHZ=400 KISEKI_EDDY_PROBE_PULLUPS=external cargo build-rp` | identical |

  The EBB36 image with the baked id was 52 bytes bigger than without one (the id string, the
  validation loop and the UID derivation all linked); `device_id()` now matches the baked const
  without a fallback arm, so with an id the EBB36 CAN image is 104 040 bytes text (104 144
  without an id, 104 196 before the fix), and the EBB36 budget is 90 % (user decision
  2026-12-01), so it builds with no option (bean ksk-sjg2, closed).
* Review fix round: in firmware mode every top-level node name and every `eddy-probe` child
  name is still checked (`eddy-prob`, `neopixle`, `i2c-khtz` are refused with file:line); only
  the values the tool does not read stay uninterpreted. The `unused-motors` names are not
  cross-checked against the config's steppers (that needs the stepper nodes; the host
  refuses at bring-up). Two devices with one `previous-id`, or a `previous-id` equal to
  another device's `id`, are refused. `build-fw x.gcode` says it is not a printer config.
* Tests: 12 in `crates/kiseki-fwbuild/tests/printer.rs` (derivation with probe used and not
  used, neopixel, firmware keys, id baked or not, CAN, refusals, the PLACEHOLDER config, bench
  options, every device of every example printer), 9 in `crates/kiseki-config/tests/firmware.rs`
  (node, property, errors, the view and its skipping, includes), 2 in
  `crates/kiseki-machine/tests/integration/identity.rs` (a simulated device answering under its previous id,
  in virtual time; CAN discovery) and the USB directory case in `devices.rs`.
* Not built: `build_hash` folding (slice 4), switching the hardware-test queue and agent
  definitions (slice 5), flashing (bean ksk-qec4).

### Slice 4 as built

* One derivation for tool and host: `derive` moved from `kiseki-fwbuild` to
  `kiseki-config` (`firmware_options.rs`; the tool re-exports it), with
  `expected_build` (a pure function of the firmware view) and
  `PrinterConfig::firmware_view()` / `PrinterConfig::expected_build(i)` for a
  fully loaded config (`EddyProbeConfig::pin_refs` added for it). The
  hash is `kiseki_board::BuildOptions::build_hash(base)`; the firmware build
  scripts (STM32 and RP2040) call it on their resolved options, so an options
  file and the variables give the same value. Measured: the `BOARD_HASH`
  constants of the tool builds of `ender3-skr-mini-test-fixture` `main`
  (`0x852116e1c09f0631`) and the Trident `tool` (`0x14ea11dda5a90e90`; both pinned as literals in `crates/kiseki-fwbuild/tests/pinned_hash.rs`, review fix round) are the
  values `PrinterConfig::expected_build` gives; tool and direct (variables)
  builds of both are byte-identical.
* What enters the hash (every option with `OptionKey::in_build_hash`): the
  non-bench options except `board`, `link` and `device-id`: `bootloader`,
  `flash-kib`, `can-bitrate`, `eddy-probe`, `eddy-probe-khz`,
  `eddy-probe-pullups`, `watchdog`, `heat-without-watchdog`, `tick-in-ram`,
  `step-output`, `status-pin`, `spare-pins`, `unused-motors`, `hardware-pwm`,
  `neopixel`, as the canonical text of the set ones (empty = unset). `board`
  and `link` are in the base hash already; `device-id` is checked on its own
  (`IdMismatch`, `PreviousId`; PROPOSED: keeping it out lets a config without
  `id=` accept any id, as today). The bench and test options keep their own
  terms folded on top (`test-pwm-outputs`, `test-neopixel`, `steps-per-tick-limit`) or none
  (`boot-marker`, `step-mirror`, `opt-level`, `size-budget-pct`,
  `allow-placeholder`: not in the hash, as before).
* Behaviour for other images (PROPOSED): the check lives in the machine bring-up
  only, so `ks` without `--config` (identify, devices, bench commands) talks to
  every image. Against a config: a **generic-board image** (no options) reports the
  hash of the empty option set and is refused naming exactly that; an **old image**
  (the base hash, from before this slice) is refused naming that; a **direct `fw/`
  build** is accepted exactly when its set options give the config's text (an
  unset option is not the same as the config's explicit `eddy-probe off`
  or `neopixel off`: a default SKR build without the config's variables is refused);
  a **bench image** with a test-pwm-outputs, test-neopixel or steps-per-tick-limit term has another
  hash and is refused (as it was: its hash differed already); a bench image built
  with only `boot-marker`, `step-mirror`, `opt-level` or `size-budget-pct` changes
  no hash term and is accepted if its other options match. (Amended by the
  review of ksk-uxyw: `boot-marker` and `step-mirror` add terms too, every
  bench term is computed by `BuildOptions::image_build_hash` on both sides, and
  `cargo build-fw --set` expects it; only `allow-placeholder`, `opt-level` and
  `size-budget-pct`, which change no byte of an image, stay out.) Any other difference
  names both hashes and lists what the config asks for (a hash cannot say which
  option differs). A device the tool cannot build for (a simulated board, a
  `sim` link) expects the base hash; the simulator reports the hash the config
  implies for every device, so `--sim` needs no special case.
* The text (`MachineError::BoardMismatch`, `devices::board_mismatch_error`):
  `ERROR: device `D` runs firmware that was not built for this config: <why>.
  Rebuild and flash the firmware for this device (`cargo build-fw <printer config> --device D`).
  In the daemon it is `last_error` of `no-device` and one error event
  (the text is constant); no API shape changed. `ks board check`
  prints the base hash (board and link) only.
* Tests: `kiseki-board` (variables and options file give one hash; bench,
  `board`, `link`, `device-id` stay out), `kiseki-fwbuild` (the hash of a tool plan
  equals the host's expectation for every device of every example printer, from the
  view and from the full load), `kiseki-machine` `bringup` (generic image, old image,
  other hash, steps-per-tick-limit bench image, plain bring-up), `kiseki-daemon` `devices`
  (`no-device` with the refusal, no heater). Hardware test 223.

### Slice 4 fix round (review of fwbuild4)

* **Cargo features enter the hash** (finding 2): both build scripts fold the
  sorted names of the enabled cargo features other than the chip feature and
  `default` (`kiseki_board::build_options::extra_features`,
  `BuildOptions::build_hash_with_features`). A plain build's hash is unchanged
  (no features: no extra term); a `watchdog-test`, `panic-test`, `slow-tick-test`,
  `bench-stream`, `tick-profile` image never has the config's hash. The host
  expects "no features".
* **Canonical values** (finding 4, `build_options::canonical_value`, the one
  function of host, tool and both build scripts): whitespace and list separators
  (`EXP1.4, EXP1.5` is `EXP1.4,EXP1.5`; spare and unused lists, order kept),
  numbers (`01000000`), the bootloader offset (`katapult@8192` is
  `katapult@0x2000`), and an option stated at its context-free default equals
  leaving it out: `eddy-probe-khz 400`, `eddy-probe-pullups external`,
  `step-output burst`, `hardware-pwm on`, `can-bitrate 1000000`,
  `heat-without-watchdog 0`, `watchdog on` (on in every image since
  2026-12-03, ksk-6yzp). Not folded: `eddy-probe off` and `neopixel off`
  (equal to unset on some boards only). Case is not folded: the build scripts match values
  case-sensitively. The raw text of an options file is untouched; only the hashed
  text is canonical.
* **Literal pin** (finding 5): `crates/kiseki-fwbuild/tests/pinned_hash.rs`
  computes the build-script side from hand-written options-file text and the
  resolved board and pins the hash of the Ender 3 `main` and the Trident `tool`
  against literals and against `PrinterConfig::expected_build`. The simulator
  reports what the host computes, so it cannot show a derivation bug; these can.
* **Every device checked before any is touched** (finding 7): bring-up first
  identifies each device and checks id, previous id, build hash and link kind;
  only then does any device get a clock exchange, a fault clear or a host
  timeout. A refusal closes every session. Test: a two-device printer whose
  second device is refused leaves a fault latched on the first untouched.
* **Escape hatch, accepted by the user 2026-12-01** (finding 8): `ks --config ...
  --allow-firmware-mismatch` (CLI only, `MachineOptions::allow_firmware_mismatch`;
  not in the daemon, the API or the config; revised 2026-12-10: `ks-printer`
  takes it in every mode, command line only, "Build hash, as revised" below). A build-hash mismatch is then a
  `WARNING: device `D` runs firmware that was NOT built for this config (reports
  build hash H, the config implies E: <why>); continuing because
  --allow-firmware-mismatch was given ...` line and bring-up continues; schema
  hash, id, previous id, link kind and the device's own refusals stay.
  Hardware tests that run a config against a test or mismatching image use it.
* `cargo build-fw <printer.kdl> --board-dir DIR --include-dir DIR` (finding 9,
  repeatable; was `--boards`, replaced 2026-12-01): the host's board and include
  search, one function (`kiseki_config::search`): `--board-dir` directories, the
  config's own directory, `boards/` beside it, `../boards/`; the tool no longer adds
  `configs/boards` or `configs/sim`. Refused with `--board` (give the board file).
  Generic mode keeps a bare board id meaning `configs/boards/<id>.board.kdl` of this
  repository (user decision 2026-12-01).
* `<why>` texts (finding 10): a config that cannot be built at all names the
  derive error; an image with the base hash says it predates build-option
  checking and to flash it once; the empty-option hash is "built for the generic
  board".
* Daemon tests: a reload to a config whose hash differs from the image the
  device keeps is `no-device` with the refusal, one error event, retried, and
  recovers when the matching config is reloaded. `session.reconnect` cannot change
  the config (only `config.reload` does), so the reload test covers both: the
  reconnect with an unchanged config is the existing test.

### Slice 5 as built

* `docs/hardware-test-queue.md`: every build command with `KISEKI_*` variables is the `cargo build-fw` command of the same image, from the top directory: `<board-id> --board` plus option flags (`--watchdog on`, `--spare-pins IO.1`, `--eddy-probe ...`), bench options as `--set key=value`, cargo features as `--features`, `CARGO_TARGET_DIR=<dir>` in front (relative to `fw/`, as before). Recorded results untouched; the "Common setup" paragraph says so. Prose that named a variable names the flag. Kept as direct commands because the tool has no equivalent: `cargo run` / `cargo run-h7` (flash and run under the probe; the tool builds only), the SWD last-resort command of test 17 (`cargo run` with `KISEKI_BOOTLOADER`/`KISEKI_WATCHDOG`), and the sweep image with a cargo profile override (`KISEKI_OPT_LEVEL=s CARGO_PROFILE_RELEASE_OPT_LEVEL=s`, test about the bench image: the tool strips `CARGO_PROFILE_*`). Names the host or firmware prints (the machine's `KISEKI_UNUSED_MOTORS` text, the log's `(KISEKI_DEVICE_ID)`) stay as they are printed.
* `.claude/agents/bench.md` and `implementer.md` name the tool, `.opencode/agents/` regenerated by `scripts/sync-opencode-agents.sh`; `fw/README.md`, `docs/user/` (02, 03, 04, 05, 08), `docs/dev/` (11, 12), `docs/development.md` and `AGENTS.md` prose: the tool first, the direct build documented once as the development path. The AGENTS.md check block keeps the direct builds and the `--print` lines (Decision 7).

### Build hash, as revised (K-622, user decision 2026-12-10)

The build hash stays one `u64` on the wire (`Identity::build_hash`,
`DeviceInfo::board_hash`, the image's `BOARD_HASH`; the frozen identify
core and `SCHEMA_HASH` are unchanged), but is two halves
(`kiseki_board::build_word`):

* **Upper 32 bits, the must-match word**, decoded from tables:

  | bits  | width | field |
  |-------|-------|-------|
  | 31-26 | 6 | reserved, 0 (the top bit may become a format bit) |
  | 25-18 | 8 | board-name hash: FNV-1a 32 over the CPU code then the board id, folded to 8 bits (no board table: a new board needs only its board file) |
  | 17-10 | 8 | CPU: 0 invalid, 1 STM32F103, 2 STM32G0B1, 3 STM32H723, 4 STM32H750, 5 RP2040, 6 RP2350 (reserved, not ported), 7 STM32F407, 8 STM32F429, 9 STM32F446 (the F4 boards have board files, no firmware), 255 simulator (reserved) |
  | 9-6   | 4 | variant. STM32: the flash size the image was linked for (`flash-kib` selects it): 1 64 KiB, 2 128, 3 256, 4 384, 5 512, 6 768, 7 1024, 8 1536, 9 2048, 0 a size not in the table. RAM is not a row: every image of one CPU links the same RAM today. RP2040/RP2350: the boot2 the image carries: 0 invalid (unknown), 1 GENERIC_03h divider 2, the one boot2 the images use (user decision 2026-12-10; choosing the boot2, K-623, adds rows). Flash assumed above 1 MB, size not encoded |
  | 5-2   | 4 | bootloader offset: 0 none, 1 8 KiB, 2 16 KiB, 3 28 KiB, 4 32 KiB, 5 64 KiB, 6 128 KiB, 15 an offset not in the table |
  | 1-0   | 2 | link kind: 0 USB, 1 CAN, 2 UART, 3 simulator (reserved) |

  Codes are never reused. A flash size or bootloader offset not in its
  table shares the "other" code (0 or 15) with every such value (user
  decision 2026-12-10): two images that differ only there differ only in
  the config hash, so the flash step takes the change as a note (startup
  still refuses it). No repo board uses such a value; adding a row is
  cheap. Every RP2040 image is row 1: embassy-rp 0.10's
  `boot2-generic-03h` is the prebuilt blob of rp2040-boot2 0.3.0, whose
  `build.rs` assembles it with `PICO_FLASH_SPI_CLKDIV=2` (the blob writes 2
  to the SSI BAUDR), not the source default of 4. Choosing the boot2 is
  K-623; a kiseki-board test pins the firmware's `boot2-generic-03h`
  feature and the embassy-rp and rp2040-boot2 versions next to the row. A
  simulated device reports the word of the image it stands in for
  (the reserved simulator codes are not used). A test keeps the repo's
  board files of one CPU apart in the board-name hash.
* **Lower 32 bits, the config hash**: `Device::build_hash` hashes the board
  hash and the link name (domain `kiseki-device-hash-v2`); the firmware
  options (`in_build_hash`, `heat-without-watchdog` included) and the cargo
  features fold in on top (`kiseki-build-options-v3`), then the bench terms
  (FNV-1a, folded to 32 bits). Options never touch the word.
* **Decoded messages**: a difference names the fields that differ and both
  sides, e.g. `the CPU, flash size, bootloader, board, link kind differ: the
  config's build is STM32G0B1 (512 KiB flash), bootloader at 8 KiB, USB, board
  btt-skr-mini-e3-v3.0; the device runs STM32H750 (128 KiB flash), bootloader
  at 128 KiB, CAN, board probably sovol-zero-main`. The board of the other
  side is looked up among the board files next to the config's own ("probably
  X"; at bring-up), or shown as its hash (flashing). A value with reserved
  bits set or an unknown CPU code is "an image built by an older firmware ...;
  reflash"; practically every hash from before this change is one (a random
  old hash decodes as a valid word with a chance of about 1 in 1600; none of
  the repo's pinned old hashes does, and one that did would be refused as
  another CPU or board). The bring-up texts for an image with no options
  or the base hash only (`board_mismatch_why`) stay: only the simulator
  reaches them, because `cargo build-fw` always states options.
* **Startup** (`ks-printer`, daemon and one-shot modes; `ks
  --config` is gone): any difference is refused, `ERROR: device `D` must be
  reflashed: it runs firmware that was not built for this config: <decoded
  difference> ...`. `--allow-firmware-mismatch` (plain flag, command line
  only, not the API or the config) turns it into the warning line of the fix
  round above and bring-up goes on. The link-kind check of identify
  (`LinkMismatch`: the device answered over another transport than the
  config's link) stays unconditional; the flag does not cover it.
* **Flashing** (`cargo build-fw --flash`, `--run`, `--flash --elf`): when
  the board's running image answers identify, the image's hash is compared
  with the one it reports, before anything beyond identify is sent (USB:
  probe-rs, Katapult and RP2040 ROM methods; CAN): a different config hash
  is a `note:` line and the flash goes on; another link kind is refused
  unless `--allow-link-change`; another CPU, variant, bootloader offset or
  board-name hash is refused unless `--force-firmware-change` (which allows
  everything); a running image from an older firmware (or a hash this tool
  cannot decode) is refused unless `--force-firmware-change` (user decision
  2026-12-10: every board flashed before the split needs the flag once).
  `--dead-board` does not skip the comparison when the board answers.
  Nothing is compared when no running image is asked: `--dead-board` with
  a board that does not answer on its link (not on USB, the port does not
  open, identify fails), or whose link is not used (a CAN or UART board,
  or an image without a device id and no `--port`: probe-rs through the
  probe only), or a board already in its bootloader (Katapult `--port`, CAN
  `--katapult-uuid`, RP2040 `--usb-path` / `--uf2-dir`). There Katapult's
  CONNECT still checks the chip family and the application start, the
  RP2040 ROM takes RP2040 images only (whose image always starts at the
  beginning of flash), and probe-rs checks the chip only: in those
  `--dead-board` cases an image for another bootloader offset is written after
  the usual confirmation. A prebuilt ELF is
  compared with the config's hash the same way, an ELF from an
  older firmware needing `--force-firmware-change`; an ELF that differs in an
  allowed way is the image written, and the come-back check expects its
  hash. The come-back check stays exact (the image just written) and decodes
  the difference when it fails. `--allow-firmware-mismatch` is not a flash
  flag: `cargo build-fw` refuses it naming the two flags. `--print` shows a
  `word:` line (the decoded word and the config hash) and, in the flash
  plan, a `firmware` line with the tiers as the flags set them.
* Tests: `kiseki-board` (`build_word` round trip, tiers, messages, table
  codes; the device word of the SKR and the Eddy USB; options keep the word;
  no board-name collision per CPU), `kiseki-fwbuild` (pinned hashes and their
  decoded words, `--elf` tiers, the flags), `kiseki-flash` (each tier against
  the running image on USB (probe-rs, Katapult, RP2040 ROM) and CAN, the
  flags, an old-format running image refused and forced, a prebuilt ELF
  with another config hash), `kiseki-machine` `bringup`
  (old-format, config-only and another-CPU texts). Not run on hardware:
  hardware test K-624.

### Command line, as changed (K-737, user decision 2026-12-14)

The text above keeps the commands of its time. Since K-737 the tool is
`ks-fw <subcommand>` (`cargo fw <subcommand>` in a checkout; the
`build-fw` and `build-firmware` aliases are gone): `build`, `print` (was
`--print`), `clippy` (was `--clippy`), `flash` (was `--flash`), `run` (was
`--run`) and `options-file INPUT PATH` (was `--options-file PATH`); the
flash dry run `--flash --print` is `flash --dry-run`. A release package's
`ks-fw` saves the images it builds under `builds/<YYYYMMDD>-<release id>/`
and `flash`/`run` use one when its key matches the build exactly
(`fw/README.md`, "Saved builds"). Decision 1 below (`build-firmware` as a
second alias) is reversed: the user decided 2026-12-14 that it stays
removed.

### Image id (K-475, user decision 2026-12-15)

The build hash names the board, link and options an image was built for,
not its code: two images of different firmware source for the same
config have the same build hash, so identify, `ks-device devices`, the
daemon's bring-up and the flash's come-back check could not tell them
apart (seen on the Trident, 2026-12-06). The user decided to close that
before the first tester release with a wire field: the device reports an
**image id** next to the build hash.

* **What it is.** 32 bits of `hash64` (FNV-1a 64, SplitMix64 finaliser)
  over the image's loadable bytes: each `PT_LOAD` segment of the ELF, in
  address order, as its load address and length (`u32` little-endian each)
  and its bytes, with the id's own 4 bytes taken as zero
  (`kiseki_proto::identity::compute_image_id`). So it covers code, rodata,
  the `.data` load image and the build hash, everything written to flash,
  and does not depend on itself. Images are reproducible (the same source,
  toolchain, options and checkout directory give the same bytes:
  `fw/rustc-remap.sh`, `fw/README.md` "Panic locations do not carry the
  checkout path"), so the same source gives the same id; any other code
  gives another (up to a 2^-32 chance). The checkout directory counts:
  cargo's crate metadata hashes include the path, so another checkout of
  the same commit gives other symbol names, other code bytes and another
  id (seen in the K-475 review: `5240e09f` against `04ebcab3`). An id is
  compared with the ELF that was flashed, never with "a build of commit X"
  made elsewhere. It is an image identity, not a VCS
  revision: no commit id, no dirty flag, no rebuild when only the history
  changes, and an image built from a tarball has one too.
* **How it gets into the image.** The firmware (`kiseki-fw-stm32`,
  `kiseki-fw-rp` `main.rs`) has `static IMAGE_ID: AtomicU32`, initial value
  `0xffffffff` (`ImageId::UNSTAMPED`). After cargo links the ELF, `ks-fw
  build` (`run::stamp`, `kiseki_flash::image::stamp_image_id`) finds the
  static in the symbol table (as for `IMAGE_BUILD_HASH`), computes the id
  over the loadable bytes and writes it into the static's bytes in the ELF
  file, before the UF2, the `--out` copies and the saved image. Stamping is
  idempotent (an ELF cargo did not relink keeps its id, the file is not
  rewritten); a changed file is written beside the target ELF and renamed
  over it, so another `ks-fw` reading the shared target file never sees a
  truncated one. An ELF without the static is refused by the build. The build
  prints `image id: xxxxxxxx`.
* **Why an atomic.** A constant `static` of 4 zero bytes vanished from the
  SKR image: the compiler may share a constant's bytes with an equal
  constant (stamping would then change that one too) or fold its value
  into readers. An `AtomicU32` is not a constant: it lives in `.data`, its
  own 4 bytes copied from flash at boot (the stamped bytes are its load
  image), and it is read through `core::hint::black_box` so the load
  stays. No `unsafe`. Cost: 4 bytes of RAM.
* **On the wire.** Appended to the identify reply after the frozen core, 4
  bytes little-endian, fixed width (`Identity::image_id`,
  `kiseki_proto::ImageId`; `docs/protocol.md` "Extensions"), after any
  sequence number width: with the real protocol version and build hash
  the longest reply is 64 bytes (`IDENTITY_REPLY_MAX`). A first version
  sent a core-only reply after a wide sequence number and cost 1.2 KiB of
  flash per image (a second serializer); it was dropped. `0`
  (`ImageId::NONE`: firmware older than the field, a simulated device) and
  `0xffffffff` (an image not built by `ks-fw build`) mean not known and
  show as `none`; the hash maps its own 0 and `0xffffffff` to 1 and
  `0xfffffffe`. A wire change: `SCHEMA_HASH` changed, `PROTOCOL_VERSION`
  did not.
* **Where it shows.** `ks-device identify`, `ks-device devices` (USB with
  `--details`, and CAN): `image id xxxxxxxx` after the build hash. The
  daemon's state document `machine.devices[].image_id` and object
  `devices.<name>.image_id` (eight hex digits, `null` when not known), and
  `ks status`: `device main (board): connected, image id xxxxxxxx`. Bring-up
  only shows it and does not compare it with anything (user decision
  2026-12-15; the daemon has no image to compare with).
* **The flash's come-back check.** The flash step reads the image id from
  the image it writes (the bytes read once for Katapult, the RP2040 ROM and
  a prebuilt ELF; the build output probe-rs writes) and, after the board
  came back with the right id, schema and build hash, requires the same
  image id: `<device> came back with image id X, not Y: it runs other
  firmware code than the image written` (exit 1, after the write). The
  user decisions of 2026-12-15 (K-475 review):
  - no flag skips an image-id mismatch;
  - a board that reports none for an image with an id is a failure;
  - a board back under the new id with this run's build hash but another
    schema (a flash tool built from other sources than the image, K-505)
    is decided by the image id, which does not depend on the schema: the
    image's id is a success with a notice that the tool's schema is not
    the image's; another id is the failure above. Only an image without
    an id keeps K-505's "most likely written, but this tool cannot check
    it" failure.

  An image without an id (from before the field, linked by plain `cargo
  build`) is not checked, and the come-back says so in a notice (`the
  come-back check cannot compare image ids for it`). A prebuilt `--elf`
  whose `IMAGE_ID` static is malformed (two symbols, another size) is
  refused before anything is touched: `ks-fw build` never makes one.
* **Costs.** Flash (text + data against `main` before K-475, every image
  of `fw/test-configs/`, 2026-12-14): 24 to 132 bytes; EBB36 images +128
  and +132 (`ebb36-i2c-spi-adxl` 115 812 of its 116 736-byte budget), SKR
  +72 to +80, Eddy USB +108, Sovol Zero toolhead +96 to +100, H7 images
  +24 to +56, F103 USB +80. RAM: the 4-byte static (`.data` grows by 8
  with alignment). Wire: 4 bytes in the identify reply.
* **Tests.** `kiseki-proto` (encoding, old-device decode, masking, golden
  id), `frozen_identify.rs` (golden bytes with and without the field),
  `kiseki-fw-core` (the field after every sequence number width),
  `kiseki-flash` (stamp, read, idempotence; come-back
  failure on USB and CAN; another schema decided by the image id on USB
  and CAN; the notice for an image without an id; a malformed prebuilt
  refused), `kiseki-fwbuild` (built images stamped, the target ELF
  replaced with no temporary left, the `image id:` line),
  `kiseki-printer` `devices.rs` (state document and status text). The
  firmware asserts at compile time that the build hash's 6 reserved top
  bits are zero (the 64-byte bound). Not run on hardware: hwtest 404
  (K-800).

## 9. Costs

Flash/RAM/wire: none (slice 4 changes a hash value only). CPU: the tool's
first compile (seconds); `build.rs` gains a KDL parse of a small file.
Unmeasured: none relevant.

## 10. Older text that disagrees

- `fw/README.md`, `docs/user/04-building-firmware.md`: env vars are "the"
  build interface; after slice 5 they are the development override.
- `fw/kiseki-fw-support/src/chip.rs` header: "Adding a family: an alias in
  `fw/.cargo/config.toml`..." becomes "a row in the `kiseki-board` table".
- STM32 default "board's first `i2c-bus` is the eddy probe bus" and
  "neopixel on by default": in config mode both follow the config
  (Decision 5). Pointers added in those docs at slice 3, not now.

## Decisions (the user's answers, 2026-12-01)

> Decisions 4 (a) and 7 (a) below (keep the direct `fw/` builds with
> `KISEKI_*` variables) are superseded by the user decision of 2026-12-08:
> every image through `cargo build-fw`, test config files for the checks.
> See `docs/fw-test-configs-proposal.md`.

All eight recommendations were accepted: each "Recommend" below is the
decision, and they are DECIDED in `docs/decisions.md`.

1. **Command name.** (a) `cargo build-fw`; (b) `cargo build-firmware`;
   (c) both, one an alias. DECIDED (a) plus `build-firmware` as a second
   alias line: short to type, the long one costs one line and matches the
   other spelling. **Reversed by the user 2026-12-14 (K-737):** both
   aliases are gone; the checkout alias is `cargo fw <subcommand>`
   ("Command line, as changed" above).
2. **How cargo finds it.** (a) root `.cargo/config.toml` alias to
   `run -p kiseki-fwbuild`; (b) installed `cargo-build-fw` binary.
   Recommend (a): no install step, never stale.
3. **Seam.** (a) env vars; (b) one resolved-options KDL file via
   `KISEKI_BUILD_OPTIONS`; (c) `build.rs` parses the config. Recommend (b):
   one typed struct, inspectable, no `kiseki-config` in build scripts.
4. **Fate of the `KISEKI_*` variables.** (a) keep all as overrides for
   direct `fw/` builds, tool refuses them in its environment; (b) keep only
   bench/test ones; (c) remove all. Recommend (a): dev builds and the
   existing hardware-test commands keep working; one mapping function.
5. **Config-derived defaults.** In config mode, eddy probe bus and neopixel
   driver only when the config uses them (a), or today's board defaults
   (b). Recommend (a): the image holds what the printer uses, saves flash
   (EBB36 budget).
6. **Consistency check.** Fold the resolved firmware options into
   `build_hash` so the host refuses an image built with other options
   (a), or keep today's checks only (b). Recommend (a): catches a stale
   image at connect, no wire change.
7. **Check block.** (a) keep direct `fw/` builds and add `cargo build-fw
   --print` for every printer; (b) switch the block to `cargo build-fw`.
   Recommend (a): both paths stay tested, `--print` is cheap.
8. **Bench options in the tool.** (a) `--set key=value` plus `--features`;
   (b) only via env vars. Recommend (a): the bench agent uses one command.
