# Faster iteration: the build and test cycle (proposal)

Status: ACCEPTED 2026-12-09: the user took every recommendation below
and asked for slices 1 to 4 to be built as one slice. BUILT 2026-12-09
(all four slices and the slow-list side finding; "As built" at the end).
Tracking: Lific K-585 (build), K-586 (firmware warm rebuilds, deferred).

## What this is

Ways to make an agent's edit, build and test loop cheaper, both alone and
with 4 or 5 agents building at once on one 16-core machine, without
cutting test quality. Every test that runs today still runs at the same
point of the workflow: `cargo test-quick` in the everyday checks,
`cargo test-gate` and the serial step at the landing gate. The one opt-in
exception (slice 4) is marked as a decision.

What it is not: no change to the opt-level overrides (user decision
2026-12-01), to the test profiles' contents, to the release or firmware
profiles, or to the linker (mold, just landed).

## 1. Measured baseline

Measured 2026-12-09 on the development machine (16 logical CPUs, 27 GB
RAM, 10 GB swap already in use, ext4 root, rustc/cargo 1.99.1, mold),
each in this workspace's own `target/` subdirectories. Other agents
were building at the same time. The 1-minute load average is given with
each figure. Wall times above load 30 are rough and are not compared with
each other. CPU seconds (user + sys of the whole cargo process tree) are
the steadier figure.

### 1.1 Where the build goes

| fact | value |
|---|---|
| integration test binaries (`tests/*.rs`) | 145: kiseki-machine 48, kiseki-printer 30, kiseki-gcode 19, kiseki-host 18, kiseki-config 9, kiseki-fwbuild 5, kiseki-flash 4, three each in kiseki-link, kiseki-monitor, kiseki-thermal; one each in api, cli, motion-eval |
| plus lib unit-test binaries and bins | 180 executables in `target/debug/deps` after `cargo nextest run --workspace --no-run`, 142 of them over 50 MB |
| `target/` after a cold test build | 23 GB: `deps` 18 GB (executables 17.95 GB, rlibs 0.67 GB), `incremental` 4.6 GB |
| debug sections in the executables | 15.7 of 17.95 GB (87 %) |
| one kiseki-machine test binary | 128 MB, of which `.text` 7 MB; `.debug_info` 40 MB, `.debug_str` 35 MB, `.debug_loc` 21 MB |
| units rebuilt after touching `kiseki-machine/src/lib.rs` | 110 (kiseki-machine tests 50, printer 33, gcode 21, cli 2, device 1, three libs) |
| `kiseki-machine/tests/common/mod.rs` | 239 lines, compiled into 43 binaries |
| main checkout's `target/` | 126 GB; this workspace reached 35 GB of `target/debug` after mixing `-p` and `--workspace` builds |

### 1.2 Cold build of the test-quick artefacts

`cargo build --workspace --lib`, then `cargo nextest run --workspace
--no-run` (same split for each variant):

| variant | wall | CPU | `target/` | load |
|---|---|---|---|---|
| today: `debug = true` (full) | 24.6 + 93.4 = 118 s | 1060 CPU-s | 23 GB | 7 → 46 |
| `debug = "line-tables-only"` | 21.4 + 53.2 = 75 s | 835 CPU-s | 11 GB | 43 → 29 |
| `split-debuginfo = "unpacked"`, full debug | 30.0 + 118.8 = 149 s | 1141 CPU-s | 11 GB | 55 → 54 |

A cold build with full debug info under heavier load (40 to 97) took
187 to 240 s of wall time.

### 1.3 Incremental: one edit, then the workspace test build

The edit appends a `pub const` to the crate's `lib.rs`, so the crate's
interface changes and every dependent recompiles. Then
`cargo nextest run --workspace --no-run` runs.

