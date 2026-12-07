---
# ksk-tumg
title: 'Slice 4 OM0: macro state names renamed to the object model''s names'
status: completed
type: task
priority: normal
created_at: 2026-12-07T05:07:22Z
updated_at: 2026-12-07T07:06:16Z
parent: ksk-htax
---

docs/api-object-model-proposal.md sections 7.2, 7.6, 9 (OM0). Unblocked: the user decided the choices of section 7.7 (all (a)) on 2026-12-06. Superseded list of round 2: printer.position/now.position/homed -> printer.toolhead.position/live_position/homed, printer.state -> printer.machine.state, printer.job.state printing -> running (and the real job state for console macros). Old names: load error naming the new one, no aliases. Touches kiseki-config (resolver, StateRef), kiseki-gcode (StateView, job state word), configs/printers (trident-manta-ebb36, ender3-skr-mini-eddy), docs/user/09-macros.md, tests. About 250 lines.


Round 3 (2026-12-06; rule A DECIDED: same names wherever possible, exceptions only with a stated reason; multi-toolhead shape). The rename list is now that of the proposal section 7.2: printer.position/now.position/homed -> printer.toolhead.position/live_position/homed (active toolhead); printer.state -> printer.machine.state; printer.toolhead.velocity/accel/square_corner_velocity -> printer.motion.*; printer.last_move.cruise -> printer.motion.last_move.cruise; printer.config.extruder.filament_diameter/nozzle_diameter -> printer.toolhead.* (read at evaluation, not folded); printer.job.state printing -> running (choice 1, DECIDED (a) 2026-12-06). About 40 config lines in the two shipped configs. Old names: load error naming the new one, no aliases. About 300 lines.

## Summary of Changes

OM0 built as in `docs/api-object-model-proposal.md` section 7.2 (as-built note under section 9):

- `kiseki-config` macro resolver: `printer.toolhead.position.<x|y|z|e>`, `.live_position.<x|y|z>`, `.homed.<x|y|z>`, `.filament_diameter`, `.nozzle_diameter`; `printer.machine.state`; `printer.motion.<velocity|accel|square_corner_velocity>`, `printer.motion.last_move.cruise`. `StateRef` variants renamed (`LivePosition`, `Extruder`, `MachineState`, `Motion`). Old names are a load error naming the new one ("`printer.homed.z` is now `printer.toolhead.homed.z`"), no aliases.
- Extruder diameters read at evaluation from `Machine::config` (still refused at load without an `extruder` node).
- `printer.job.state`: `JobState::word` gives the model's words (`running`, `paused`, ...), also used by the daemon's `JobStatus.state` (one source); job and console macros read the job's live state at each step; `none` outside a job. `JobState`'s `Display` (`printing`) unchanged.
- Shipped configs (`trident-manta-ebb36.kdl`, `ender3-skr-mini-eddy.kdl`) renamed; tests in kiseki-config (every new name with its type, every old name's error) and kiseki-gcode (console macro reads `running` then `paused`); docs: user/09-macros, config.md, extensions-proposal, resonance-measurement-proposal.
- `printer.toolheads.t0.*` left to OM1b (section 9). Parked: ksk-v3s9 (warn on a `"printing"` literal).
