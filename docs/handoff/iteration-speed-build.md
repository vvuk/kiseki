# Handoff: faster iteration (build, K-585)

Branch `iteration-speed-build`: the accepted proposal commit e7b6a77c and
one implementation commit on top (main at 7429d230). Not landed. Details
and figures: `docs/iteration-speed-proposal.md` "As built".

## What is built

- **Slice 1:** `[profile.dev] debug = "line-tables-only"` (test inherits);
  debugger opt-in documented in `docs/development.md` "Test speed"; the
  "`cargo test-quick -E 'package(x)'`, never `-p x`" rule in
  `docs/development.md` "Checks", `AGENTS.md`, implementer and fixer roles.
- **Slice 2:** `tests/integration/main.rs` (binary `integration`) in
  kiseki-machine, kiseki-gcode, kiseki-printer; the former files moved
  unchanged as modules (`mod common;` became `use crate::common;`).
  Separate still: machine `realtime`; printer `ownership`, `real_device`,
  `server`, `signal`, `devices`, `oneshot_bin`. `[[test]]` lists collapsed
  (`required-features = ["sim"]` on machine and gcode `integration`).
  `.config/nextest.toml` slow filter rewritten to
  `binary(integration) & test(=<module>::<test>)`; slow-test table, live
  docs and code comments naming moved files or `--test x` / `binary(x)`
  updated (handoffs and closed issues left as written). nextest-only
  stated in `docs/development.md` and `docs/decisions.md`.
- **Slice 3:** `scripts/checks-lib.sh` re-execs each check script once
  under `nice -n ${KISEKI_CHECK_NICE:-10}`; `landing-gate.sh` exports
  `KISEKI_CHECK_NICE=0`.
- **Slice 4:** `scripts/check-host.sh affected` with
  `scripts/affected-filter.sh` (`rdeps(=pkg)` from `jj diff --summary`
  against the fork point with `main`; prints what it chose).
- **Side finding:** client_bin's batch test and fwbuild's testcfg
  same-as test on the slow list.

## Acceptance: nextest list per profile

| profile | before | after merge | identical after name mapping | after the slow-list moves |
|---|---|---|---|---|
| default | 2495 | 2495 | yes | 2493 (exactly the two moved tests) |
| gate | 2524 | 2524 | yes | 2524 |
| realtime | 6 | 6 | yes | 6 |

Every test including ignored: 2536 before and after.

## Deviations

- `affected` treats documentation (`*.md` outside `crates/`, `.claude/`,
  `docs/` except `docs/user/examples/`) as selecting nothing, where the
  proposal said any path outside one crate selects everything; otherwise
  every branch would select everything. `docs/user/examples/` stays code:
  a kiseki-flash test reads the udev rule there.
- `check-fw-config.sh` and `check-miri.sh` are niced too when run alone
  (they share `checks-lib.sh`); the proposal named check-host, check-fw,
  check-web.
- `client_bin` measured 2.3 s warm in the gate run; its 30 s is the
  `cargo build -p kiseki-printer --features test-hooks` the test runs
  itself after an edit. Kept on the slow list as asked; K-587 filed.

## Choices for the user

- Binary name `integration` in all three crates; module names = former
  file names.
- `KISEKI_CHECK_NICE` (default 10, `0` off) and `KISEKI_AFFECTED_REV`
  (default `heads(::@ & ::main)`).
- `affected` with documentation only runs no test and no doc-test (user
  decision during the review); clippy, fmt and the no_std build still
  run. With no change at all it runs every test (builder's choice).
- `docs/decisions.md` got one bullet for the 2026-12-09 decisions
  (line tables, merged binaries and nextest only, niced checks, opt-in
  affected, no shared artefacts).

## Checks (load 9 to 18 throughout: other agents building)

- `scripts/check-host.sh`: all passed; cargo test-quick 2m 19s, clippy
  11 s, total 2m 39s.
- `scripts/check-fw-config.sh`: all passed, total 14 s.
- `cargo test-gate` (granted): 2524 passed, 18 skipped, 152 s. The first
  run's output was lost to a bad pipe on my side (it finished); this is
  the second run.
- Not run: `cargo test-realtime` (serial-step filters unchanged),
  check-fw (nothing in `fw/` changed), check-web, Miri.
- The affected helper was tested by hand on four main commits and with a
  stubbed `jj` (renames, cross-crate rename, unknown crate dir, Cargo.toml,
  web/, empty diff).

## Measured after (same method as the proposal)

Cold: 51 s wall (20.0 + 31.1), 604 CPU-s, `target/` 5.2 GB (before: 75 s /
835 CPU-s / 11 GB with line tables, 118 s / 1060 CPU-s / 23 GB full).
Edit then rebuild: kiseki-machine 4.2 s / 10 CPU-s, kiseki-proto 9.2 s /
26 CPU-s, kiseki-printer 1.8 s / 5 CPU-s (load 9 to 13).

## Fix round (review K-585)

- 1 (major): `affected-filter.sh` prints `none` for a documentation-only
  diff; `check-host.sh` then skips `cargo test-quick` and the doc-tests,
  says why, runs clippy, fmt and the no_std build, ends
  `test-quick (affected: none)`. No change at all still runs every test
  (choice for the user). Docs updated (proposal "As built" and
  "Deviation", `development.md`, `decisions.md`, this note).
- 2 (major): `docs/user/examples/*` selects every test; a guard in the
  helper greps `crates/` and `fw/kiseki-fw-support` for
  `include_str!`/`include_bytes!` of docs-like paths (other than
  `docs/user/examples/`) and selects every test if found. The proposal's
  false "checked" claim is corrected.
- 3 (minor): `development.md` "Test speed" now matches the code.
- 4 (minor): re-exec is `nice -n N "$BASH" "$0"` (works without a slash
  or exec bit); no `nice` on the path: one-line warning, runs un-niced;
  `KISEKI_CHECK_NICE` other than an integer 0..19: message, exit 2.
  `bash -x` still loses `-x` after the re-exec (accepted).
- 5 (minor): proposal sentence reworded; no guard added (all clauses
  checked to match today; a guard is cheap but out of scope).
- 6 (note): the `machine::` and `print::` example rows in
  `docs/dev/10-simulator-and-tests.md` now say `binary(integration)`;
  the `thermal::` examples in `development.md` are left (they select
  what is meant).
- 7 (note): `-p` kiseki-host/-link examples in `development.md` get a
  line saying why they stay; old test paths in older proposals are
  history, left.
- 8 (note): "(filter-named binaries stay separate)" removed from the
  decisions bullet; the docs-only decision added.
- 9 (note): no change; read a new `realtime` flake with niceness in mind.

Hand tests (`KISEKI_AFFECTED_REV=@-`, temporary working-copy edits):
docs only -> `none`, rc 0; `docs/user/examples/60-kiseki-rp2040.rules` +
docs -> every test; `kiseki-proto` + docs -> `rdeps(=kiseki-proto)`;
`configs/printers/arcs.gcode` -> every test; no change -> every test.
`check-host.sh affected` on a docs-only diff: all passed, 7 s, no test
step. Nice stub: args `'a b' '' '*'` intact at nice 10, exit 3 kept;
`cd scripts && bash x.sh` works; `KISEKI_CHECK_NICE=0` -> 0; `abc` and
`25` -> message, rc 2; nice missing -> warning, runs un-niced.
`scripts/check-host.sh`: all passed, test-quick 2m 08s, total 2m 12s.
