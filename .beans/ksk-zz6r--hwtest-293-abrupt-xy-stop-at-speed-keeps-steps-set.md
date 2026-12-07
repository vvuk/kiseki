---
# ksk-zz6r
title: 'hwtest 293: abrupt X/Y stop at speed keeps steps (sets the keep-homed speed) (ksk-3mdo)'
status: todo
type: task
created_at: 2026-12-07T04:42:48Z
updated_at: 2026-12-07T04:42:48Z
parent: ksk-jnvq
blocked_by:
    - ksk-3mdo
---

Closes: the keep-homed speed of the eddy travel guard (KEEP_HOMED_SPEED, 50 mm/s, a constant until measured; decision 1 of docs/eddy-travel-guard-proposal.md): does an immediate stop of X/Y with no deceleration keep the microstep position at 50, 100, 150, 200 mm/s? No coil needed.
Implementation: ksk-3mdo
Equipment: Ender 3 (SKR Mini E3 V3.0) up to its 50 mm/s probing speed (raise kinematics max-velocity for this test only if the user agrees); the Trident (Manta M8P + EBB36) when it runs, up to 200 mm/s.
Setup: X Y homed; note the X and Y homing correction of a second G28 X Y as the baseline (expected within one microstep).
Do: for each speed v in 50, 100, 150, 200 mm/s (Ender: 50 only unless the limit is raised): start a long X/Y move at v (G0 across the bed, a diagonal for CoreXY) and halt it mid-cruise from a second client (kiseki/halt, or 'kiseki-cli halt'); recover (M999); home X Y and note the homing correction of each axis. Five times per speed.
Expected: the correction at each speed within one microstep of the baseline: steps kept. The highest speed with every correction within one microstep is the keep-homed speed; if it differs from 50 mm/s, change guard::KEEP_HOMED_SPEED (bean for the change).
