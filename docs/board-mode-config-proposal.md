# Board mode as a printer config; board-level eddy probe (PROPOSAL, ksk-g6xe)

Status: PROPOSAL; stage 1 (slice 1, ksk-zb42) BUILT, see "Slice 1 as built" at the end; stage 2 (slice 2, ksk-m73k) BUILT, see "Slice 2 as built". The user decisions of 2026-12-02
recorded in bean ksk-g6xe are settled and not reopened here; the choices
below that go beyond them are PROPOSED rows in `docs/decisions.md`, the
open points are the list at the end. Follows `docs/firmware-build-proposal.md`
(the tool as built, slices 1 to 5); where that document's section 4.2 and
"Slice 2 as built" describe the generic flags, this proposal replaces them.

## 1. What it is and is not

| is | is not |
|---|---|
| Stage 1: `cargo build-fw <board> --board` builds a printer config made in memory (one device `main` on the board) and takes extra config nodes with `--config-node`; the generic firmware-option flags are removed | a new option vocabulary: every option keeps the config node it has today |
| One derivation: `kiseki_config::firmware_options::derive` for both modes; a board-mode image is a config build | a change to `KISEKI_*` (they stay the seam to `build.rs`) or to `--set` bench options and `--features` |
| Stage 2: a board file may declare an on-board eddy probe (`eddy-probe "NAME" bus=...`); a printer config uses it with `eddy-probe "x" from="<device>:<NAME>"` and overrides it child by child | a run-time choice of the probe's pins (stays compile time, user 2026-12-02); the coil thermistor in the probe node (stays a plain board `thermistor`) |
| Board mode compiles a board-declared probe in | exposing unnamed board objects to the printer (a board probe is not a printer object until named, as thermistors and fans) |

## 2. Stage 1: board mode as an in-memory config

### 2.1 Grammar

```text
cargo build-fw <board.board.kdl | board-id> --board
    [--config-node <KDL> | --config-node @<file.kdl>]...
    [--set k=v]... [--features f,..] [--out DIR] [--clippy] [--print]
    [--flash [flash flags]]
```

* `--config-node` is repeatable. Its value is one or more KDL nodes (a KDL
  document fragment; `;` separates nodes on one line). A value starting with
  `@` is a file, relative to the caller's directory (a KDL node never starts
  with `@`, so no escape is needed).
* Removed flags (all generic firmware options): `--link`, `--device-id`,
  `--bootloader`, `--flash-kib`, `--can-bitrate`, `--eddy-probe`,
  `--eddy-probe-khz`, `--eddy-probe-pullups`, `--watchdog`,
  `--heat-without-watchdog`, `--tick-in-ram`, `--step-output`,
  `--status-pin`, `--spare-pins`, `--unused-motors`, `--fan-pwm`,
  `--neopixel`. Each is refused by name with its replacement (table 2.4),
  not as an unknown flag. `--set k=v` with a firmware option keeps its
  existing refusal, now pointing at `--config-node`.
* `--device`, `--board-dir`, `--include-dir` stay refused with `--board`.

### 2.2 The generated config

For `cargo build-fw btt-eddy-usb --board` the tool builds, in memory:

```kdl
format-version 1
device "main" board="btt-eddy-usb" {
    link "usb"                         // the board's first link
}
eddy-probe "LDC" from="main:LDC" { }   // stage 2: one per board-declared probe
```

A CAN board's generated link is `link "can" interface="can0"` (the config
loader requires `interface=`; it never reaches the image).

### 2.3 Where a `--config-node` goes

