---
# ksk-tmuz
title: G28 failure unhomes every axis and clears their G-code state
status: completed
type: task
priority: normal
created_at: 2026-12-07T00:51:15Z
updated_at: 2026-12-07T01:11:24Z
---

User decision 2026-12-06: a fault during G28 (any kind of failure) should unhome all axes, like STALLGUARD_TUNE. Machine::home unhomes every axis on any failure after motion started; the G-code layer clears the G92 offset, applied offset and z-hop of each axis the command unhomed (shared helper with STALLGUARD_TUNE). A refusal before anything moves changes nothing.


## Summary of Changes

- `Machine::home` (kiseki-machine): once anything of the call moved, any failure leaves every axis unhomed (also an axis the call had just homed and axes it did not name). A later axis refused after an earlier one moved becomes a `Homing` error ("after an earlier axis of this homing had moved: every axis is unhomed"). New `Machine::home_moved` also reports whether anything moved; `Inner::home_axis` takes a `moved` out-flag. Z tilt's re-home of Z keeps its own failure handling.
- G-code: `Interpreter::clear_unhomed` is the one rule for G28 and `STALLGUARD_TUNE`: clear G92 offset, applied offset and (Z) z-hop of each axis the command unhomed; a named axis also when it was unhomed before, unless nothing moved.
- Tests: `crates/kiseki-machine/tests/g28_unhome.rs` (12), `crates/kiseki-gcode/tests/gcode.rs` `failed_g28_*` (2), `refused_g28_keeps_every_offset`; three eddy-probe tests updated to the new rule (clock refusal after the xy move, later-step clock refusal, plain home at the corner).
- Docs: host-architecture "Homing" and "Faults", eddy-probe.md, dev 08 test map, user 07 G28 row, decisions.md row (user, 2026-12-06). No hwtest needed: host-only logic, no hardware-dependent claim.
- Review fix round: a fault counts as motion in `Inner::home_axis` (an abort or link loss cutting an approach before it reported back now clears the offsets of every named axis, as a device halt did); G-code tests `g28_*_clears_every_offset` (abort, link loss, device halt) and `moved` asserted in the machine fault tests. A bare `G28` refused at Z on an eddy printer homing in place (no `xy-position`) now names `G28 X Y`, the move, then `G28 Z` (`coil_check`, `eddy_probe_coil_outside_after_xy`); user 06, 07, eddy-probe.md and the Ender eddy config comment updated. host-architecture "Homing" and the `home_moved` doc list the pre-motion errors that unhome the axis being homed and the two rare cases counted as motion on the safe side.
