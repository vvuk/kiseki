---
# ksk-tumg
title: 'Slice 4 OM0: macro state names renamed to the object model''s names'
status: todo
type: task
priority: normal
created_at: 2026-12-07T05:07:22Z
updated_at: 2026-12-07T06:41:21Z
parent: ksk-htax
---

docs/api-object-model-proposal.md sections 7.2, 7.6, 9 (OM0). Unblocked: the user decided the choices of section 7.7 (all (a)) on 2026-12-06. Superseded list of round 2: printer.position/now.position/homed -> printer.toolhead.position/live_position/homed, printer.state -> printer.machine.state, printer.job.state printing -> running (and the real job state for console macros). Old names: load error naming the new one, no aliases. Touches kiseki-config (resolver, StateRef), kiseki-gcode (StateView, job state word), configs/printers (trident-manta-ebb36, ender3-skr-mini-eddy), docs/user/09-macros.md, tests. About 250 lines.


Round 3 (2026-12-06; rule A DECIDED: same names wherever possible, exceptions only with a stated reason; multi-toolhead shape). The rename list is now that of the proposal section 7.2: printer.position/now.position/homed -> printer.toolhead.position/live_position/homed (active toolhead); printer.state -> printer.machine.state; printer.toolhead.velocity/accel/square_corner_velocity -> printer.motion.*; printer.last_move.cruise -> printer.motion.last_move.cruise; printer.config.extruder.filament_diameter/nozzle_diameter -> printer.toolhead.* (read at evaluation, not folded); printer.job.state printing -> running (choice 1, DECIDED (a) 2026-12-06). About 40 config lines in the two shipped configs. Old names: load error naming the new one, no aliases. About 300 lines.
