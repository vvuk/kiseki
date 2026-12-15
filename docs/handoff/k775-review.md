# K-775 review: --config / --board / --test-config, default lookup, KISEKI_FW_*

Reviewed: change `ltrktqrn` (commit 2c9ad0bf; during the review k735
was squashed and ltrktqrn rebased to 5150ff2f. `jj interdiff --from
2c9ad0bf --to 5150ff2f` is empty, so the findings hold. The test run below
ran on the 2c9ad0bf tree that is on disk; the workspace is now stale and I
did not update it).

Verdict: **fix round needed**. The code does what the issue asks, and the
checks I ran pass. The defects are in the callers and docs the issue says
to update. Some are commands that the tool now refuses: the documented
`options-file` regenerate command, and test configs passed as `--config`.
Some docs describe behaviour that no longer exists: the option variables
"refused", and `KISEKI_BUILD_OPTIONS`. The default lookup is not
documented in any doc.

Counts: blocker 0, major 4, minor 4, note 5.

Experiments were run against `target/debug/ks-fw` and `ks-printer`, built
from the branch, with `XDG_CONFIG_HOME` pointing into a scratch directory.
The outputs are quoted inline.

## Findings

### 1. major: the documented `options-file` regenerate command is the old spelling, now refused, and a test pins it

- `fw/rust-analyzer.toml:7`: `cargo fw options-file fw/test-configs/skr-i2c-exp1-4.kdl fw/rust-analyzer.options.kdl`
- `fw/README.md:561` (the same command), `fw/README.md:658` (`options-file INPUT PATH`),
  `docs/dev/11-build-system.md:43` (`options-file INPUT PATH`),
  `docs/user/04-building-firmware.md:272` (`cargo fw options-file <input> FILE`).
- `crates/kiseki-fwbuild/tests/testcfg.rs:463-470` (`rust_analyzer_view_is_current`)
  **asserts** that the toml contains the old two-positional form. It also
  prints that form as the "regenerate:" hint when the view is stale.

Evidence:
```
$ ks-fw options-file fw/test-configs/skr-i2c-exp1-4.kdl /tmp/o.kdl
options-file takes PATH only (`fw/test-configs/skr-i2c-exp1-4.kdl` and `/tmp/o.kdl` given): ...
$ ks-fw options-file /tmp/o.kdl --test-config fw/test-configs/skr-i2c-exp1-4.kdl   # works; output == fw/rust-analyzer.options.kdl
```
Fix direction: spell it `cargo fw options-file fw/rust-analyzer.options.kdl
--test-config fw/test-configs/<x>.kdl` in the toml comment, the README, user
04 and dev 11, and change the test's expected string and hint to match. The
test reads the test-config name from the toml's first comment line, so it
keeps working.

### 2. major: current-usage docs still name `KISEKI_BUILD_OPTIONS` and say the option variables are refused

Both are false now. The rename is complete in the code, scripts and
rust-analyzer.toml. In the docs these remain:

- `KISEKI_BUILD_OPTIONS` in current text: `fw/README.md:513` (section
  heading), `:517`, `:556`, `:712-713`, `:734`;
  `docs/dev/11-build-system.md:63` (mermaid node), `:140`, `:301`.
  `dev/11:140-141` also still says the options come "or from the environment
  variables below", which was already stale before this change.
- "the option variables are refused (naming their config node)":
  `fw/README.md:3`, `:526-531`, `:546-547` (this one names
  `OptionKey::config_spelling`, which this change deletes), `:733-736`;
  `docs/development.md:379`; `docs/hardware-test-queue.md:66-72`;
  `docs/user/04-building-firmware.md:255`; `.claude/agents/bench.md:18`;
  `.claude/agents/implementer.md:18` (not touched at all, although the
  handoff says it was); `docs/dev/12-status.md:205`.

Since K-775, `KISEKI_LINK=usb cargo fw ...` is silently ignored (verified:
`env KISEKI_LINK=usb ks-fw plan --board btt-ebb36-v1.2` plans `link "can"`
and gives no warning). The docs tell users and agents the opposite.

