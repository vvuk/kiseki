---
# ksk-qu3g
title: 'Driver table slice 4: docs sweep and hwtests'
status: todo
type: task
priority: normal
created_at: 2026-12-09T04:40:46Z
updated_at: 2026-12-09T18:04:34Z
parent: ksk-upb1
blocked_by:
    - ksk-bg41
    - ksk-d7w0
---

docs/driver-table-proposal.md slice 4.

- [ ] remaining older text listed at the top of the proposal rewritten; status chapter; proposal as-built notes
- [ ] open hwtest beans using driver attach rewritten to build the image from the config or board mode with socket-modules: 122 (ksk-sh90), 329 (ksk-hxy4), 330 (ksk-zuok), 339 (ksk-2bth), 340 (ksk-ccvm), 341 (ksk-5d5q), 355 (ksk-uc8a), 149 (ksk-samf)
- [ ] new hwtests (next free numbers, naming ksk-upb1): a Manta socket motor refused before setup; the Sovol Z line refused before setup; comm-pin-idle states on a logic probe

Note (ksk-bg41): the two gated-from-boot hwtests were created with slice 3: 357 (ksk-2mu5, Manta socket modules) and 358 (ksk-99tw, Sovol Z line); the comm-pin-idle one is 2b's 356 (ksk-ymtq). Each attach-using hwtest above carries a note that attach is gone.
