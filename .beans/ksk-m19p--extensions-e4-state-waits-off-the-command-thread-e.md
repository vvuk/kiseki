---
# ksk-m19p
title: 'Extensions 4: state waits off the command thread, ext state, move handles'
status: todo
type: task
priority: normal
created_at: 2026-12-04T05:36:06Z
updated_at: 2026-12-04T05:58:33Z
parent: ksk-u9b3
blocked_by:
    - ksk-rxbo
---

Slice 4 of docs/extensions-proposal.md section 10 (about 1400 lines): wait.temperature, wait.state, ext.state.set, move handles with done and print times, Python PRINT_START as a test, web console lists macro and extension commands with help.

OM1b (docs/api-object-model-proposal.md section 7.6) defers here: when `ext.state` builds the `ext.<name>` objects, a schema declared by `ext.register` must have its type enforced, both in `objects.schema` and for a macro reading `printer.ext.<name>.<key>` (which OM1b resolves as an untyped string at evaluation).
