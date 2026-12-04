---
# ksk-ic5u
title: 'Macro calls: quoted parameter values; param required/description'
status: completed
type: task
priority: normal
created_at: 2026-12-04T18:52:45Z
updated_at: 2026-12-04T18:55:28Z
---

Quoted KEY="..." values with \" and \ escapes on macro calls and extended commands; param required=/description= carried through macros.list.

## Summary of Changes

- `kiseki_config::macros::quote`: a `"` right after `=` opens a quoted value on extended-command and macro lines; escapes `\"` and `\\` (others are errors); space, `;`, `(`, `*` are text inside. Classic G/M/T lines and ECHO/ABORT/PROGRESS text unchanged.
- `key_values`, `call_args` (now `Result`), `bind`, the built-in extended parsers (SET_PRESSURE_ADVANCE, SET_INPUT_SHAPER, SET_VELOCITY_LIMIT, SET_LED, SET_FAN, FORCE_MOVE, SET_GCODE_OFFSET) and `parse_line` honour quoting; unterminated quotes refuse the call before any line runs; `job.start {run}` checks at intake.
- Load time: `lex_line` and `template` quote-aware; `{expr}` inside quotes is `Part::Quoted`, escaped when rendered; expression and LET string literals take the same escapes.
- `param` gains `required=` (with `default` a load error; `required=#false` without `default` a load error) and `description=`; `macros.list` carries both (`kiseki-api`, web types, fixture). PA_TOWER params have descriptions.
- Docs: user macros page, G-code page, config.md, extensions proposal as built. Tests in kiseki-config (unit + load), kiseki-gcode e2e, kiseki-printer API.
- Review fix round: run-time splitting (`split_words`, `key_values`) treats braces as text, so a quoted value holding `{`/`}` (typed or substituted) arrives intact; load time uses `split_words_template`/`key_values_template` (a `{...}` is an expression, also inside quotes). A literal brace in a body quoted value is written `{"{"}`. `LET s="a } b"` is a literal; a `{` in a quoted LET value is a load error naming the `{"..."}` form. Lines whose command word is not a built-in (e.g. `EXCLUDE_OBJECT_*`) are stripped the classic way and skipped with a note, never failing on a quote. `K= "x"` / `K ="x"` say "no spaces around `=`". A stray `)` is dropped on extended lines as on classic ones. Changed: quoted-text `param` defaults now take escapes (an unknown `\` sequence is a load error).