Fix direction: rename the variable in those places. Replace "refused,
naming its config node" with "no longer read (ignored); `KISEKI_FW_*` is
refused". Delete the README "A new option is a row ... `config_spelling`"
sentence. Leave the measured-history table at `fw/README.md:774-782` as it
is.

### 3. major: the default config lookup is not documented anywhere in docs/, and one user doc now contradicts it

`rg KISEKI_CONFIG docs fw/README.md` finds nothing outside the handoff
notes. The lookup appears only in `--help` text.
- `docs/user/10-talking-to-a-device.md:157`: "`--config` and `--gcode` have
  no defaults: they are required for the recorded profiles". This is false
  now for `--config`.
- `docs/user/06-running-kiseki.md:11-12, 64` and
  `docs/user/07-other-commands.md:11-14, 44` present `--config` as required.
  The handoff says user 06 was updated, but 06 is not in the commit (`jj
  diff --stat` lists no `06-running-kiseki.md`).
- `docs/user/04-building-firmware.md` does not say that `cargo fw build`
  without `--config` uses `$KISEKI_CONFIG` or the XDG file.

Fix direction: add one short section, in user 06 or 03, on the lookup
order, empty values, that the XDG file must exist while
`$KISEKI_CONFIG` is taken as given, and that relative paths resolve against
the working directory. Link it from 04, 07 and 10. Correct 10:157. Add a
line to `docs/config.md`.

### 4. major: bulk respelling put test configs behind `--config`, and some old spellings survived

The tool refuses a test config given as `--config` (`` `fw/test-configs/skr.kdl`
is a test config: use `--test-config ...` ``), so these documented commands
fail:
- `docs/development.md:197` and `:213`: `cargo fw build --config <file>` and
  `cargo fw plan --config <file>`, both about test configs.
- `fw/README.md:476`: `cargo fw plan --config <file>` "shows the checks it asks for (`test:`)".
- `docs/dev/12-status.md:205`: `cargo fw build --config <file>` for test configs.
- `docs/user/04-building-firmware.md:268`: `cargo fw debug-run --config <input>`.
  This works only for a printer config; the paragraph is about any input.

Old positional or bool `--board` spellings still in current text:
- `docs/hardware-test-queue.md:62`: "`<board> --board` plus the option flags".
- `crates/kiseki-config/src/lib.rs:2830`, a **user-facing error message**:
  "`socket-modules` is taken in board mode only (`cargo fw build <board> --board`)".
- Config comments that users copy: `configs/printers/sovol-zero.kdl:22`,
  `configs/printers/ender3-skr-mini-test-fixture.kdl:163`,
  `configs/boards/btt-eddy-usb.board.kdl:87`.
- Code docs: `crates/kiseki-config/src/firmware_options.rs:6`,
  `crates/kiseki-fwbuild/src/lib.rs:15`, `crates/kiseki-config/src/parse.rs:162`,
  `crates/kiseki-config/src/lib.rs:1798,1805` (bare `--board`).

Fix direction: use `--test-config` wherever the text is about test configs,
and `--board <id>` in the rest. Re-run the brief's greps with
`-e '[a-z0-9.>]+ --board\b'` and `-e '--config [^ ]*test-config'` as well.
The first grep in the brief misses `<board> --board`, because the line
starts with a placeholder.

### 5. minor: the most common old spelling, `ks-fw plan <board> --board`, gets a bare clap error, not the new spelling

```
$ ks-fw plan btt-skr-mini-e3-v3.0 --board
a value is required for '--board <FILE|ID>' but none was supplied
$ ks-fw plan btt-skr-mini-e3-v3.0 --board --config-node 'link "usb"'
a value is required for '--board <FILE|ID>' but none was supplied
```
The issue says "a leftover positional INPUT is refused with the new
spelling". Here clap fails first, because `--board` now takes a value, so
the `Stray` refusal never runs. `tool.rs` (`what_to_build_is_named_by_a_flag`)
pins the clap text. This form appears in many existing hwtest issues and
older notes.
Fix direction: in `refuse_former` (before clap), when `--board` is the last
word or the next word starts with `-`, and a bare positional word stands
anywhere, refuse with `` `ks-fw <cmd> --board <that word>` ``. Update the
test.

### 6. minor: the stray-positional message guesses badly, and is wrong when a flag already names the input

