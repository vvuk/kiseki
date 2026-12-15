# K-775 fix round

Worked in `ltrktqrn` itself (the workspace update had left a divergent
stale copy; abandoned it, edited the rebased commit). `k735` untouched.

## Findings

1. major: the `options-file` regenerate command is now `cargo fw options-file
   fw/rust-analyzer.options.kdl --test-config fw/test-configs/<x>.kdl` in
   `fw/rust-analyzer.toml`, `fw/README.md`, user 04, dev 11 (`options-file PATH`)
   and in `rust_analyzer_view_is_current` (asserted string and hint).
2. major: `KISEKI_BUILD_OPTIONS` -> `KISEKI_FW_BUILD_OPTIONS` in fw/README, dev 11
   (also the stale "or from the environment variables below"; the option table is
   now headed "option"). "Refused" claims about the per-option variables now
   say "no longer read (ignored); only `KISEKI_FW_*` is refused" in fw/README,
   development.md, hardware-test-queue.md, user 04, dev 12, bench.md,
   implementer.md. Deleted the `config_spelling` sentence. Not touched:
   `docs/*-proposal.md` (history/as-built) and the measured-history table.
3. major: lookup documented in user 06 ("Which printer config": order, empty
   values, XDG file must exist, `$KISEKI_CONFIG` as given, relative paths, the
   note line); linked from 04, 07, config.md; user 10 corrected.
4. major: `--config <file>` for test configs -> `--test-config` (development.md x2,
   fw/README, dev 12, user 04 debug-run). Old `<board> --board` and positional
   spellings fixed in the kiseki-config error (`cargo fw build --board <board-id>`),
   code docs, hardware-test-queue.md, the three config comments, and the
   `cargo fw build <printer config> --device` hints of host/machine/device
   (now `--config <printer config>`; tests that pin them updated). The
   tests' own old-spelling lines go through the translator and are unchanged.
5. minor: `ks-fw <cmd> <word> --board` (and `--board` with no value after a
   subcommand) is refused in `refuse_former` naming `ks-fw <cmd> --board <word>`.
6. minor: the stray-positional hint suggests `--board` (`.board.kdl` or a word
   without `.kdl`), `--test-config` (a file that holds `test-build`), else
   `--config`; with a flag already naming the input: "unexpected argument".
7. minor: decisions.md: two entries of 2026-12-14 added, the two lines that
   contradicted them corrected.
8. minor: an explicit empty `--config` is an error: `find_config(Some(""))`
   errs; clap `value_parser` refuses it in ks-printer and ks-device (ks-fw
   already did).
9. note: a relative `XDG_CONFIG_HOME` is ignored (falls to `$HOME/.config`); test.
10. note: ks-printer prints the "using printer config ... (from ...)" note.
11. note: check-fw-config.sh matches `set $KISEKI_CONFIG`.
12. note: `elf.rs` (both helpers) and the binary helper in `tool.rs` unset
    `KISEKI_CONFIG` and point `XDG_CONFIG_HOME` at nothing. The other
    spawning tests all pass `--config`. Translator left as is (acceptable per
    the review).
13. note: no change (user decision); finding 2's docs cover it.

## New tests
`lookup.rs`: `a_relative_xdg_config_home_is_ignored`, `an_empty_flag_is_an_error_not_the_lookup`;
`tool.rs` `what_to_build_is_named_by_a_flag` (old `<board> --board` spelling, hint
per word kind, flag already given, empty `--config`); ks-printer
`an_empty_config_flag_is_refused`; ks-device `recorded_profiles_need_config_and_gcode`
(empty `--config`).

## Checks
- `scripts/check-host.sh`: all passed; test-quick 1m 50s, total 1m 58s. An
  earlier full run (4m 47s, machine loaded) had one failure unrelated to this
  work, `kiseki-moonraker::front_end the_shim_reports_the_daemon_going_away_and_coming_back`;
  it passed alone (1.2 s) and in the later runs. The two other failures there
  were my tests (fixed).
- `scripts/check-fw-config.sh`: all passed, 19 s.
- `check-fw.sh` not run: no `fw/` build input changed (only fw/README.md and
  rust-analyzer.toml).

Not done: nothing skipped. The user-visible choice: ks-printer now prints the
lookup note to stderr (note 10).
