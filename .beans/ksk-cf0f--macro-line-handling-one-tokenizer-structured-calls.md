---
# ksk-cf0f
title: 'Macro line handling: one tokenizer, structured calls'
status: completed
type: task
priority: normal
created_at: 2026-12-04T20:24:52Z
updated_at: 2026-12-04T20:38:51Z
---

Restructure extended G-code macro line handling: one tokenizer for KEY=VALUE lines, body call/extended/computed lines compiled to structure, typed values handed to bind and the extended-command handlers; classic lines stay text.

## Summary of Changes

- `kiseki_config::macros::line` (new, replaces `quote.rs`): one lexer for
  `KEY=VALUE` lines: `head` (space, `N` line number, command word),
  `classify` (the one word classification), `atoms` (comments, run-time
  `*`, body braces, quoted values and escapes), `words`, `Arg`/`ArgValue`,
  `args_text` (for messages only), `text_line` for run-time lines.
- Bodies: call / extended / harmless / computed lines compile to
  `StepKind::Call(CallStep)` (word + one template per value); classic
  lines stay `StepKind::Command` text templates. Deleted `Part::Quoted`,
  `Part::Bare`, `StepKind::Computed`, `lex_line`, `word_toks`,
  `computed_word`, `classic_computed`, `skip_line_number` (two copies),
  `key_values*`, `call_args`, `quote::*`.
- Run time: values evaluated to typed `Arg`s and handed to
  `MacroDef::bind` or `kiseki_gcode::parse_call`; `Yield::MacroLine` and
  `parse_macro_line` replaced by `Yield::Command`; the extended-command
  handlers take `&[Arg]`; a computed word that is `ECHO`/`ABORT`/
  `PROGRESS` or a classic command takes the rest of the line as written
  (a text template, spacing kept), a macro or built-in the arguments.
- Behaviour: unquoted substituted values on `KEY=VALUE` lines are no
  longer refused for special characters; a bare word on a literal macro
  or built-in call is a load error (`SAY {x}`, `SET_FAN junk`, at the
  word); computed lines keep bare words with expressions; a computed
  word must expand to one word and is checked for that at load too
  (`{c}*`, `{c}=1` are load errors); one quoted-number message
  (`quoted_not_text`) showing the user's value only when it is itself
  accepted; leading `( )` comments are skipped before the word
  everywhere; a macro or built-in word glued to another character
  (`SET_FAN=1`, `SAY"x"`) is that command with refused arguments (was:
  unknown command for a built-in); a lone letter (`G 1`) is classic in
  bodies too; lex errors of built-ins name the command; control
  characters are refused in every substituted value (`substituted`),
  values handed to macros and built-ins included.
- Fix round (review of the branch): the above from "a bare word" on,
  plus `Macros::called_by` deleted; regression tests in
  `kiseki-config/tests/macros.rs` (`quote_load_errors`,
  `leading_comments_before_the_word`), `kiseki-gcode/tests/macros.rs`
  (`leading_comments_change_nothing`, `computed_lines_take_bare_words`,
  `one_quoted_number_message_and_named_lex_errors`) and
  `kiseki-printer/tests/macros.rs` (`gcode.batch`).
- Second fix round: a value substituted inside a quoted value of a computed
  line's text is escaped (`Part::QuotedExpr`; test
  `computed_line_text_escapes_values_in_quotes`); a stray `)` in or after a
  line number is dropped as on `main` (`kiseki-gcode` test
  `stray_paren_after_line_number`). Unknown command names now stop at `(`
  and `)` (intended).
- Docs: `docs/user/12-macros.md`, `docs/config.md`, as-built section in
  `docs/extensions-proposal.md`.
