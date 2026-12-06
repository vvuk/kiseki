---
# ksk-gezd
title: Skew correction for the XY, XZ and YZ planes
status: todo
type: feature
created_at: 2026-12-06T17:35:05Z
updated_at: 2026-12-06T17:35:05Z
---

Feature-parity gap found 2026-12-06 (no bean existed). A printer whose axes are not square prints parallelograms. Correct it in the host by a linear shear of the commanded position, with factors computed from the measured diagonals and side of a printed calibration part, per plane (XY first; XZ and YZ after).

- [ ] design: where the transform sits (with the mesh correction, before kinematics), limits check on the transformed position, homing and probing positions
- [ ] config node and a command to set/clear at run time; factors from measured lengths
- [ ] simulator tests
- [ ] docs/host-architecture.md, user guide
- [ ] hwtest bean
