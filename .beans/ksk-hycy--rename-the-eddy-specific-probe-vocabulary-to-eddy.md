---
# ksk-hycy
title: Rename the eddy-specific 'probe' vocabulary to eddy-probe everywhere (config, wire, firmware, CLI, docs)
status: todo
type: task
priority: high
created_at: 2026-12-01T22:16:40Z
updated_at: 2026-12-01T22:16:40Z
---

User decision 2026-12-01: 'probe' is generic (a switch/klicky probe, a load-cell probe may exist); everything specific to the eddy-current probe is called eddy_probe (Rust identifiers), eddy-probe (KDL nodes, endpoint paths, file names), EddyProbe* (types); the chip driver is ldc1612. Scope, to be done as one mechanical branch right after the shared LDC1612 driver branch (ksk-clbl) lands: printer config node probe -> eddy-probe and its loader types; wire types ProbeConfig/ProbeReading/ProbeChipId/ProbeError and kiseki/probe/* endpoints and topics (SCHEMA_HASH changes; PROTOCOL_VERSION not bumped); fw-core's probe trigger and stop source names where they mean the eddy probe; build options KISEKI_PROBE, KISEKI_PROBE_KHZ, KISEKI_PROBE_PULLUPS -> KISEKI_EDDY_PROBE*; the calibration file <printer>.probe.kdl; CLI commands and words (probe, probe-calibrate, zjog session text); simulator chip and fault names; docs (docs/eddy-probe.md already named), hardware test queue, AGENTS.md check block lines, beans. What stays generic: probing settings shared by every probe kind (probing, probe-at-point, bed mesh and z-tilt use of 'a probe'), the switch probe. Decide and record how a printer with both an eddy probe and another probe names them. Pinned digests and board hashes that change must be re-recorded deliberately and listed.