| node name | goes to | rule |
|---|---|---|
| a device child (`link`, `jumper`, `bootloader`, `flash-kib`, `heat-without-watchdog`, `firmware`; the list is the config loader's own constant) | inside `device "main"` | replaces the generated child of the same name (and, for `jumper`, the same name argument) |
| `remove "<type>" "<name>"` | top level | removes a generated node (`remove "eddy-probe" "LDC"`); removing what is not there is an error, as in includes |
| any other top-level node | top level | same type and name as a generated node replaces it whole; otherwise added |
| `device`, `format-version`, `include` | refused | "board mode makes the device; for more, write a printer config and use `<printer.kdl> --device`" |

Each `--config-node` (or `@file`) is one layer, applied in order on the
generated base with the include rules of `crates/kiseki-kdl` (whole-node
replace, explicit remove). Device children are collected across layers and
merged into the one `device "main"` node before load.

### 2.4 Old flag to new node

| removed flag | `--config-node` |
|---|---|
| `--link usb` | `'link "usb"'` |
| `--device-id eddy` | `'link "usb" id="eddy"'` (the link restated: one node holds both) |
| `--bootloader none`, `--flash-kib N` | `'bootloader "none"'`, `'flash-kib N'` |
| `--can-bitrate N` | `'link "can" interface="can0" bitrate=N'` |
| `--eddy-probe I2C1` / `EXP1.4,EXP1.5` | `'eddy-probe "p" sensor="main:I2C1" {}'` / `'eddy-probe "p" scl="main:EXP1.4" sda="main:EXP1.5" {}'` |
| `--eddy-probe-khz 100`, `--eddy-probe-pullups internal` | children of that node: `{ i2c-khz 100; i2c-internal-pull-ups #true }` |
| `--eddy-probe off` | nothing (off is the default without a probe); `'remove "eddy-probe" "LDC"'` for a board-declared one |
| `--heat-without-watchdog` | `'heat-without-watchdog #true'` |
| `--watchdog`, `--tick-in-ram`, `--step-output`, `--status-pin`, `--spare-pins`, `--unused-motors`, `--fan-pwm` | `'firmware { watchdog #true; spare-pins "IO.1" }'` etc. |
| `--neopixel board` | `'neopixel "n" output="main:<chain>" { count N }'` |

### 2.5 Errors

| case | message (shape) |
|---|---|
| removed flag | `--eddy-probe is gone: say it in the config: --config-node 'eddy-probe "p" scl="main:EXP1.4" sda="main:EXP1.5" {}' (docs/board-mode-config-proposal.md)` |
| KDL syntax | the KDL diagnostic with source `--config-node #2` (column) or `bench.kdl:3` |
| bad node or value | the config loader's own diagnostic, with the same origin; did-you-mean as in a file |
| `@file` missing | `--config-node @x.kdl: no such file (relative to <cwd>)` |
| refused node | 2.3 |
| `--config-node` without `--board` | `--config-node belongs to board mode; in printer-config mode edit the config or an include layer` |

### 2.6 Identity and the build hash

* **Device id**: unchanged rule. No `link id=` in the generated config, so
  the image derives its id from the chip UID; `--config-node 'link "usb"
  id="eddy"'` bakes `eddy`. The flash plan's id comes from the same place as
  in printer mode (`plan.flash.id`), so `--board --flash` finds the board by
  it.
* **Build hash** (PROPOSED): a board-mode image is a config build. Its hash is
  `expected_build` of the generated config; a printer config whose derived
  options are the same accepts it. Example: `btt-eddy-usb --board` (stage 2,
  probe from the board node) and a printer config with
  `eddy-probe "eddy" from="eddy:LDC" { offset ... }` give the same options
  text and hash. The "generic-board image" (empty option set) is now only a
  direct `fw/` build with no `KISEKI_*`; the host refusal keeps naming it,
  reworded "a direct `fw/` build with no options". (Superseded 2026-12-08:
  direct `fw/` builds go away, see `docs/fw-test-configs-proposal.md`
  section 15.)
* **Consequence**: the generated config sets explicit values where a printer
  config does: `eddy-probe off` on a G0 without a probe, `neopixel off`
  without a `neopixel`, the link, the CAN bit rate. A plain
  `btt-skr-mini-e3-v3.0 --board` image therefore no longer builds the probe
  bus on I2C1 nor the LED chain driver (today's generic defaults). Decision 1.
* `--print` prints the generated config (merged, with every layer's origin)
  above the options and their sources, so it can be pasted into a printer
  config.

### 2.7 Data flow

```text
args.rs  --board, --config-node values (text or @file)
   |
printer.rs  board_config(board, layers) -> in-memory source + origins
   |
kiseki-config  PrinterConfig::load_firmware_layers(base, layers, opts) -> FirmwareView
   |                                   (same code as load_firmware after the read)
firmware_options::derive(view, 0) -> options; check_stm32; assemble -> Plan
```

`plan_board` and `plan_printer` share everything after the view; board
mode's own option plumbing (`Args::options` for non-bench keys,
`args.rs` flag table) is deleted.

### 2.8 Migration of callers

| where | count today | change |
|---|---|---|
| `AGENTS.md` check block | 1 (`--device-id eddy` in the flash plan line) | `--config-node 'link "usb" id="eddy"'` |
| `docs/hardware-test-queue.md` | 20 commands with generic flags | rewritten per 2.4; expected outputs unchanged except the hash note of 2.6 |
| `docs/user/04-building-firmware.md`, `05-flashing.md` | 8 + 2 | option table becomes "config node -> option"; board mode explained as 2.2 |
| `docs/dev/11-build-system.md`, `12-status.md` | 3 in the size table | same per 2.4 |
| `fw/README.md` | 1 (`--link usb`) plus "The build tool" section | same |
| `docs/firmware-build-proposal.md` 4.2, slice 2 | grammar text | left as history with a pointer here (section 7) |
| `crates/kiseki-fwbuild/tests/tool.rs` | 18 tests, many with generic flags | rewritten to `--config-node`; plus tests of 2.3 and 2.5 |
| `crates/kiseki-fwbuild/tests/printer.rs`, `pinned_hash.rs` | printer mode | unchanged (a guard that printer mode did not move) |
| `.claude/agents/*` (bench) | commands quoted in briefs | grep and rewrite |

## 3. Stage 2: board-level eddy probe

### 3.1 Board file syntax

```kdl
// btt-eddy-usb.board.kdl
eddy-probe "LDC" bus="LDC" {
    chip "ldc1612" address=0x2a channel=0   // address ASSUMED (ADDR low), unverified
    reference-clock "external" hz=12_000_000 // user-stated 2026-12-01
    i2c-khz 100                              // ASSUMED until test #217 settles the pull-ups
    i2c-internal-pull-ups #true              // ASSUMED, same
}
```

| rule | detail |
|---|---|
| node line | name, and the wiring `bus="<i2c-bus of this board>"` only (pins belong in the `i2c-bus` node) |
| children allowed in the board node | `chip`, `reference-clock`, `i2c-khz`, `i2c-internal-pull-ups` (Decision 4 on widening) |
| children refused in the board node | every other `eddy-probe` child (`offset`, `calibration*`, `calibrate`, `trigger-height`, `safe-start-offset`, `home-max-approach`, sampling and far-flag settings): "is a printer setting; put it in the printer config's eddy-probe node" |
| count | at most one per board for now (the printer config has one probe) |
| `based-on` | `eddy-probe` joins the replace/remove node types |
| board hash | the board file's bytes are in it already: adding the node changes `btt-eddy-usb`'s board hash (no image of it has run) |
| `build.rs` | ignores the node (the tool turns it into options); kiseki-board must parse it in the same slice since `build.rs` loads the board file |

### 3.2 Printer config

```kdl
eddy-probe "eddy" from="eddy:LDC" {
    offset x=0 y=20
    i2c-khz 400          // replaces the board's i2c-khz
}
```

* `from="<device>:<board probe>"` is exclusive with `sensor=`, `scl=`,
  `sda=` ("the wiring comes from the board's eddy-probe `LDC`; drop
  sensor=").
* Merge: the board node's children first, then every printer child replaces
  the board child of the same name (whole child, no property merge).
  Printer-only children are added. The merged list goes through the existing
  `eddy_probe_node` parser unchanged; a board child's diagnostic carries the
  board file's line.
* A board probe the config does not name: not compiled in config mode, not
  visible to the machine (as an unnamed thermistor).
* `from=` is parsed by a general helper (`<device>:<board object>`) so other
  board objects can use it later; only `eddy-probe` accepts it now.

### 3.3 Crate changes

| crate | change |
|---|---|
| `kiseki-board` | `model::BoardEddyProbe { name, bus, children: Vec<(KdlNode, Origin)>, origin }`; parse checks node line, bus exists and is I2C, child names against the board set, each once; values not interpreted |
| `kiseki-config` (`eddy_probe.rs`) | `from=`; merge; `EddyProbeBusConfig::Board` from the board probe's bus; the RP2040 first-bus rule of `derive` holds unchanged |
| `kiseki-fwbuild` | board mode adds `eddy-probe "<N>" from="main:<N>" { }` per board probe (2.2) |
| `kiseki-cli` | `board check` runs the config parser on each board probe (merged with nothing), so a bad value in a board file is found without a printer config |
| `configs/boards/btt-eddy-usb.board.kdl` | the node of 3.1 (ASSUMED markers kept); header note "still needed 1" updated |
| `configs/` Eddy USB example printers, `docs/rp2040.md` example | `from="eddy:LDC"` |

Value checks happen at printer load and board check, not in `kiseki-board`,
so there is one parser for the children (PROPOSED).

### 3.4 Run-time bus mode (ksk-i5di) afterwards

`i2c-khz` and `i2c-internal-pull-ups` reach the image only through two
`out.set` calls in `derive` (`EddyProbeKhz`, `EddyProbePullups`). ksk-i5di
deletes those and the two `OptionKey`s; the children stay in board and
printer nodes and travel in `EddyProbeConfig::bus_mode` (already on the
wire). Nothing in this proposal names them as flags, so no grammar moves.

## 4. Behaviour on fault, stop, host loss, restart

None changes: this is build time and config load. The run-time effects are
the refusals that exist: a board-mode image whose options differ from the
printer config is refused at bring-up by its hash (slice 4 path, unchanged),
a probe bus mismatch by `EddyProbeError::Bus`.

## 5. Testing (host and simulator, virtual time)

| test | where |
|---|---|
| each removed flag refused with its node; 2.3 placement, replace, remove, refused nodes; `@file`; origins in diagnostics | `kiseki-fwbuild/tests/tool.rs` |
| board mode and an equivalent printer file give the same options text and hash, for every board and the check-block variants | `kiseki-fwbuild/tests/tool.rs` |
| board probe parse, refusals, `based-on` replace/remove | `kiseki-board` |
| `from=` merge, override, wiring refused, unnamed probe invisible | `kiseki-config` |
| Eddy USB printer with `from=` homes Z by probe through the host relay | existing RP2040 sim test, config switched |
| images byte-identical: board mode vs printer file (two images, measured once) | slice report, `fw/README.md` table |

## 6. Costs

| | number |
|---|---|
| flash/RAM of an image | none for config builds; a plain G0 board-mode image drops the I2C1 probe bus and the LED chain driver (smaller, unmeasured) |
| wire | none; no `SCHEMA_HASH` change |
| tool CPU | one extra in-memory config load, negligible (unmeasured) |
| code | stage 1 about 400 lines net (flag table deleted, layer loader added) plus tests; stage 2 about 350 plus tests |

## 7. Older text that disagrees

* `docs/firmware-build-proposal.md` 4.2 grammar ("generic:" flags) and
  "Slice 2 as built": the generic flags go. Pointer added there.
* The same doc, slice 4: "a generic-board image ... is refused naming
  exactly that": now only a direct `fw/` build (2.6).
* `docs/eddy-probe.md` "Firmware": "unset = the board's first `i2c-bus`"
  remains the `build.rs` default for direct builds; the tool never leaves
  it unset.

## 8. Slices

| slice | content | crates | size |
|---|---|---|---|
| 1 (stage 1) | in-memory config, `--config-node`, flags removed with replacements, one plan path, `--print` shows the config, all callers migrated (2.8) | kiseki-fwbuild, kiseki-config (layer loader), docs | ~400 + tests, ~35 doc call sites |
| 2 (stage 2) | board `eddy-probe`, `from=`, board-mode compile-in, `btt-eddy-usb` node, `board check`, examples and docs | kiseki-board, kiseki-config, kiseki-fwbuild, kiseki-cli, configs, docs | ~350 + tests |
| then | ksk-i5di removes the khz/pull-up build options (3.4) | | |

## Decisions needed from the user

**All six decided 2026-12-02 (user): as recommended.**

1. **Plain board-mode images lose today's generic defaults** (SKR: probe bus on I2C1, LED chain driver). (a) accept: board mode is exactly a config with nothing else; (b) board mode adds the board's first `i2c-bus` as a probe and the board's chain. Recommend (a): one derivation, and an image that matches a printer config without a probe.
2. **Placement of device children** in `--config-node`. (a) by name into `device "main"` (2.3); (b) a separate `--device-node` flag; (c) the user writes a whole `device` node. Recommend (a): shortest commands, the names never clash with top-level nodes.
3. **Removed flags**: (a) gone in slice 1, each refused with its replacement; (b) kept one slice as aliases printing a warning. Recommend (a): "one way per option" and every caller is migrated in the same slice.
4. **Children allowed in the board eddy-probe node**: (a) the four named (chip, reference-clock, i2c-khz, pull-ups); (b) also coil facts (`drive-current`, `fin-divider`, `fref-divider`) for boards that carry the coil. Recommend (a) now, (b) when a board's coil values are measured.
5. **Where board probe values are checked**: (a) `kiseki-board` checks names only, the one config parser checks values (at printer load, board mode, `kiseki-cli board check`); (b) move the child parsers into `kiseki-board`. Recommend (a): one parser, no crate move.
6. **Device name in board mode**: (a) fixed `main`; (b) settable (`--device NAME` with `--board`). Recommend (a): the name is not in the image or the hash.

## Slice 1 as built (ksk-zb42)

* `crates/kiseki-fwbuild/src/board.rs` makes the config: a base layer
  (`format-version 1`, `device "main" board="<id>" { link "<first link>" }`)
  into which every device child of every `--config-node` value is merged by
  name (a `jumper` by its name; a later one replaces), then each value's
  remaining nodes as a layer of its own (device children blanked out of the
  text, so lines and columns stay). `PrinterConfig::load_firmware_layers`
  (`kiseki-config`) applies the layers with the include rules and builds the
  same `FirmwareView` as `load_firmware`; `printer::plan_view` is shared by
  both modes from the view on.
* Differences from sections 2.2 and 2.5 (PROPOSED rows in `docs/decisions.md`):
  the generated link has no `interface=` (a board-mode load needs no
  `path=`/`interface=`/`id=`); a device child's diagnostic names its line in
  the config made, which the error prints with each line's origin.
* The flash target of a board-mode build has no config path or CAN
  interface (`--can-interface` as before); its id is the made config's
  `link id=`.
* Measured: board mode and the equivalent printer file give the same
  options file, hash and image (test `board_mode_hash_is_the_equivalent_configs_expected_hash`
  for the Ender 3 and both Trident devices against `PrinterConfig::expected_build`;
  one image pair compared byte for byte, `docs/handoffs/ksk-zb42.md`).

## Slice 2 as built (ksk-m73k)

* `kiseki-board`: `model::BoardEddyProbe { name, bus, children, source }`
  (`Board::eddy_probes`); the node is parsed in `parse.rs` (node line `bus=`
  only; child names against `BOARD_EDDY_PROBE_CHILDREN`, each once; a
  printer-only child is refused "is a printer setting, not a board fact");
  `validate` checks at most one, the bus exists and is an `i2c-bus`.
  `eddy-probe` is a named type, so `based-on` replace and remove work. In
  the board hash the children are a canonical text (name, `key=value` as KDL
  prints the value); the field is left out of the serialization when empty,
  so every board without a probe keeps its hash. `source` (file, text,
  node; not serialized) feeds the one parser.
* `kiseki-config` (`eddy_probe.rs`): `from=` parsed with the `<device>:<x>`
  reference helper, exclusive with `sensor=`/`scl=`/`sda=`. The per-child
  match became `apply_child`; `merge_board_probe` runs at resolve (full load
  and firmware view): finds the device's board probe, sets the bus as
  `sensor="<device>:<bus>"`, then applies every board child whose name the
  printer node did not write, with a `Ctx` over the board file (diagnostics
  at the board's lines). Order does not matter: each child sets its own
  fields, so "board first, then printer replaces" is the same as "printer,
  then the board's missing ones". `chip` missing is checked after the merge.
  `eddy_probe::check_board_probes(&Board)` reads the board's children alone
  for `kiseki-cli board check`.
* `kiseki-fwbuild` (`board.rs`): the base layer gains
  `eddy-probe "<N>" from="main:<N>" { }` per board probe, unless a
  `--config-node` value has an `eddy-probe` node of its own (it supplies
  the probe, or overrides the board's children only when it is written
  `from="main:<N>"`: a same-named node without `from=` replaces the
  generated one and is refused for want of a bus, the refusal naming the
  `from=` form; `remove "eddy-probe" "<N>"` still removes the generated
  one). PROPOSED row in `docs/decisions.md`.
* `kiseki-cli board check` prints the probe and fails on a bad value.
* `btt-eddy-usb.board.kdl`: `eddy-probe "LDC" bus="LDC"` with `chip`
  (0x2A, #213), `reference-clock` (user-stated), `i2c-khz 400` and
  `i2c-internal-pull-ups #false` (external pull-ups fitted, #217). So
  `cargo build-fw btt-eddy-usb --board` now builds 400 kHz / external (it
  built the RP2040 image's default 100 kHz / internal before).
  `ender3-eddy-usb-hwtest.kdl` uses `from="eddy:LDC"` and overrides the bus
  mode to 100 kHz / internal until ksk-ekpa is fixed (same options as the
  image flashed before, but a new build hash: the board hash folds in the
  probe node, `0x6292c50c8b8ecf28` -> `0xbc3f0b21d5f5e158`, so the bench
  board needs one reflash, test 245; the SKR, EBB36 and H723 hashes did not
  move).
* Not fixed here: ksk-ekpa. The hash still folds 400 / external as
  defaults, so the board-mode Eddy USB image (400 / external) reports the
  same hash as a direct `fw/` build with no options (100 / internal) and as
  a board-mode build with the probe removed. The tool and the host agree on
  the hash; only the device's `Bus` refusal at probe configuration tells
  the images apart. ksk-i5di (bus mode at run time) removes the two options
  and with them the collision; fixing ksk-ekpa earlier is a separate change
  to `canonical_value`.

## ksk-i5di as built (2026-12-02)

The probe bus's clock and pull-ups left the image (user decision
2026-12-02): `i2c-khz` and `i2c-internal-pull-ups` are no longer children
of an `eddy-probe` (board or printer; refused with a pointer to the bus)
and no longer build options. They are `speed-khz` and `internal-pull-ups`
on the `i2c-bus` (board file, or a printer `i2c-bus` on pins or
`from="<device>:<board bus>"` overriding child by child), applied by the
device at run time. Board mode takes `--config-node 'i2c-bus "b" ...'`
and `'eddy-probe "p" bus="b" {}'`; the `sensor=`/`scl=`/`sda=` forms on
`eddy-probe` are gone (PROPOSED). Where sections 2 and 3 above show
`i2c-khz` or `eddy-probe ... scl=`, this note wins. Every bus-setting
variant now gives one image and one hash (ksk-ekpa).
