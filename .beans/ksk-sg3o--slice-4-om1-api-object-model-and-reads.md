---
# ksk-sg3o
title: 'Slice 4 OM1: API object model and reads'
status: in-progress
type: task
priority: normal
created_at: 2026-12-07T04:18:59Z
updated_at: 2026-12-07T17:49:28Z
parent: ksk-htax
blocked_by:
    - ksk-tumg
---

docs/api-object-model-proposal.md sections 3-6, 10 (decisions 1-6 DECIDED 2026-12-06; after OM0 ksk-tumg). Axes as named members; one builder function per kind; the look gains toolhead limits in force, shapers and the live G-code offset (kiseki-machine). Object types per kind in kiseki-api, Model built from the publisher's look, StateDoc as a view, objects.list/get/schema/subscribe/unsubscribe, topic objects with field deltas, diagnostics never push alone, console replay, seq on responses, started_wall, limits and max_target static fields, config name check, schema via schemars into the fixture (no stability attribute: decision 5 b), the weak macro rule test (every name the resolver accepts is a schema path of the same type; the full rule test is OM1b ksk-sfui). Crates: kiseki-api, kiseki-printer core, kiseki-machine, kiseki-config. About 1500 lines.

- [ ] object types and Model
- [ ] objects.* methods and objects topic
- [ ] schema and fixture
- [ ] virtual-time tests (consistency, ordering, diagnostics, generation)
- [ ] docs: proposal as built, daemon-proposal, user guide


Round 3: the model is shaped for several toolheads (proposal 3.2): collection toolheads.t<n> (t0 today, always active), singleton toolhead = view of the active one with id, active flag per toolhead, a full-values delta when the active one changes (tested on a synthetic two-toolhead status), machine-wide motion object (limits in force, last_move.cruise macro-only), reserved fields name and offset. About 1600 lines.
