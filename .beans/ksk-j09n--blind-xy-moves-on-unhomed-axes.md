---
# ksk-j09n
title: Blind X/Y moves on unhomed axes
status: todo
type: feature
created_at: 2026-12-02T21:18:15Z
updated_at: 2026-12-02T21:18:15Z
---

User request 2026-12-02 (from the eddy calibration through the daemon decisions, ksk-ih46): a general way to move X and Y while they are not homed (for example to place the toolhead before homing or calibration). Needs a short design first for its bounds, by analogy with the guarded Z jog (docs/eddy-probe.md 'Approach bounds', MAX_JOG_MM, the jog budget): per-move limit, total budget, speed, how it is reset, which clients may use it. Not part of eddy calibration (X/Y stays refused during a calibration session, docs/eddy-calibration-daemon-proposal.md).
