---
# ksk-dj9w
title: 'Sensorless homing on CoreXY: OR of both motors'' DIAG'
status: draft
type: feature
created_at: 2026-11-28T08:13:47Z
updated_at: 2026-11-28T08:13:47Z
---

Today one DIAG input per axis triggers (either CoreXY motor sees an X or Y stall). An OR of A and B DIAG needs a trigger condition over two inputs (wire change, SCHEMA_HASH). Only if hardware shows one DIAG is unreliable. Follow-up of blt-mupm.