| edited crate | full debug: wall / CPU | line tables: wall / CPU | split, unpacked: wall | load |
|---|---|---|---|---|
| kiseki-proto (low) | 35 to 60 s / 47 to 51 CPU-s | 14 to 16 s / 50 CPU-s | 23 s | 45 to 67 |
| kiseki-machine (mid) | 42 to 48 s / 30 CPU-s | 7 to 9 s / 33 CPU-s | 19 to 22 s | 40 to 53 |
| kiseki-printer (leaf) | 11.4 s / 11 CPU-s | 5.1 s / 11 CPU-s | (not measured) | 72 to 78 |

Every edit costs about the same CPU with either debug level, but full
debug info costs 3 to 6 times the wall time. The cause is I/O: every
relinked test binary is rewritten whole, so an edit to kiseki-proto
rewrites about 18 GB of executables. Linking itself is no longer the cost
(mold, 0.11 s for one large link). The brief's 15 to 53 s for a touched
kiseki-machine is this effect.

### 1.4 The everyday check's other steps (warm, low load 8 to 25)

| step | wall |
|---|---|
| `cargo test --workspace --doc` (21 fenced blocks; edition 2024 merges them) | 7 s first, 2.3 s after |
| `cargo clippy --workspace --all-targets` | 12 s first in a target, 2 s after an edit to kiseki-machine |
| `cargo fmt --check` | 1.5 s |
| no_std cross-build of the four device crates, cold | 5 s |

These steps are not worth optimising.

### 1.5 The test run

Run per crate with line tables, load 7 to 21. The everyday run as a
whole took 174 s (from the brief), about 2487 tests.

| part | wall | tests |
|---|---|---|
| kiseki-machine | 46 s | 585 |
| kiseki-printer | 37 s | 289 |
| kiseki-gcode | 24 s | 283 |
| the other 20 crates | 48 s | 1330 |
| of which the `realtime` test group (one at a time) | 50.5 s run alone | 63 |

The test run takes the same time with either debug level: kiseki-machine,
314 tests, 270 to 290 user CPU-s and about 130 sys CPU-s each way. It is
also unchanged when those tests are one binary instead of 48 (§2.2).
Tests over 10 s in the everyday run, by the existing slow-list rule:
`kiseki-cli::client_bin commands_batch_skip_dwell_console_and_exit_codes`
(30 s) and `kiseki-fwbuild::testcfg every_test_config_is_its_same_as_command`
(11.6 s). They are not moved here; see §6.

### 1.6 Firmware (`scripts/check-fw.sh`, normal set)

| run | wall |
|---|---|
| cold, 15 images plus fw-support tests | 2 m 30 s, `fw/target` 4.1 GB |
| warm, nothing changed | 69 s |
| the same image twice | 0.2 s the second time |
| alternating images (skr, skr-timed, skr) | 4.1 to 4.3 s each |

All images share one target directory, and each image's build-script
inputs differ, so switching images relinks the final crate with fat LTO
every time.

### 1.7 Not measured cleanly

- Cold and incremental wall times under the real 4-to-5-agent load
  (load 40 to 97): too noisy to compare, so the CPU column is used.
- The whole-workspace effect of test consolidation (§2.2): measured on
  kiseki-machine only; the workspace figure is an extrapolation.
- Peak memory with several agents. One agent's relink burst raised used
  memory by 2.3 GB, and the largest single process was 0.4 GB.
- Cranelift (nightly only; §2.8).

## 2. Candidates

Each has a verdict: **adopt** (a slice), **opt-in** (a decision) or
**reject**, with the measurement behind it.

### 2.1 Debug info: `debug = "line-tables-only"` in dev and test: adopt (slice 1)

- Gain: about 21 % less cold CPU, 36 % less cold wall, 52 % less disk;
  edits that relink many binaries are 3 to 6 times faster (§1.2, §1.3).
- Quality: tests are unchanged. A panic shows the same
  `panicked at file:line:col`, and backtraces keep a file:line for every
  frame. Frame names are shorter (generic arguments and impl paths are
  shown in a short form); checked with a test panicking through an
  iterator closure. Lost: local variables and types in a debugger. A
  debugger session sets `CARGO_PROFILE_DEV_DEBUG=true` (and
  `CARGO_PROFILE_TEST_DEBUG=true`). This rebuilds the tree once, so a
  separate `--target-dir` is advised.
