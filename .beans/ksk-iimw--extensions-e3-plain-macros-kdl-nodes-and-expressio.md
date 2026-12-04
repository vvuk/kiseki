---
# ksk-iimw
title: 'Extensions 1: dispatch table and extended G-code macros (PA tower as a macro)'
status: completed
type: task
priority: normal
created_at: 2026-12-04T05:36:06Z
updated_at: 2026-12-04T06:31:11Z
parent: ksk-u9b3
---

Slice 1 of docs/extensions-proposal.md section 10. Design: section 4 (amended for the user's decisions of 2026-12-03); as built: "As built: slice 1" there; user guide docs/user/12-macros.md.

- [x] `gcode-macro` nodes in the printer config (name one constant, `macros::NODE`); `visible`/`group` front-end hints; `macros.list` API (KDL), body inline or `gcode file=`; errors at the body's real file/line/column
- [x] expression language: exact decimals (rust_decimal), bool, string; type check at load; printer.* names incl. config facts, queued vs now
- [x] control lines IF/ELSEIF/ELSE/END, WHILE/END (cap 100 000), LET (parameter form), ECHO, ABORT, PROGRESS; call depth 8; recursion refused at load
- [x] typed params with defaults (value or expression), min/max, unknown key refused; shared KEY=VALUE parser
- [x] dispatch: macro lines from files, console, batch, other macros; collisions with built-ins are load errors
- [x] modal state restored at macro end (ASSUMED), opt-out `restore-modes=#false`
- [x] pause/cancel/abort between lines, also in jobs and console
- [x] job.start {run}, PROGRESS as job progress; kiseki-cli print --run
- [x] PA_TOWER in configs/printers/ender3-skr-mini-eddy.kdl
- [x] tests (config, gcode, daemon, check mode)
- [x] docs, hwtest 258 (ksk-4i20)

Hardware: hwtest 258 (ksk-4i20).

## Summary of Changes

Extended G-code macros in the printer config (`gcode-macro` nodes, `visible`/`group` hints, `macros.list` read method): `crates/kiseki-config/src/macros/` (node parsing, lexer, expression parser/type checker, decimal numbers, compiler to steps), `crates/kiseki-gcode/src/macros.rs` (lazy evaluator yielding ordinary lines, modal restore, WHILE cap, call depth), dispatch in the interpreter, job runner and console; `job.start {run}` in kiseki-api/kiseki-printer, `kiseki-cli print --run`; web type updated. PA_TOWER shipped in the Ender eddy config. Deferred: string functions, console {} (beans), modal rule confirmation (bean).

Fix round (review of 2026-12-03): exactness of `/`, `%`, `sqrt` decided with exact integer arithmetic; rounded values written with at most 17 significant digits; one WHILE pass budget per macro run (nested loops share it); a console macro during a job looks at the job's cancel and the machine before every step, and every macro loop ends on a machine fault; definite assignment of locals, `*` outside `{}`, and duplicate call keys are load errors; console-word macro names warn; PA_TOWER gets a prime line and a hotend check; END=2 verified slowed, not refused.