`stray_message` (`crates/kiseki-fwbuild/src/args.rs:753`) proposes `--config`
for anything not ending `.board.kdl`:
- For `ks-fw plan fw/test-configs/skr.kdl` it says "`--config` is the likely
  one". That is the one flag the tool then refuses for this file. The whole of
  `check-fw.sh`'s old usage was test configs.
- For `ks-fw plan btt-skr-mini-e3-v3.0` (a board id) it also says `--config`.
- For `ks-fw plan --config configs/printers/sovol-zero.kdl extra` it says
  "no positional INPUT any more ... `ks-fw plan --config extra`", although
  `--config` was already given.

Fix direction: guess `--test-config` when the file reads as a test config
(`testcfg::parse` already exists), and `--board` when the word has no `.kdl`
suffix. When a flag already named the input, say "unexpected argument `X`"
instead.

### 7. minor: `docs/decisions.md` does not record K-775's user decisions, and its current text contradicts them

Line ~395 says the `KISEKI_*` build variables are "removed and refused".
Line ~490 says `options-file INPUT PATH`. The issue records two user
decisions of 2026-12-14 (no positional INPUT; the `KISEKI_FW_*` prefix with
the per-option refusals dropped). Both constrain future work, which is
exactly what `decisions.md` is for. The handoff left it "as history", but
`decisions.md` is the current rules, not history.
Fix direction: add one entry for K-775 (both decisions, dated). Correct the
two lines, or mark them as superseded by K-775.

### 8. minor: an explicit empty `--config ""` silently falls through to `$KISEKI_CONFIG` or XDG in ks-printer and ks-device

`find_config` treats an empty flag as "not given"
(`crates/kiseki-config/src/lookup.rs:79`). In ks-printer, `--config` is a
`PathBuf` with no non-empty parser (`crates/kiseki-printer/src/cli.rs:65`),
and ks-device's `BenchArgs.config` is an `Option<String>` that `bench.rs`
maps "" to `None`. So `ks-printer serve --config "$UNSET_VAR"` starts the
daemon on whatever `$KISEKI_CONFIG` or `~/.config/kiseki/printer.kdl`
names. That is a different printer from the one the operator spelled, with
only the "Using config:" banner to show it. ks-fw refuses this
(`non_empty()`). Shown by reading the code, not run.
Fix direction: refuse an empty `--config` in clap in both programs, and
treat `Some("")` in `find_config` as an error, not as absence.

### 9. note: a relative `XDG_CONFIG_HOME` is used

The XDG base directory spec says to treat a relative path in these
variables as invalid and ignore it.
`env XDG_CONFIG_HOME=rel ks-printer check --sim` looks for
`rel/kiseki/printer.kdl`. Fix direction: in `xdg_config_file`, ignore a
non-absolute `XDG_CONFIG_HOME` (fall back to `$HOME/.config`), and test it.

### 10. note: ks-printer does not say where the config came from

ks-fw and ks-device print "using printer config X (from $KISEKI_CONFIG)".
ks-printer drops `ConfigPath.source` (`main.rs`, `parse`); its banner
prints only "Using config: X". That arguably meets "says which file it
used", but the three programs differ. Fix direction (optional): pass the
`note()` through and print it under the banner.

### 11. note: the lookup error and the loader error share the prefix "no printer config"

The lookup says "no printer config: give --config FILE, set
$KISEKI_CONFIG, ...". The loader says "no printer config /path". The new
`check-fw-config.sh` line `expect_refusal 'no printer config' env -u
KISEKI_CONFIG XDG_CONFIG_HOME=/nonexistent cargo fw plan ...` would pass on
either. Fix direction: match on `set $KISEKI_CONFIG`.

### 12. note: test translator (`crates/kiseki-fwbuild/tests/common/mod.rs`)

Acceptable. It does not hide coverage of the new spelling:
- Lines that already start with a flag pass through unchanged. The
  `same as:` round trip in `testcfg.rs` (`same_as()` -> `plan_argv`)
  therefore runs the tool's real new-spelling output through the real
  parser.
