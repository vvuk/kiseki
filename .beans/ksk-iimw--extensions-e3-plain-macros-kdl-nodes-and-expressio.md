---
# ksk-iimw
title: 'Extensions 1: dispatch table and extended G-code macros (PA tower as a macro)'
status: todo
type: task
priority: normal
created_at: 2026-12-04T05:36:06Z
updated_at: 2026-12-04T05:58:33Z
parent: ksk-u9b3
---

Slice 1 of docs/extensions-proposal.md section 10 (about 2000 lines). Macro files with MACRO/PARAM/ENDMACRO, {} expressions (typed, checked at load), printer.* state names, IF/ELSEIF/ELSE/ENDIF, FOR/WHILE with bounds, LET, ECHO/ABORT/PROGRESS, line-by-line evaluation through the caller's Interpreter, dispatch table (Builtin, Macro), job.start {run}. Done when PA_TOWER runs as a macro under the daemon on the simulator as one lookahead run per layer, with cancel/pause mid-loop and load-error tests. Design: docs/extensions-proposal.md section 4. Needs no sessions.