- Alternatives:
  - `split-debuginfo = "unpacked"` keeps full debug info in `.dwo` files
    and has the same 11 GB, but costs more CPU cold and is 2 to 3 times
    slower than line tables on an edit (§1.2, §1.3).
  - `debug = 0` loses file:line in backtraces: reject.
  - `strip`: the same loss: reject.
- Cost: one `[profile.dev]` line in `Cargo.toml` plus documentation.

### 2.2 One integration-test binary per large crate: adopt (slice 2)

Prototype: the 48 kiseki-machine `tests/*.rs` files as modules of one
`tests/allp/main.rs` (`mod common;` once). Measured with line tables at
load 14 to 20, after building the library.

| measure | 48 binaries | 1 binary |
|---|---|---|
| cold compile of the tests | 17 s, 220 CPU-s | 16 s, 90 CPU-s |
| executables on disk | 2.32 GB (5.8 GB with full debug) | 71 MB (194 MB with full debug) |
| library edit, then rebuild the tests | 4.8 s, 11 CPU-s | 2.7 s, 1.8 CPU-s |
| edit one test file, then rebuild | 1.0 s, 3 CPU-s | 4.0 s, 31 CPU-s |
| nextest run, 314 tests | about 410 CPU-s, wall 33 to 56 s (noise) | about 424 CPU-s, wall 53 s |

- Gain: 59 % less CPU and 97 % less disk for that crate's test build. One
  link instead of 48. With kiseki-gcode (19) and kiseki-printer (30) as
  well, 97 of 145 binaries become 3. The workspace estimate is a third to
  a half of the cold test-build CPU (unmeasured).
- Cost: editing one test file recompiles the whole test crate (25 k lines
  in kiseki-machine): about 3 s more wall per edit there.
