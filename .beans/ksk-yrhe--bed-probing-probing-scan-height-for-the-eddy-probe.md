---
# ksk-yrhe
title: 'Bed probing: probing { scan-height } for the eddy probe; no load-time height check without z-tilt/bed-mesh'
status: in-progress
type: task
created_at: 2026-12-07T02:18:10Z
updated_at: 2026-12-07T02:18:10Z
parent: ksk-ppoi
---

User decision 2026-12-06, follow-up to ksk-k2ic.

- [ ] scan-height setting (eddy meaning), lift switch only; conflicts and wrong-kind refusals
- [ ] default for scan-height that the default calibration accepts
- [ ] eddy path uses scan-height everywhere (travel, readings, window rule, clearance, position-max, messages)
- [ ] migrate eddy configs and test configs
- [ ] remove load-time window check for an eddy printer without z-tilt or bed-mesh
- [ ] tests
- [ ] docs, beans (qu3e, dscn, yieg, hwtests 289-291, a23a note)
