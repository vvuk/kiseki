---
# ksk-pk44
title: 'Macro bodies: brace escapes and computed command words'
status: completed
type: feature
priority: normal
created_at: 2026-12-04T19:23:40Z
updated_at: 2026-12-04T19:23:46Z
---

User decisions 2026-12-04: {{ and }} literal braces in every template place, lone } a load error, one scanner; a computed command word makes a macro-syntax line at load and run time.

## Summary of Changes

- `kiseki_config::macros::braces`: one scanner for template text. `{{`/`}}` are literal braces; a lone `}` ("`}` without an opening `{`; write `}}` for a literal `}`") and an unclosed `{` are load errors; the first `}` outside a string literal closes an expression. Used by `lex_line`, `template`, `quote::split_words_template` (call args, LET), `sole_expr` (IF/ELSEIF/WHILE), PROGRESS, LET values and string `param default`s. The old exemptions (lone `}` in quoted values / quoted LET was text) are removed.
- Computed command words: a word holding an expression (not one letter + one expression like `G{n}`, which is a classic line) makes the line a macro-syntax line at load (`StepKind::Computed`); at run time `MacroRun` calls the macro it names (depth limit 8) or yields `Yield::MacroLine`, parsed by the new `parse_macro_line` (comments outside quotes). Previously such lines were a load error and `G{n}` was refused as unknown command `G`.
- Tests: braces.rs unit tests; config load tests (escapes, errors, defaults, computed-line load errors); gcode e2e `brace_escapes_echo_and_nest`, `computed_command_words`.
- Docs: `docs/user/12-macros.md`, `docs/config.md`, `docs/extensions-proposal.md`.

## Fix round (review of 2d66502b)

- Substituted values are never re-read as syntax: an expression outside quotes on a `KEY=VALUE` line (call, extended command, computed line) is `Part::Bare`; a rendered value with whitespace, `;`, `(`, `)`, `*` or `"` is refused at run time ("... quote it"). A computed call and the same call written out now agree for every value (test `computed_and_literal_calls_agree`). Before, `{c} T={v}` with `v="a;b"` passed `a`; now both forms refuse unquoted, and quoted passes `a;b`. `{c}` rendering to text with a space (`G4 P1`) is now refused too.
- Classic or computed is decided on the word after an `N` line number and before a comment (`G{n};c`, `G{n}(c)` classic; `N10 {"SAY"} T=1` calls SAY); a classic `G{n}` line is lexed without quotes, as at run time; `ECHO{x}`/`IF{c}` are the control word; a computed word rendering to a control word is an unsupported command (documented).
- Column of a computed line's argument error points after the word.
- User decisions 2026-12-04: a quoted value is a string. Quoted `LET` values and string `default`s are templates (`Expr::Concat`, parts rendered as ECHO renders them); `LET n="{x}"`, `LET n="5"` are strings (`LET n="5"` was already a string). A quoted value for a number/bool macro parameter refuses the call (load error for a body call); a quoted value for a number key of a built-in extended command (`SET_PRESSURE_ADVANCE ADVANCE="0.05"`, SET_FAN SPEED, SET_LED channels, SET_VELOCITY_LIMIT, SET_GCODE_OFFSET, FORCE_MOVE) is an error; name keys (FAN, LED, AXIS, TYPE) take quotes. Before, `N="5"` converted like `N=5`. A string default is kept untrimmed (`" {{ "` is ` { `). A number/bool default mixing text is a load error.
- Behaviour change for existing configs (from the main commit): a `}` in a quoted body value or a string default such as `"a{b"` is now a load error.

## Fix round 2 (review of 02f88f97)

- An unquoted `{expr}` that starts a word on a `KEY=VALUE` line (`{c} {v}`, `{k}=5`) is refused when its value holds `=`; inside a `KEY=VALUE` word (`T={v}`) `=` is still passed. Literal and computed lines refuse the same.
- Any substituted value holding a control character (line break, CR, tab, other ASCII control) is refused at run time on every line (classic, calls, `ECHO`/`ABORT`/`PROGRESS` text included), so a yielded line never holds a line break. Other classic-line substitution is unchanged (text inserted as written); documented in `docs/user/12-macros.md`.
- A computed command word rendering to `ECHO` works like the written-out word: the rendered rest of the line is the text, as written (a quoted value keeps its quotes and escapes; no second brace scan). `ABORT` and `PROGRESS` are treated the same way (the coordinator's choice, not confirmed by the user). A word rendering to `LET`, `IF`, `ELSEIF`, `ELSE`, `WHILE` or `END` (any case) is refused at run time naming the word ("a computed command word cannot be `IF`; control lines must be written out"). Test `computed_echo_abort_progress_and_control_words`; `classic_and_computed_words_at_run_time` updated (`{c} hi` with c="ECHO" now echoes).