- Isolation is unchanged under nextest, which still runs every test in
  its own process. Plain `cargo test` would now run all of a crate's
  integration tests as threads of one process. Tests that install panic
  hooks, change the environment or hold process-global state (41
  `static`, `OnceLock`, `set_hook`, `set_var` or `current_dir` sites
  across the three crates' tests) could then interfere. The project
  already runs tests through nextest only (`cargo test-*` aliases, the
  scripts). Slice 2 states this in `docs/development.md`.
- Filters: `binary(thermal) & test(=x)` becomes
  `binary(<all>) & test(=thermal::x)` in all three profiles of
  `.config/nextest.toml`, the `realtime` test-group override and the
  slow-test table of `docs/development.md`. Binaries that are a filter
  unit of their own stay separate test targets: kiseki-machine
  `realtime`, kiseki-printer `real_device` and `ownership`, and the
  realtime-group binaries (`server`, `signal`, `devices`, `oneshot_bin`).
  This keeps those filters and the group untouched. Only the bulk is
  merged.
- `required-features`: 38 kiseki-machine and 10 kiseki-gcode `[[test]]`
  entries need `sim`. The merged target is one `[[test]]` with
  `required-features = ["sim"]`. The 10 kiseki-machine files that do not
  need `sim` then also build only with it. `sim` is always on in a
  workspace build (kiseki-printer enables it), so the everyday and gate
  runs are unchanged. Only a bare `cargo test -p kiseki-machine` without
  `--features sim` would skip them. Alternative: `#![cfg(feature = "sim")]`
  per module and no `required-features`.
- Acceptance check for the slice: `cargo nextest list` prints the same
  number of tests per profile (default, gate, realtime) before and after.
  The slow-list test names map one to one.

### 2.3 Sharing compiled artefacts across workspaces: reject

| option | measured or found | verdict |
|---|---|---|
| sccache 0.13, `CARGO_INCREMENTAL=0`, cold cache into `target/sc-a` | 110 s wall (load 55 to 70); 157 compiles cached (libraries), 217 not cacheable ("crate-type": every test binary and bin) | |
| warm cache into a second target dir `target/sc-b` | **0 of 157 hits**, 116 s; rustc's arguments carry the absolute target path | reject: each workspace has its own path and target dir |
| warm cache, the same path again (`target/sc-a` deleted and rebuilt) | 157 of 157 hits, 106 s (about 4 % less wall) | helps only after `cargo clean` in the same place |
| sccache wants `CARGO_INCREMENTAL=0` for workspace members; one edit to kiseki-proto, then rebuild the kiseki-machine library chain | incremental 1.5 s / 1.4 CPU-s; non-incremental 11.3 s / 48 CPU-s | turning incremental off loses about 7 times on every edit |
| shared `CARGO_TARGET_DIR` | cargo holds one lock per build directory, so agents wait on each other; workspace members are path packages under different roots, so they are not shared anyway | reject (and against AGENTS.md "Build directories") |
| `build.build-dir` | moves the intermediates, shares nothing between workspaces | no gain |
| seed a new workspace's `target/` by copying a built one | ext4: no reflink; `cp -a` of 11 GB took 37 s, then the build still recompiled every workspace member (fresh mtimes): 60 s / 775 CPU-s against 75 s / 835 CPU-s cold | reject: saves less than the copy costs. Hard links risk writes through to the source |

The sccache server was stopped and the bench cache deleted. Nothing was
configured.

### 2.4 Mixed feature sets (`-p` against `--workspace`): adopt as guidance (slice 1)

After a workspace build, `cargo nextest run -p kiseki-host --no-run`
compiled 11 units (proto, board, link, sim, fw-core and others in
another feature set) and `-p kiseki-config` 10. kiseki-machine, gcode
and printer compiled 0 or 1. Both variants then stay in `target/`, three
of kiseki-machine at 84 MB each, and every later edit compiles both.
Guidance: iterate with the workspace feature set, e.g.
`cargo test-quick -E 'package(kiseki-host)'`, which is already
`--workspace`. Do not use `cargo nextest run -p kiseki-host`. Tooling
alternatives, a workspace-hack crate or always passing the same
features, cost more than this one-line rule; reject them.

### 2.5 CPU contention between agents: `nice` the everyday checks: adopt (slice 3); a machine-wide jobserver is a decision

The work volume is what loads the machine: 5 agents at `-j16` and
nextest at 16 threads each gave load 60 to 97 on 16 cores. Slices 1 and
2 remove a large part of that work. For the rest:

- `nice -n 10` for the everyday scripts (`check-host.sh`, `check-fw.sh`,
  `check-web.sh` when not called by the landing gate). The landing gate
  and its serial step keep normal priority, so the run that advances
  `main`, and the latency-bound tests, get the CPU first. Cost: a few
  lines in `checks-lib.sh`. It does not change what any test checks. It
  can make the flaky load-sensitive test seen in the everyday run
  (`monitor_proxy the_head_is_rewritten_and_bytes_pass_both_ways`) more
  likely to fail there, but that test already fails under any load: that
  is its own bug to fix, not a reason against niceness.
- Machine-wide jobserver (prototyped): a named FIFO holding N tokens,
  exported as `MAKEFLAGS="-jN --jobserver-auth=fifo:PATH"`. Cargo
  honoured it. With 2 tokens it ran 2 rustc at a time, and
  `-p kiseki-config` took 21 s instead of 11 s. It caps rustc and linker
  concurrency across all agents (not nextest). Risks:
  - the FIFO needs a long-lived holder process, or the tokens vanish;
  - a cargo or rustc killed by `timeout` or SIGKILL loses its tokens, and
    the pool shrinks until the holder is restarted.
  
  Recommended only if slices 1 to 3 leave builds thrashing.
- Per-agent `CARGO_BUILD_JOBS` or nextest `test-threads` caps: reject. A
  fixed cap slows an agent that is alone on the machine and does not
  bound the total.

### 2.6 Affected crates only in the everyday test run: opt-in (slice 4, decision)

nextest filtersets have `rdeps(<package>)`. A script can map
`jj diff --name-only -r 'main..@'` to packages and run
`cargo test-quick -E 'rdeps(a) | rdeps(b)'`. Gain by where the edit is
(§1.5):

| edit in | runs | saves of about 155 s |
|---|---|---|
| kiseki-printer | printer, cli | about 100 s |
| kiseki-machine | machine, gcode, printer, cli, device, monitor (most of the heavy tests) | about 30 to 40 s |
| kiseki-proto, kiseki-time | everything | 0 |

- Quality: this is a cut at the everyday level. Tests of crates that do
  not depend on the change cannot change result through Rust code, but
  they can through files read at run time: `configs/`,
  `fw/test-configs/`, board files, `scripts/`, `Cargo.lock`,
  `.config/`. Rule: a change to any path outside `crates/<one crate>/`
  selects everything. A failure the everyday run would have caught then
  shows up at the gate instead: later, on the rebased result.
- Recommendation: opt-in, `scripts/check-host.sh affected`, for
  iterating. The default everyday check and the report-before-review
  stay full, so nothing moves.

### 2.7 Doc-tests, clippy, check-before-build, the no_std build: reject

Together about 12 s warm (§1.4). Doc-tests are already merged by edition
2024. `cargo check` before a build would add a pass, not save one.

### 2.8 Codegen: reject or defer

- Cranelift for dev: nightly only (component and `-Zcodegen-backend`).
  The everyday toolchain is stable. Not measured; defer.
- `codegen-units` and the incremental settings: the defaults are right
  (§2.3 last row: incremental is about 7 times cheaper per edit).
- opt-level: the 2026-12-01 overrides stay. They are why the test run is
  165 s and not several times that.

### 2.9 Firmware warm rebuilds: defer (issue, not a slice)

A warm `check-fw.sh` with nothing changed costs 69 s because the images
alternate in one target dir (§1.6). Possible fixes: a target subdirectory
per image (more disk, deps duplicated per image), or skipping images
whose inputs did not change. Agents run `check-fw.sh` only when they
touch firmware, and then the leaf rebuild is needed anyway. Low value;
recorded as a deferred draft issue (K-586).

## 3. Effect on test quality and coverage

| slice | effect |
|---|---|
| 1 line tables, feature-set guidance | none on tests; debugger locals need an opt-in rebuild; backtraces keep file:line |
| 2 consolidation | the same tests in the same profiles; acceptance requires equal `nextest list` counts per profile; isolation unchanged under nextest; plain `cargo test` documented as unsupported for these crates |
| 3 `nice` | none |
| 4 affected-only | opt-in; default everyday and gate unchanged |

## 4. Effect on the agent workflow

- A new workspace's cold build drops from about 1060 to about 835 CPU-s
  with slice 1, and further with slice 2 (estimated 550 to 650 CPU-s).
  `target/` drops from 23 GB to 11 GB (slice 1) and to about 4 to 5 GB
  with slice 2 (estimated from §2.2).
- An edit to a low or mid crate rebuilds in 7 to 16 s instead of 35 to
  60 s at the same load.
- Agents iterate with `cargo test-quick -E 'package(x)'` instead of
  `cargo nextest run -p x` (AGENTS.md "Checks and tests" and the
  implementer and fixer roles get one line each).
- Slice 2 renames test binaries: briefs, issues and docs that name a test
  as `binary(thermal)` or `--test thermal` change to `--test <all>` with
  `-E 'test(/^thermal::/)'` or `cargo test-quick -E ...`. Slice 2
  updates the live docs; closed issues stay as written.
- The landing gate is unchanged apart from running at normal priority
  above niced everyday runs.

## 5. Staged build plan

| slice | what | touches | size |
|---|---|---|---|
| 1 | `[profile.dev] debug = "line-tables-only"` (the test profile inherits); how to get full debug info for a debugger session; iterate with the workspace feature set (`cargo test-quick -E 'package(x)'`); update `docs/development.md` "Test speed" with §1 | `Cargo.toml`, `docs/development.md`, `AGENTS.md` one line, `.claude/agents/implementer.md`, `fixer.md` | S: about 30 lines |
| 2 | one integration-test binary each for kiseki-machine, kiseki-gcode, kiseki-printer (`tests/<name>/main.rs` + modules; the filter units of §2.2 stay separate); `[[test]]` entries collapsed; nextest filters and the slow-test table rewritten; equal `nextest list` counts per profile | three crates' `tests/`, their `Cargo.toml`, `.config/nextest.toml`, `docs/development.md`, docs naming test binaries | M: about 100 files moved mechanically, about 150 lines of filter and doc edits; sonnet can do the moves, the filter review needs care |
| 3 | everyday check scripts under `nice -n 10`; the landing gate not | `scripts/checks-lib.sh`, `scripts/landing-gate.sh`, `docs/development.md` | S: about 15 lines |
| 4 | `scripts/check-host.sh affected`: changed paths to packages to `rdeps()`; anything outside a single crate's directory selects everything; prints what it chose | `scripts/check-host.sh`, a small helper script, `docs/development.md` | S to M: about 80 lines of shell, tested by hand on a few diffs |

Order: 1, 2, 3 and 4 are independent. As decided, all four are built
on one branch (K-585). Slice 2 touches the nextest filters other
branches also edit (the slow list), so the branch lands soon, as a
cross-cutting change (AGENTS.md).

## 6. Side findings (not slices)

- Two everyday tests run 10 s or more (§1.5), so by the existing rule
  they belong on the slow list: client_bin (30 s, realtime group) and
  testcfg (11.6 s). Folded into K-585; no decision is needed.
- The realtime test group (63 tests, one at a time) takes 50 s on its
  own and sets a floor under the everyday run's wall time.
- `target/` of the main checkout is 126 GB. A workspace's `target/` is
  removed with the workspace, but the main checkout's is not cleaned.

## Decisions needed from the user

All eight DECIDED 2026-12-09 by the user as recommended (option (a)
each).

1. **Debug info in dev and test builds.**
   - Options: (a) `line-tables-only`; (b) keep full; (c) full with
     `split-debuginfo = "unpacked"`.
   - Recommendation: (a). Half the disk, a fifth less CPU, edits 3 to 6
     times faster in wall time; backtraces keep file:line; a debugger
     session opts back in.
2. **Consolidate integration tests into one binary per crate.**
   - Options: (a) kiseki-machine, kiseki-gcode, kiseki-printer, with the
     filter-unit binaries kept separate; (b) every crate with more than 3
     test files (adds host, config, fwbuild); (c) no.
   - Recommendation: (a). 97 of 145 binaries, 59 % less test-build CPU
     measured on kiseki-machine; the rest gain little.
3. **Plain `cargo test` after consolidation.**
   - Options: (a) nextest only, documented; (b) keep the test files
     thread-safe under libtest too.
   - Recommendation: (a). Every script and alias already uses nextest,
     which keeps one process per test.
4. **`required-features` of the merged kiseki-machine target.**
   - Options: (a) the whole binary needs `sim`; (b) per-module
     `#![cfg(feature = "sim")]`.
   - Recommendation: (a). Simpler, and `sim` is on in every workspace
     build.
5. **Priority of everyday checks.**
   - Options: (a) `nice -n 10` for everyday scripts, the gate at normal
     priority; (b) (a) plus a machine-wide jobserver FIFO; (c) nothing.
   - Recommendation: (a). It costs nothing; a jobserver brings a holder
     process and a token-leak risk for a gain that slices 1 and 2 may
     make unnecessary.
6. **Affected-only everyday tests.**
   - Options: (a) opt-in `check-host.sh affected` for iterating, the
     default stays full; (b) make it the everyday default, full only at
     the gate; (c) not at all.
   - Recommendation: (a). It saves up to 100 s on leaf edits without
     moving any test out of the everyday run.
7. **Sharing artefacts across workspaces (sccache, shared or seeded
   `target/`).**
   - Options: (a) reject all; (b) try sccache with workspaces at a fixed
     path.
   - Recommendation: (a). Measured 0 cross-path hits, test binaries are
     not cacheable, and turning incremental off loses about 7 times on
     every edit.
8. **Firmware warm rebuilds (69 s with nothing changed).**
   - Options: (a) defer as a draft issue; (b) a target directory per
     image now.
   - Recommendation: (a). It only costs when nothing in `fw/` changed,
     when agents should not be running `check-fw.sh` at all.

## As built (2026-12-09, K-585)

**Slice 1.** `[profile.dev] debug = "line-tables-only"` in `Cargo.toml`;
the test profile inherits it. A debugger session sets
`CARGO_PROFILE_DEV_DEBUG=true CARGO_PROFILE_TEST_DEBUG=true` with its own
`--target-dir` (`docs/development.md` "Test speed"). The workspace
feature-set rule (`cargo test-quick -E 'package(x)'`, never `-p x`) is in
`docs/development.md` "Checks", `AGENTS.md` "Checks and tests", and the
implementer and fixer roles.

**Slice 2.** `crates/<crate>/tests/integration/main.rs` in
`kiseki-machine`, `kiseki-gcode` and `kiseki-printer`, with each former
`tests/<name>.rs` moved unchanged into that directory as the module
`<name>` (the only edit in the moved files: `mod common;` became
`use crate::common;`). The binary is `integration` in all three crates;
a test that was `<test>` of binary `<name>` is now `<name>::<test>` of
binary `integration`. `kiseki-machine`'s `tests/common/mod.rs` stays where
it was, included by `#[path]`, because the separate `realtime` binary also
uses it. Kept as their own binaries: `kiseki-machine` `realtime`,
`kiseki-printer` `ownership`, `real_device`, `server`, `signal`,
`devices`, `oneshot_bin`. The `[[test]]` lists collapsed to
`integration` (`required-features = ["sim"]` in `kiseki-machine` and
`kiseki-gcode`) plus `realtime`. Integration-test binaries: 145 before,
51 after; nextest test suites (binaries incl. lib unit tests and bins): 88.

The slow-test filter of `.config/nextest.toml` names the merged tests as
`binary(integration) & test(=<module>::<test>)`; the gate and realtime
filters and the `realtime` test group name only binaries that stayed
separate, so they are unchanged. nextest checks `binary(...)` workspace-wide
(a name no package has is an error, but `package(a) & binary(b)` is
accepted when another package has a binary `b`), and `test(=...)` naming no
test is silent: a stale slow-list name can linger unnoticed. Every clause
was checked to match at least one test on 2026-12-09.

Acceptance (`cargo nextest list --message-format oneline`, sorted, the
before list mapped `kiseki-<c>::<name> <test>` to
`kiseki-<c>::integration <name>::<test>` for the merged binaries):

| profile | before | after (merge only) | lists identical |
|---|---|---|---|
| default | 2495 | 2495 | yes |
| gate | 2524 | 2524 | yes |
| realtime | 6 | 6 | yes |

All tests, including `#[ignore]`d ones: 2536 before and after. Then the
side finding (§6) moved `kiseki-cli::client_bin
commands_batch_skip_dwell_console_and_exit_codes` and
`kiseki-fwbuild::testcfg every_test_config_is_its_same_as_command` to the
slow list: default 2493, gate 2524, realtime 6; the diff is exactly those
two lines. `client_bin` stays in the `realtime` test group, which every
profile inherits from `profile.default.overrides`, so at the gate it still
runs one at a time among the group; the group is not the serial step. Its
30 s is its own `cargo build -p kiseki-printer --features test-hooks`
after an edit; warm it took 2.3 s in the gate run below.

**Slice 3.** `scripts/checks-lib.sh` re-executes a check script once under
`nice -n ${KISEKI_CHECK_NICE:-10}` (marked by `KISEKI_CHECK_NICED` so
nested scripts do not nice again); `scripts/landing-gate.sh` exports
`KISEKI_CHECK_NICE=0`, so the gate and every check it runs, the serial step
included, keep normal priority. Every script that sources the library is
niced when run on its own: `check-host`, `check-fw`, `check-fw-config`,
`check-web`, and `check-miri` (the gate's only user).

**Slice 4.** `scripts/check-host.sh affected` takes its filter from
`scripts/affected-filter.sh`: the paths of `jj diff --summary` from the
fork point with `main` (`heads(::@ & ::main)`, or `KISEKI_AFFECTED_REV`)
to `@`, both sides of a rename. A path under `crates/<dir>/` selects that
crate's package (its `Cargo.toml` `name`). Documentation selects no test:
`*.md` outside `crates/`, `.claude/`, and `docs/` except
`docs/user/examples/` (kiseki-flash's `shipped_udev_rule_matches`
`include_str!`s the udev rule there, so that directory counts as code and
selects every test). A diff of documentation only runs **no test** (user
decision, 2026-12-09, during the review): the helper prints `none`,
`check-host.sh` skips `cargo test-quick` and the doc-tests (doc-tests come
from Rust sources, which such a diff cannot change), prints why, still runs
clippy, fmt and the no_std build, and ends `test-quick (affected: none)`.
An empty diff selects every test. A guard in the helper greps `crates/` and
`fw/kiseki-fw-support` for `include_str!`/`include_bytes!` of a path naming
docs, `.claude`, `.md`, `AGENTS` or `README` other than
`docs/user/examples/`, and selects every test if it finds one, so a future
include cannot join the documentation-only set unseen. Anything else
selects every test. The filter is
`rdeps(=a) | rdeps(=b)`, which nextest ANDs with the profile's
default filter. It prints its choice and reason. Tested by hand on four
`main` commits (`Cargo.lock`, a board file, `.cargo/`, `fw/`: every
test; a `kiseki-fwbuild`-only commit: `rdeps(=kiseki-fwbuild)`;
beans/docs-only: every test, before the docs-only rule; the rule was
tested again on working-copy edits: docs only, the udev rule, a low crate,
`configs/`) and with a stubbed `jj` for renames within
and across crates, a crate directory without a package, a crate's
`Cargo.toml`, `web/`, and an empty diff.

**Deviation from §2.6.** The rule "any path outside a single crate
selects everything" exempts documentation, or every real branch (which
always edits docs) would select everything. `docs/user/examples/` is not
exempt (a test reads it). A documentation-only diff selects no test, not
every test (user decision, 2026-12-09).

### Measured after (2026-12-09, same method as §1.2 and §1.3)

Cold, in a fresh `--target-dir`, `cargo build --workspace --lib` then
`cargo nextest run --workspace --no-run`; load 0.7 at the start, 10.6 at
the end (other agents started building during it):

| variant | wall | CPU | `target/` |
|---|---|---|---|
| before: full debug (§1.2) | 118 s | 1060 CPU-s | 23 GB |
| before: line tables only (§1.2) | 75 s | 835 CPU-s | 11 GB |
| as built: line tables + merged binaries | 20.0 + 31.1 = 51 s | 174 + 430 = 604 CPU-s | 5.2 GB (deps 2.9 GB, of which executables 2.57 GB, 9 over 50 MB; incremental 2.2 GB) |

One edit (a `pub const` appended to `lib.rs`), then
`cargo nextest run --workspace --no-run`, load 9 to 13 (other agents):

| edited crate | before, full debug | before, line tables | as built |
|---|---|---|---|
| kiseki-proto | 35 to 60 s / 47 to 51 CPU-s | 14 to 16 s / 50 CPU-s | 9.2 s / 26 CPU-s |
| kiseki-machine | 42 to 48 s / 30 CPU-s | 7 to 9 s / 33 CPU-s | 4.2 s / 10 CPU-s |
| kiseki-printer | 11.4 s / 11 CPU-s | 5.1 s / 11 CPU-s | 1.8 s / 5 CPU-s |

The before figures were taken at loads of 40 to 78, so the wall columns
compare loosely; the CPU columns are the steadier comparison.

Test runs: `scripts/check-host.sh` 2 m 39 s in all, its `cargo test-quick`
2 m 19 s (load 11 rising to about 17: other agents); `cargo test-gate`
152 s, 2524 passed (load 14 to 18). Not compared with §1.5, whose load
differed.
