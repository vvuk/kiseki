---
# ksk-hycy
title: Rename the eddy-specific 'probe' vocabulary to eddy-probe everywhere (config, wire, firmware, CLI, docs)
status: completed
type: task
priority: high
created_at: 2026-12-01T22:16:40Z
updated_at: 2026-12-01T22:16:40Z
---

User decision 2026-12-01: 'probe' is generic (a switch/klicky probe, a load-cell probe may exist); everything specific to the eddy-current probe is called eddy_probe (Rust identifiers), eddy-probe (KDL nodes, endpoint paths, file names), EddyProbe* (types); the chip driver is ldc1612. Scope, to be done as one mechanical branch right after the shared LDC1612 driver branch (ksk-clbl) lands: printer config node probe -> eddy-probe and its loader types; wire types ProbeConfig/ProbeReading/ProbeChipId/ProbeError and kiseki/probe/* endpoints and topics (SCHEMA_HASH changes; PROTOCOL_VERSION not bumped); fw-core's probe trigger and stop source names where they mean the eddy probe; build options KISEKI_PROBE, KISEKI_PROBE_KHZ, KISEKI_PROBE_PULLUPS -> KISEKI_EDDY_PROBE*; the calibration file <printer>.probe.kdl; CLI commands and words (probe, probe-calibrate, zjog session text); simulator chip and fault names; docs (docs/eddy-probe.md already named), hardware test queue, AGENTS.md check block lines, beans. What stays generic: probing settings shared by every probe kind (probing, probe-at-point, bed mesh and z-tilt use of 'a probe'), the switch probe. Decide and record how a printer with both an eddy probe and another probe names them. Pinned digests and board hashes that change must be re-recorded deliberately and listed.


## Summary of Changes

Everything specific to the eddy-current probe now says eddy-probe: config node `eddy-probe` and `endstop eddy-probe=` (the old spellings get a "renamed" diagnostic), calibration file `<printer>.eddy-probe.kdl`, CLI commands `eddy-probe` and `eddy-probe-calibrate`, wire types `EddyProbe*` and paths `kiseki/eddy-probe/*` (SCHEMA_HASH 0x757188522a86c5f3 -> 0x7c7f84c36bb6558d, PROTOCOL_VERSION not bumped), fw-core and simulator names, build options `KISEKI_EDDY_PROBE`, `KISEKI_EDDY_PROBE_KHZ`, `KISEKI_EDDY_PROBE_PULLUPS`, module and file names, docs, hardware test queue commands, AGENTS.md. Generic probe vocabulary (probing, probe-offset, probe-speed, probe-at, z-tilt/mesh prose, switch probe, board `Probe`/`Z-PROBE` headers, CAN discovery PROBE, streamer position probes) is unchanged. decisions.md: naming row done with the list of renames; PROPOSED row on two probe kinds on one printer; follow-up bean ksk-a23a (choose the mesh/z-tilt probe independently of the Z homing endstop).
