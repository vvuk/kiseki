---
# ksk-nbu7
title: 'force-move (any axis, unhomes, no budget) replaces eddy jog; simplified calibration page'
status: completed
type: feature
priority: high
created_at: 2026-12-03T04:08:47Z
updated_at: 2026-12-03T18:00:00Z
---

User request 2026-12-02, from the first calibration on hardware (session ksk-5ocr: Ender 3, SKR + Eddy USB). Getting an unhomed Z to the bed took ~74 mm: fourteen+ jogs of at most 5 mm and three budget resets.

## Decisions (user, 2026-12-02; supersede the earlier open questions)

- "jog" becomes **force-move**: a general machine command, not part of eddy calibration. Takes X/Y/Z distances (relative). Syntax follows the existing KEY=value convention: G-code `FORCE_MOVE X=-10 Y=5 Z=-5`, kiseki-cli machine `force-move x=-10 y=5`, daemon API method taking {x,y,z}, `kiseki-cli --daemon force-move z=-5`.
- Every axis that is force-moved becomes **unhomed**.
- **No jog budget, no per-move limit**, no direction check, no stale-jog rule tied to eddy: any value is accepted; the user is responsible for safety. Remove `calibrate { max-descent }` and the reset-jog machinery. (A safer budgeted variant may come later; not now.)
- Remove `eddy jog`, `eddy reset-jog`, `zjog`, and the eddy-session jog state.
- Eddy calibration becomes: put the sensor over the bed, start, `force-move z=...` until the nozzle just touches, accept; the calibration moves run.

## Web #/calibration: greatly simplified
- No Z direction verification; assume the config is right.
- Step 1: instructions "move the sensor over the bed", button "Start eddy sensor calibration".
- Step 2: Z move buttons in a grid, row 1: +0.05 +0.1 +0.25 +0.5 +1 +5 +10 +25; row 2: the negatives. Each click one force-move. Instruct: move the nozzle just down to the bed. Confirm button.
- Step 3: calibration runs, result shown.

## Todo
- [x] force-move in machine layer, G-code, kiseki-cli machine, daemon API + CLI (unhomes moved axes)
- [x] remove eddy jog / zjog / reset-jog / max-descent budget
- [x] simplified #/calibration page
- [x] docs (eddy-probe.md "User procedure", eddy-calibration-daemon-proposal.md, decisions.md, user guide) and hardware tests 95, 193, 239, 243 updated

## Summary of Changes

Branch `nbu7` (simulator only; hardware tests 95, 193, 239, 240, 243, 244 rewritten for force-move).

- Machine: `Machine::force_move([Option<f64>; 3])` (relative, homed or not, no limit/budget/direction check, every moved axis unhomed, 25 mm/s capped by config limits `FORCE_MOVE_SPEED` PROPOSED; X/Y still refused during an eddy calibration session). Removed `eddy_probe_jog`, `eddy_probe_jog_reset`, `JogBudget`, `MAX_JOG_MM`, the budget reset on Z homing.
- Config: `calibrate { max-descent }` removed (loader, Ender 3 configs, docs).
- G-code `FORCE_MOVE X= Y= Z=` (resets the G92 offset of moved axes; refused from the console during a print); `kiseki-cli machine force-move x=.. z=..`; `zjog` and `eddy-probe-calibrate reset-jog` removed.
- Daemon/API: `machine.force_move {x?,y?,z?}` (queued); removed `eddy.jog`, `eddy.reset-jog`, jog count, budget, the 1 s pickup rule, `ErrorCode::Stale`, the `hold_take` test hook; `eddy.accept {session}` refuses another session with `state`. `kiseki-cli --daemon force-move z=-5`; `eddy jog`/`reset-jog` removed.
- Web `#/calibration` rewritten: step 1 start, step 2 Z grid (+/-0.05..25) with Confirm/Abort, step 3 progress and result; no direction check, no budget, no stale handling.
- Docs: eddy-probe.md "User procedure", eddy-calibration-daemon-proposal.md (superseded note, section 16), decisions.md (new section, 14 rows marked SUPERSEDED), user guide 05/06/07/09, host-architecture, dev 08, AGENTS.md, hwtest beans 95, 96, 97, 191, 193, 194, 239, 240, 243, 244 and the Z session rule in the probe hwtest parent bean ksk-jnvq.
