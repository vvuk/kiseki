---
# ksk-mnd3
title: G18/G19 plane selection for arcs
status: todo
type: task
created_at: 2026-12-06T17:49:05Z
updated_at: 2026-12-06T17:49:05Z
parent: ksk-ppoi
---

Arcs (G2/G3, ksk-arnf) are XY only: G17 is accepted as a no-op, G18/G19 are refused (parse error: only the XY plane is supported) and K is refused. Add G18/G19 (XZ and YZ planes with I/K and J/K) if a slicer or user file needs them. Parked from ksk-arnf.