- The new tests (`what_to_build_is_named_by_a_flag`,
  `the_default_config_lookup`, `a_test_config_is_named_by_its_own_flag`,
  `environment_rules`) call `args::parse` directly with the new spelling.
- `check-fw-config.sh` and `check-fw.sh` drive the binary with the new
  spelling.

Weaknesses:
- The translator picks `--test-config` by reading the file. It is the old
  auto-detection moved into test code, so old-style lines in tests never
  exercise "the user picked the wrong flag".
- The binary helper `ks_fw` in `elf.rs` does not `env_remove("KISEKI_CONFIG")`
  or set `XDG_CONFIG_HOME`. A developer's own `$KISEKI_CONFIG` or
  `~/.config/kiseki/printer.kdl` can reach any line that names no input.
  ks-device's `transport.rs` and ks-printer's new `oneshot_bin` test
  isolate this; `elf.rs` should too.
- Finding 1's test pins the old spelling in a string the translator never
  sees.

Fix direction: isolate the environment in `elf.rs::ks_fw`. Optionally,
convert the translator-fed lines over time.

### 13. note: former option variables are now ignored with no word

This is per the user decision (2026-12-14), so it is not a defect. Since
docs (finding 2) still say "refused", someone who sets `KISEKI_LINK=usb`
from an old note gets a CAN image silently. Fixing finding 2 is enough. A
one-line notice would go against the decision, so I do not suggest it.

## What held up

- Exactly one of the three flags (clap `conflicts_with_all`, tested). An
  empty value is refused for all three. `--test-config` must be a `.kdl`
  file and must start with `test-build`. A test config given as `--config`
  is refused with the right flag. `--device`, `--board-dir` and `--set` with
  `--test-config` are refused as before.
- Positional refusals for build, plan, clippy, flash and debug-run.
  `options-file PATH` works (its output is identical to the checked-in
  rust-analyzer options).
- The `same as:` output (`--board ID`, `--config FILE`) parses back through
  the real parser. A `test-build config=` test config plans to the same hash
  as the direct command.
- Lookup order, empty `KISEKI_CONFIG`, empty or unset `XDG_CONFIG_HOME` ->
  `$HOME/.config`. The error names all three places, both with HOME set and
  with HOME unset.
- The lookup runs in ks-fw printer-config mode only: with `$KISEKI_CONFIG`
  set, `--board` plans the board. replay ignores `$KISEKI_CONFIG` and still
  refuses `--config`.
- ks-moonraker's config root: the daemon reports
  `std::fs::canonicalize(&o.config)` (`crates/kiseki-printer/src/main.rs:876`),
  so a relative `$KISEKI_CONFIG` reaches the shim as an absolute path. A
  missing file falls back to the relative path, as it did before K-775.
- `KISEKI_FW_*`: refused when set and non-empty, all named at once.
  `env_to_remove` strips them, empty ones included, before cargo runs. Other
  `KISEKI_*` variables (VCAN, CONFIG, LINK, the old BUILD_OPTIONS) pass,
  verified on the binary. No other `KISEKI_FW_*` name exists in the repo, so
  no current variable is newly refused.
- Removal of `refused_vars`, `refuse_var`, `env_name`, `config_spelling`,
  the env column of `REMOVED` and the per-option rerun lines is clean: no
  code references remain (only docs, finding 2). Both `build.rs` files,
  `rust-analyzer.toml`, `check-fw.sh` and `deploy.sh` use the new name and
  spelling.

## Not checked

- No `check-host.sh`, `check-fw.sh` or `check-fw-config.sh` run by me (the
  brief allows only the focused test-quick).
- `ks-device tick-bench` was not run end to end with the lookup (read only;
  its unit tests pass).
- Whether the `flash --elf` path, which also resolves the config through
  the lookup now, behaves well when no config is found (read only).

## Check run

`timeout 600 cargo test-quick -E 'package(kiseki-fwbuild) | package(kiseki-config) | package(kiseki-board) | package(kiseki-printer) | package(kiseki-device)'`
in `../kiseki-ws-k775` (tree of 2c9ad0bf): **822 passed, 3 skipped, 0
failed**; nextest 55.3 s, 56 s wall. Before it, `cargo build --bin ks-fw
--bin ks-printer` took 16 s.
