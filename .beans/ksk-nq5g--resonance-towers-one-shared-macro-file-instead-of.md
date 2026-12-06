---
# ksk-nq5g
title: 'Resonance towers: one shared macro file instead of two identical blocks'
status: draft
type: task
created_at: 2026-12-06T23:46:48Z
updated_at: 2026-12-06T23:46:48Z
parent: ksk-2xzs
---

The ringing tower macros (ksk-di85) are one block of identical text at the end of configs/printers/ender3-skr-mini-eddy.kdl and trident-manta-ebb36.kdl, kept equal by a test (crates/kiseki-gcode/tests/resonance_towers.rs both_printers_carry_the_same_tower_block). An include "macros/resonance-towers.kdl" was tried and works for loading, but about 110 tests in kiseki-config (config, firmware), kiseki-machine (mesh, periph, sensorless, ztilt), kiseki-gcode (mesh), kiseki-printer (gaps) and kiseki-fwbuild (elf: deployed tree, loose config) copy a printer config's text into a temporary directory and load it there without include dirs, so the include does not resolve. To share: give those helpers include_dirs = configs/printers (and copy the macros directory in the fwbuild deployed-tree tests), then replace the blocks by the include. Also decide whether a printer config copied alone out of the repository should keep working (an include makes it need the macro file beside it).
