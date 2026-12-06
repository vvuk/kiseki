# Handoff: ksk-mxnz, chip-suffixed device ids (branch `chip-suffix`)

## What is built

Identical boards share one image: the config names the full id and marks
the link, the image carries only the prefix and a flag, each board appends
its chip suffix at start.

- **Config** (`kiseki-config`): `link ... id="trident-ebb36-1c5d"
  id-suffix="chip"`. `LinkConfig::chip_suffix`. Load errors (with the line):
  value other than `chip`; no `id=`; `id=` not `<prefix>-xxxx` (lowercase hex);
  prefix too long (over 15, reported next to the generic "longer than 20").
  `firmware_options::derive` sets `device-id "<prefix>"` and
  `device-id-suffix "chip"`. The host transport keeps the full id, so
  bring-up, lookup and the identity check compare the full id unchanged.
- **Build options** (`kiseki-board`): new `OptionKey::DeviceIdSuffix`
  (`KISEKI_DEVICE_ID_SUFFIX`, `device-id-suffix`), not in the build hash
  (like `device-id`). `build_options::device_id_spec` is the one check both
  firmware build scripts use (suffix only `chip`, needs the id, prefix
  <= 15). `kiseki-board` now depends on `kiseki-proto` (no default features;
  both build scripts had it already).
- **Proto** (`identity.rs`, functions only, no wire change):
  `chip_suffix(uid_hash)`, `chip_suffix_of_katapult_uuid`,
  `chip_suffixed_id(prefix, uid_hash)`, `split_chip_suffixed_id`,
  `CHIP_SUFFIX_PREFIX_MAX` (15), `NO_CHIP_SUFFIX` (`none`).
- **Firmware** (fw-stm32, fw-rp): build scripts emit
  `DEVICE_ID_CHIP_SUFFIX`; `device_id()` returns
  `chip_suffixed_id(prefix, uid_hash(uid))` when set. USB serial, identify and
  the CAN discovery key all take that one id (they all call `device_id()`).
- **Flash** (`kiseki-flash`, `kiseki-fwbuild`): `Target::chip_suffix`
  (`FlashFacts::chip_suffix`). `chip_suffix_mismatch` refuses the wrong board
  before anything is touched: in `check_known` (every method, after the state
  read, from its `uid_hash`), and at the CAN plan for `--katapult-uuid` (its
  first 4 hex digits). `--print` adds a `device id` line (and with
  `--katapult-uuid` the id that board comes back as).
- **Twin detection**: `kiseki_host::can_discovery::chip_suffix_twin_hint`
  appended to the duplicate-id warning (discovery) and the bring-up refusal
  (`devices::resolve_can`).
- **Sim**: `SimConfig::chip_suffix`, `SimConfig::reported_device_id`,
  `kiseki_sim::sim_uid_for_chip_suffix` (searches `sim-uid-<i>-<n>` for a UID
  with the configured suffix, ~65k hashes); the simulated printer runs a
  chip-suffixed device with prefix + flag + such a UID.
- **kiseki-device identify**: `Katapult CAN UUID 1c5d71fffcd7 (chip suffix 1c5d)`.
- **Trident config**: `device "tool"` link `id="trident-ebb36-1c5d"
  id-suffix="chip"`; toolhead 1 not declared; main stays `trident-manta`.

Suffix check against the user's example: `uid_hash` low bytes
`1c 5d 71 ff fc d7` -> `katapult_can_uuid` = `1c5d71fffcd7` ->
`chip_suffix` = `1c5d` (proto test `chip_suffix_is_the_katapult_uuid_prefix`;
also `7572a3173ee8` -> `7572`). It is the UUID's first two bytes as printed,
not the low 16 bits as a number (that would be `5d1c`).

## Deviations from the brief

None in substance. `kiseki-device devices` does not show the UUID; the docs
point at `kiseki-device ... identify` (which now prints the suffix) and at
Katapult's own UUID list.

## Choices for the user

1. Spelling `id-suffix="chip"` on the link; build option `device-id-suffix
   "chip"` / `KISEKI_DEVICE_ID_SUFFIX=chip` (the only value).
2. A chip without a unique id (`uid_hash` 0) reports `<prefix>-none`: not hex,
   so no config can name it as chip-suffixed, the board stays reachable and
   visible under that name; the link is not refused and nothing faults.
3. The suffix flag is not in the build hash (as `device-id` is not): a
   chip-suffixed image and a plain-id image of the same prefix have the same
   hash; the host's id check tells them apart.
