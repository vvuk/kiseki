---
# ksk-v79r
title: 'Device identity: unique id from chip UID, in USB identifier and early identify; CAN devices addressed by id, node ids discovered at host start'
status: completed
type: feature
priority: normal
created_at: 2026-11-27T07:06:00Z
updated_at: 2026-12-02T12:00:00Z
---

User decision 2026-11-26. (1) Each device has a unique id derived from the chip id, with an explicit override possible when compiling the firmware. (2) This id appears in the USB identifier (serial string, so /dev/serial/by-id shows it) and is returned by an early identify command. (3) The host sends this identify to every CAN device at start. (4) CAN devices in the printer config are specified by this identifier, NOT by node id; the node-id to device-id mapping is figured out on every host start. (5) USB devices may still be given by port path (accepted). Open design points to settle in implementation: how CAN node ids are assigned/discovered on a bus before identities are known (enumeration/arbitration scheme), id format and length, and whether USB devices can also be found by id.

## Summary of Changes

- Device id (kiseki-proto `identity`): 1..=20 of `a-z 0-9 -`; default 12
  base-32 chars (no `ilou`) = top 60 bits of FNV-1a-64+SplitMix64 of the
  MCU UID; firmware override `KISEKI_DEVICE_ID` (validated in build.rs).
  fw-core trait `DeviceIdentity` (defaults; STM32 BoardHal gives the UID
  and override); the STM32 firmware's USB serial number is the device id.
- Stable identify: key 0x01 `kiseki/identify` -> `Identity { protocol_version,
  schema_hash, board_hash, device_id, firmware }`, frozen and append-only;
  `DeviceInfo` moved to `kiseki/describe` (0x15). Host checks the stable
  part first and names the device in `SchemaMismatch`/`VersionMismatch`.
  Schema hash now 0x321e9418cf5fc44c (no PROTOCOL_VERSION bump, by decision).
- CAN: id map + discovery codec and device state machine
  (kiseki-link `can_discovery`), fw-core `can_node::CanNode`, in-memory
  multi-node bus (kiseki-link `membus`), sim `spawn_can`, host
  `kiseki_host::can_discovery::{discover, scan, scan_keep}`: FORGET_ALL,
  nibble-wise prefix search with replies on 16 ids carrying only a query
  echo (collision-safe), ASSIGN by 48-bit key, rounds until the root query
  is silent, stable identify per node; warnings for other hosts, shared
  keys, duplicate ids, >64 devices.
- Config: `link "can" interface= id=`, `link "usb" id=` (found under
  /dev/serial/by-id, closes blt-ftxm) or `path=` [+ `id=` to check];
  `node-id=` refused. Machine: discovery per interface at bring-up
  (`open_links_report`, `devices.rs`), absent/duplicate configured id is an
  error, extras are notes; `IdMismatch` check at connect. Sim printer
  `SimOptions::can_bus` (CAN devices on one simulated bus).
- CLI `devices [--by-id-dir] [--can IF] [--sim-bus N]`, `--can IF --id ID`;
  `kiseki-sim --id`, CAN discovery mode by default.
- Tests: id validation/derivation/golden value, identity prefix, codec and
  device state machine, membus, discovery with 0/1/2/30 devices (shared
  11- and 6-nibble prefixes, extremes, seeded random), reset mid-session,
  host restart with stale assignments, duplicate ids, identical keys,
  another host, hot-plug, config parsing/errors, machine bring-up of the
  CoreXY example with two CAN devices on one bus + USB, homing over CAN,
  id mismatch, absent and extra devices, CLI scan.
- Docs: protocol.md (stable identify, device id, CAN id map, discovery
  with worked example, timing, situations), config.md, decisions.md,
  host-architecture.md, board-definition.md, fw/README.md,
  hardware-test-queue.md #44, #45.
- Follow-ups: ksk-11xe (CAN firmware side), ksk-bzol (re-assign on
  recover), ksk-xmio (hot-plug into a running session), ksk-crab (virtual
  time for the bus tests).

## Round 2 (2026-11-27)

- Rebased onto the virtual-time main; the in-memory CAN bus and every
  discovery test run in virtual time (ksk-crab).
- User decision: passive scan + explicit reset. QUERY scope flag
  (unassigned/all); PROBE by key answers on 0x700+N / 0x740 (node id in the
  identifier); TWIN by key on nonce-nibble ids; READ_ID by key on 0x7E2 so a
  passive scan shows unassigned devices' ids; RESET only at bring-up (after
  a 150 ms guard, refused if the bus is in use unless forced) and on
  `devices --reset`. No assignment reuse (bean ksk-xav1).
- Review: duplicate keys are a hard error (never assigned; bring-up fails);
  retries, repeats and rounds with loss/latency injection on the virtual
  bus, timeouts from bit rate; frozen surface documented with golden-byte
  tests; prefix-tolerant identity decoding with optional extensions; every
  CAN CLI path discovers by id (`--can-fixed-ids` debug only); duplicate
  `id=` is a config error; USB listing by name (`--usb-details` opens
  ports), read_dir errors reported; golden vectors and frozen derivation.

## Round 3 (2026-11-27)

Second review: discovery never counts as host traffic (identity by key
from the state-free `Device::identity`); device-side reset guard with busy
answers, bounded wait, force; reset verified with an "assigned" query;
disjoint reply ids per command, id map without 0x7F0..0x7FF; frozen CAN
discovery subset with golden bytes; identity reply bit-deterministic and
carrying its key; twin check only before assignment; one tree walk
(another only after a loss indicator); bit rate 1 Mbit/s default,
`link "can" bitrate=`, `KISEKI_CAN_BITRATE`; SocketCAN receive filters;
`--sim` puts CAN devices on the simulated bus (CoreXY smoke test).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 049 (ksk-71pu, todo)
- hwtest 050 (ksk-9xbc, todo)
