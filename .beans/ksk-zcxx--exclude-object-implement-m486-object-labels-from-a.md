---
# ksk-zcxx
title: 'Exclude object: implement M486 object labels from a slicer sample file'
status: draft
type: task
priority: normal
created_at: 2026-12-06T20:32:31Z
updated_at: 2026-12-07T00:06:28Z
---

Decision 2 of docs/exclude-object-proposal.md (user, 2026-12-06): M486 files stay refused (unknown command) for now; implement M486 later from a user-supplied sample file (PrusaSlicer or OrcaSlicer, Marlin/RRF flavour, labels on), since no slicer source read documents its parameters. Clean-room: syntax only from the sample and slicer docs, never from a firmware's docs.

- [ ] obtain a sample file from the user
- [ ] design the mapping onto the object table (proposal section 3)
- [ ] implement and test on the simulator

Follow-up of ksk-nqp5 (exclude object, completed 2026-12-06); detached from it so it stays open.