4. A too-long prefix in the config gets two errors (the generic "longer than
   20" and the suffix-specific "prefix at most 15").
5. The flash refusal text names both ways out: flash the board whose UUID
   starts with the config's suffix, or rename the config to this board's id.
6. Board mode is the documented way to flash an undeclared toolhead with the
   same image (verified: same build hash as the config's `tool`,
   0xdff0651322b01d1d).
7. Duplicate full ids: refused at bring-up (as before), with the collision
   explained; no automatic fallback.

## Tests (new)

- proto: `chip_suffix_is_the_katapult_uuid_prefix`, `split_chip_suffixed_ids`
- board: `device_id_spec_checks_the_prefix_and_the_suffix`; option count and
  hash-exclusion tests updated
- config: `chip_suffixed_link_ids` (accepts, derives prefix + flag, 8 refusals)
- fwbuild: `chip_suffixed_devices_share_one_image` (two devices -> identical
  options file and build hash; flash target/`--print`; board mode);
  `board_mode_hash_is_the_equivalent_configs_expected_hash` now uses the
  suffixed Trident tool
- flash: `chip_suffixed_image_comes_back_under_the_full_id`,
  `chip_suffix_of_another_board_is_refused_before_anything_is_touched`,
  `katapult_uuid_must_give_the_configured_chip_suffix`
- machine (sim, virtual time):
  `chip_suffixed_toolheads_share_one_image_and_are_found_by_their_full_ids`
  (same hash, bring-up, homing over CAN), `simulated_chip_suffix_follows_the_uid`,
  `duplicate_chip_suffixed_id_on_the_bus_is_refused_clearly`. Every existing
  test using the Trident config now runs its tool chip-suffixed.

## Check results

- `cargo test-quick`: 1764 passed, 26 skipped (before the last small edits);
  after them kiseki-flash/config/device/fwbuild: 395 passed, 4 skipped;
  `--test identity` 10 passed
- `cargo test --workspace --doc`: ok
- `cargo clippy --workspace --all-targets`: clean; `cargo fmt --check`: ok
- thumbv6m build of proto/motion-eval/link/fw-core: ok
- build-fw resolve blocks and flash-plan block: all OK; `cargo build-fw
  configs/printers/trident-manta-ebb36.kdl --device tool`: builds
- firmware block (every image, tick-code guard, clippy per family, fmt,
  fw-support tests 237 passed): ok. Extra: RP2040 image with
  `KISEKI_DEVICE_ID=eddy KISEKI_DEVICE_ID_SUFFIX=chip` builds; a 16-character
  prefix fails the build with the prefix message.
- Not run (not my gate): Miri, `cargo test-gate`, web block (nothing in web/).

## Untested

Everything on hardware: hwtest 274 (ksk-afs2, blocked by 236, 237, 238).

## Commit

See the reply (bookmark `chip-suffix`).

## Fix round (review-chip-suffix.md)

Rebased onto `main` bd56ca36 first, then onto d744ab20 (beans only; no conflicts; the H7 Katapult change and
this branch touch different code).

1. Decision: `docs/decisions.md` device-id section, one bullet (user,
   2026-12-05): chip-suffixed ids (first 4 hex of the Katapult CAN UUID), one
   image per prefix, the config names the full id with the suffix flag,
   duplicates refused at bring-up.
2. `-none`: `kiseki_proto::identity::uid_hash_is_informative(h)` is false for
   `h == 0` and for the `uid_hash` of every all-0x00 / all-0xFF id of 1..=16
   bytes (a const table); `chip_suffix` returns `None` for those, so the
   firmware (STM32 and RP2040, both through `chip_suffixed_id`), the
   simulator, the flash checks and `kiseki-device identify` agree. An RP2040
   whose flash unique id cannot be read keeps zeros, so it reports `-none`.
   `uid_hash` itself, the wire and `SCHEMA_HASH` are unchanged (the rule lives
   in the suffix only, so the Katapult UUID derivation is untouched). Docs:
   config.md, protocol.md, firmware-build-proposal.md, fw/README.md, user
   guide page 3. Tests: proto `uninformative_uid_gives_no_chip_suffix`, flash
   `a_chip_id_of_zeros_gives_none_and_is_refused`, sim e2e (item 4, `none`
   case).
3. Unknown state: probe-rs path (`flow.rs`): with nothing reported over the
   link and a chip-suffixed target, the UID is read through the probe and
   `chip_suffix_mismatch` refuses before writing; a failed read is said
   ("CHIP SUFFIX NOT CHECKED") and the run goes on to the existing
   identity confirmation. Katapult over USB, board already in Katapult
   (`--port`): a notice says the suffix is checked only at the come-back;
   `come_back` now fails at once with "WRONG BOARD FLASHED: the board just
   written came back as `<prefix>-xxxx` (chip suffix xxxx), not ... ; <name>
   itself was not flashed" when a same-prefix id appears on this board's USB
   path; without a USB path the timeout message names such an id as a
   possible wrong board. `--print`'s device-id line says where the suffix is
   checked first and where only at the come-back. Tests:
   `chip_suffix_is_checked_through_the_probe_when_the_state_is_unknown`
   (refused unwritten / right chip flashed / read failure -> timeout names
   the board), `already_in_katapult_chip_suffix_is_checked_at_the_come_back`
   (wrong suffix, `-none`, right board, `--print` text).
4. Sim negative e2e: `SimOptions::chip_suffix` (per device: the suffix the
   simulated chip gives, or `none`); test
   `chip_suffixed_board_with_another_suffix_is_not_bound`: config
   `corexy-tool-1c5d`, chip `7572` (and `none`): bring-up fails "no device
   with id `corexy-tool-1c5d` on the bus (found: corexy-tool-7572, ...)".

Notes: 7 done (uppercase suffix gets "write the chip suffix in lowercase"
with the lowercase id; config test). 8 done (RP2040 start-up log says how the
id was formed). 5 and 6 not acted on (5: USB duplicate serials, pre-existing,
bean-worthy if wanted; 6: the handoff's choice 3, for the user).

Choices for the user (new): a failed probe UID read with a chip-suffixed
target and unknown state warns and continues to the identity confirmation
rather than refusing; all-0x00/0xFF ids count as "no UID" for the suffix only
(not for `uid_hash`/the Katapult UUID).

Checks (final state): `cargo test-quick` 1769 passed, 26 skipped; doc-tests
ok; clippy clean; fmt ok; thumbv6m build ok; build-fw resolve, config and
flash-plan blocks ok; `cargo build-fw ... trident-manta-ebb36.kdl --device
tool` builds; firmware block (every image, both tick-code checks, clippy per
family/profile, fmt, uf2, fw-support 237 passed) ok. Not run: Miri,
test-gate, web block.
