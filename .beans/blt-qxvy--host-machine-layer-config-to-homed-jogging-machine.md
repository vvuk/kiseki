---
# blt-qxvy
title: 'Host machine layer: config to homed, jogging machine on the simulator'
status: completed
type: epic
priority: normal
created_at: 2026-11-27T02:00:58Z
updated_at: 2026-12-02T12:00:00Z
---

First vertical slice above bullet-host: printer config (KDL), machine bring-up and supervision, kinematics + single-move planner, homing on triggered moves, CLI/G-code front end, simulator printer from config. All proven on bullet-sim (no hardware).

## Summary of Changes
First host machine slice: bullet-kdl, bullet-config, bullet-machine (bring-up, supervision, clock service, kinematics, planner, homing, sim printer), bullet-gcode, bullet-cli --config. Follow-ups are child beans blt-uofd, blt-03eq, blt-hrs4, blt-0wj2, blt-ii22, blt-ftxm, blt-9vvg (plus blt-8pad, blt-spey).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 043 (ksk-kr7x, todo)
