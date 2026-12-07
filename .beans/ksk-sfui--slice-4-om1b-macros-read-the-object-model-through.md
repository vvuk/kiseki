---
# ksk-sfui
title: 'Slice 4 OM1b: macros read the object model through its schema'
status: in-progress
type: task
priority: normal
created_at: 2026-12-07T05:07:23Z
updated_at: 2026-12-07T18:36:00Z
parent: ksk-htax
blocked_by:
    - ksk-sg3o
---

docs/api-object-model-proposal.md sections 7.3-7.5, 7.7 (OM1b). Generic printer.<id>.<path> resolution over the kinds' schema (kiseki-config depends on kiseki-api), macro reads through the per-kind builders, ObjectSource from kiseki-printer for daemon objects, printer.ext.* resolved at run time, the rule test generated from the types. Scope depends on choice 7.6 (3). About 700 lines.


Round 3: covers printer.toolheads.t<n>.* and printer.toolhead.*; the rule test of proposal 7.8 (also toolhead == toolheads.t0, old names' load errors, singleton ids and collection words disjoint). Scope: every field of every object (choice 7.7 (2), DECIDED (a) 2026-12-06). About 750 lines.
