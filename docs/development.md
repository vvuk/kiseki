# Development

## Building from source

The host programs and the simulator need Linux and stable Rust 1.95 or
newer, from `rustup`. On x86_64 Linux the repository links host programs
with `mold` (set in `.cargo/config.toml`), so `mold` must be on your
`PATH`. Building firmware and the web interface needs more:

| to | you need |
|---|---|
| build firmware | stable Rust 1.99 or newer, and the Rust targets `thumbv6m-none-eabi` (STM32G0, RP2040), `thumbv7em-none-eabihf` (STM32H723, STM32H743, STM32H750) and `thumbv7m-none-eabi` (STM32F103) |
| make a `.bin` file to flash by hand | `arm-none-eabi-objcopy`, `llvm-objcopy` or `rust-objcopy` |
| run the checks | also the Rust target `x86_64-pc-windows-gnu`: the host lint compiles `ks-fw` for Windows |
| build the web interface | Node 22 |

```sh
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi
```

Build the programs:

```sh
cargo build --release -p kiseki-printer -p kiseki-cli -p kiseki-tui -p kiseki-device
```

The
[first session on the simulator](user/01-getting-started.md#a-first-session-on-the-simulator)
works the same from the repository root:

```sh
target/release/ks-printer serve --config configs/printers/sovol-zero.kdl --sim
```

The daemon serves the web interface once it is built:

```sh
(cd web && npm ci && npm run build)
```

Firmware is built with `cargo fw` from the repository root
([Building firmware](user/04-building-firmware.md)).

## Checks

The checks are scripts (each step under `timeout 600`, stopping at the
first failure). Agents run them as the parts of `scripts/landing-gate.sh`
("The gate runner" below), so that one check run at a time loads the
machine. Each prints every step's duration and ends with the steps of 10 s
or more and the total; agents report these numbers (`AGENTS.md` "Checks")
so the cost of the checks can be tracked:

| script | contents |
|---|---|
| `scripts/check-host.sh [lint\|tests] [gate] [affected]` | the host workspace block below: fmt, clippy, the device crates' no_std cross-build first (they fail fast), then the tests (`cargo test-quick`; `gate`: `cargo test-gate`; `affected`: limited to the tests selected by change, "Tests selected by change" below) and doc-tests; `lint` runs only the first group, `tests` only the second |
| `scripts/check-fw-config.sh` | `cargo fw plan ...` for every board, printer config device and build option, and the flash plans; builds no image |
| `scripts/check-fw.sh [lint\|images\|tests...] [full] [--out DIR] [NAME...]` | the firmware workspace: fmt and the guards' self-tests (`lint`), the test configs of the normal set or of every variation (`images`, "Firmware checks: normal and full" below), the fw-support tests (`tests`); no stage word runs all three; `--out DIR` keeps each image in `DIR/<name>/`, `NAME` builds only those files |
| `scripts/check-web.sh [lint\|tests]` | `npm ci`, check, lint (`lint`), test, build (`tests`) in `web/` |
| `scripts/check-miri.sh [fw-support\|host]` | the Miri lines (landing gate only): the firmware workspace's, the host crates', or both |
| `scripts/landing-gate.sh [WORD...]` | the gate runner: an agent's validation run, with `land` the landing gate, with `docs-land` the landing of a documentation-only branch; one run with checks at a time ("The gate runner" below) |

Host workspace (repo root; `fw/` is a separate workspace and not
included). These are what the check scripts run: run them through the gate
runner, not by hand (narrow iteration is the next section's):

```sh
cargo test-quick                           # everyday: every test except the slow ones and the serial step's ("Slow tests" below)
cargo test-gate                            # every test except the serial step's; the landing gate runs it on the tests selected by change
cargo test-realtime                        # the serial step: load-sensitive real-time tests, one at a time; run on its own
cargo test --workspace --doc               # doc-tests (nextest does not run them)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo build --release --target thumbv6m-none-eabi \
    -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core   # device crates stay no_std
cargo test-quick -E 'package(kiseki-host) & binary(e2e)' --no-capture   # end-to-end, prints measurements
# no direct system clock / sleeps / std blocking in host code: enforced by
# the clippy run above (clippy.toml `disallowed-methods`, see "Time in tests")
cargo test-quick -E 'package(kiseki-machine)' --no-capture   # machine on the sim, prints skew/homing numbers
```

The three test commands are aliases (`.cargo/config.toml`) for
`cargo nextest run --workspace` with the profiles `default`, `gate` and
`realtime` of `.config/nextest.toml` (`cargo install cargo-nextest
--locked`, once per machine; 0.9.123 or newer, see "The machine-wide
lock"). Host builds on x86_64 Linux link with mold
(`.cargo/config.toml`), so `mold` must be on `PATH`. nextest runs each
test in its own process and the test binaries in parallel; the real-time tests (ptys, sockets, the
real binary) are in a group that runs one at a time among themselves; a
test still running after 300 s is killed and fails. Every test not marked
`#[ignore]` is in exactly one of: the everyday run, the gate-only part of
the gate run (the slow tests), the serial step.


**The serial step** (`cargo test-realtime`, profile `realtime`, one test
thread) holds the tests that assert absolute wall-clock latency bounds (a
few ms of OS scheduling) and failed in full parallel runs on a loaded
machine while passing alone. Neither parallel run contains them; the step
runs them one at a time with nothing else of the suite running. Run it on
its own, never next to another test run. A failure on a quiet machine is a
real failure to diagnose, not to rerun; record the load average (`uptime`)
and the output in the test's flake issue. The tests are listed in "Slow
tests" below.

**The machine-wide lock.** Across invocations (two agents running the
step at once) every test of the `realtime` profile runs under the nextest
wrapper `scripts/realtime-lock.sh` (nextest's experimental wrapper
scripts; 0.9.123 or newer). It holds an exclusive `flock` on
`/tmp/kiseki-realtime-<uid>.lock` for that one test, so two steps
interleave test by test and never run two of these tests at once. Only
running takes the lock (`cargo nextest list` does not; `default` and
`gate` take none).

- The path is the same for every workspace whatever the environment
  (`$XDG_RUNTIME_DIR` is unset under cron and some sandboxes), outside
  every workspace, and per user. A sandbox with a private `/tmp` does not
  share it.
- A wait prints `realtime-lock: HH:MM:SS waiting for ...` and `... got the
  lock` (shown for a passing test only with `--no-capture`) and counts as
  the test's time. After 200 s the wrapper gives up, prints `gave up after
  200 s ...; the test did not run` and fails the test (exit 75). `flock` is
  not first-come-first-served: with three or more steps queued a test can
  run out of the wait; rerun when fewer are queued.
- The holder is the `flock` process whose child is the test; the test runs
  with the lock's descriptor closed, so nothing it leaves behind holds it.
  `fuser -v /tmp/kiseki-realtime-$(id -u).lock` names waiters and holder;
  `ps -o pid,args --ppid <flock pid>` the test.
- A failure of the wrapper itself (`flock` missing, lock file not
  creatable) fails the test with a `realtime-lock:` line; the test's exit
  status passes through otherwise.
- The lock keeps serial steps apart from each other only, not from other
  load.

**Temporary directories.** Every test runs under the wrapper
`scripts/test-tmpdir.sh` (the serial step's through `realtime-lock.sh`): it
gives the test a `TMPDIR` of its own, `/tmp/ks-t.XXXXXX`, and removes it when
the test ends, passed or failed. A test may leave files in
`std::env::temp_dir()`; it must not name `/tmp` itself, nor expect to find
there what another test wrote.

- To look at what a test wrote, run it with `KISEKI_KEEP_TMP=1`: the
  directory stays and the test's output names it (for a passing test only
  with `--no-capture`).
- A directory kept, or left by a wrapper killed with SIGKILL, is removed by
  the first run more than a day later (`scripts/nextest-setup.sh`).
- `env!("CARGO_TARGET_TMPDIR")` is `target/tmp` of the workspace, which
  nothing empties.
- With the aarch64 runner (`scripts/remote-run.sh`) the test runs on the
  printer host and uses that machine's `/tmp`.

**nextest only.** The integration tests of `kiseki-machine`,
`kiseki-gcode` and `kiseki-printer` are one test binary per crate,
`tests/integration/main.rs` with each former `tests/<name>.rs` as the
module `<name>`: binary `integration`, tests named
`<name>::<test>`. Kept as binaries of their own because a nextest filter
names them: `kiseki-machine` `realtime`, `kiseki-printer` `ownership`,
`real_device`, and the `realtime` test group's `server`, `signal`,
`devices`, `oneshot_bin`. The `kiseki-machine` `integration` binary
needs the `sim` feature, which every workspace build turns on. Run tests
through nextest (the aliases and scripts do): it runs each test in its own
process. Plain `cargo test` runs a binary's tests as threads of one
process, and some of these modules install panic hooks, set environment
variables or hold process-global state, so it is not supported for these
crates.

Iterate in the workspace's feature set: one crate is
`cargo test-quick -E 'package(kiseki-host)'`, one former test file
`cargo test-quick -E 'package(kiseki-machine) & test(/^thermal::/)'`, one
test `cargo test-quick -E 'test(=thermal::detachment_worst_cases)'` (add
`--profile gate` when it is on the slow list, `--profile realtime` when it
is in the serial step). Do not use `cargo nextest run -p <crate>` or
`cargo test -p <crate>`: a single package resolves other features of its
dependencies, so cargo builds a second copy of them next to the
workspace's, and every later edit compiles both. Only such narrow
iteration runs outside the gate runner: what runs is one crate, one test,
the slow tests or the serial step of the task's area ("Slow tests"), or
one firmware image; what it builds is what such a run needs (any filtered
`cargo test-quick` compiles every test binary of the workspace, as
`cargo nextest run --workspace --no-run` does). Every validation and every
other workspace-wide or multi-crate test or build goes through the gate
runner, whose lock keeps the machine to one heavy run at a time.

### The gate runner

`scripts/landing-gate.sh [WORD...]` (`--help` lists the words), in the
branch's workspace; the program is `scripts/landing_gate.py` (Python,
standard library only). It runs the parts `fw-config`
(`check-fw-config.sh`) and `host` (`check-host.sh`) unless `no-fw-config`
or `no-host` is given, and the sets the words name (`fw`, `fw-full`,
`web`, `miri`). Without `land` it is a validation run (an agent's own
checks; the branch need not be on the current `main`); with `land` it is
the landing gate. `docs-land`, a word that takes no other, lands a branch
that changes documentation only: regular files (no symlink or other file
type) named `*.md` anywhere, or `*.txt` outside `crates/`, `fw/`, `web/`,
`data/` and `.config/` (test snapshots and files tests, builds or the test
selection read). It runs no check. The tests selected by change use the
same definition of documentation (one function, `is_doc` in
`scripts/affected-filter.sh`): a branch changing `docs/tools/site.css` or
`docs/user/examples/gui.kdl` lands with `land`, and every test runs.
`fw/README.md` is part of the firmware source identity, so a
documentation landing that changes it changes every image's source id;
that is accepted (no image's behaviour changes).

1. **Before the wait.** What no wait would cure is refused at once: a
   conflicted commit on the branch, and with `land` or `docs-land` nothing
   to land or a working copy that is not empty (exit 3); with `land`, a
   branch that touches what Miri covers without `miri` or `skip-miri`, and
   the words `no-host` and `no-fw-config` (exit 2). `skip-miri` runs no
   Miri and is only for a branch the user said to land without it.
2. **The lock.** Every run with checks holds one lock (`flock` on
   `/tmp/kiseki-landing-gate-<uid>.lock`). A run that finds it held waits,
   printing the holder (from `<lock>.info`), and gives up with exit 75
   only after 90 minutes, so do not wrap the gate in `timeout`. A waiting
   `land` goes first: it keeps a marker `<lock>.land.<pid>` holding its
   process start time, and a run that does not land does not try the lock
   while such a process lives. A process a test leaves behind cannot keep
   the lock. When a run is killed with SIGKILL, its watcher (a second,
   small process that shares the lock) first ends the parts still running,
   within about 10 s, and then lets go of it. A run
   without a check (`no-host no-fw-config` alone, `docs-land`) does not
   take it. The serial step keeps its own lock as well
   (`scripts/realtime-lock.sh`).
3. **On the current `main`.** With the lock held, a `land` whose branch
   does not contain the current `main` rebases it (`jj rebase -b @ -d
   main`). That rebases everything stacked on the branch too; the run names
   the other workspaces it touched, where `jj workspace update-stale` is
   then needed. When the rebase leaves a conflict the run ends (exit 3)
   with the branch on `main`, to be resolved there. Then the checks of step 1 run
   again, and a run refuses (exit 1) when the temporary directory has fewer
   than 50 000 free inodes. What the branch changed is taken against its
   fork point with `main` (`heads(::@ & ::main)`, or `main` if there are
   several).
4. **The checks**, in three stages; the parts of a stage run side by side,
   and the first failure stops the others and ends the run:
   - the static checks of every part: `check-host.sh lint` (fmt, the
     selection's self-test, clippy, the no_std build, always in full),
     `check-fw.sh lint` (fmt, the guards' self-tests), `check-web.sh lint`
     and then its `tests` (short, with time limits of their own, so not
     next to the host tests), `check-fw-config.sh`, and the gate's own
     tests (`scripts/test_landing_gate.py`) when `scripts/` changed;
   - the host tests; `check-fw.sh tests`; `check-fw.sh images` (with `full`
     for `fw-full`); the two halves of `check-miri.sh`. All but the host
     tests run at a lower priority;
   - the serial step, alone. Its tests have wall-clock bounds, and cargo
     runs outside the gate take no lock, so it first waits, at most two
     minutes, until less than 40 % of the CPU time is in use.

   The host tests: without `land`, `check-host.sh tests` (or `tests
   affected`), and no serial step; with `land`, `check-host.sh tests gate
   affected` (`cargo test-gate` on the tests selected by change, the
   doc-tests in full), then `cargo test-realtime` on the same selection,
   skipped when the selection holds none of its tests. With `full` (with or
   without `land`): `check-host.sh tests gate` and the whole serial step.
5. **Comments only.** When every changed file is documentation or a `.rs`,
   `.kdl`, `.slint` or `.toml` file whose code is the same with the
   comments taken out (`scripts/comment_only.py`), a run does only the
   static checks (the firmware's too when `fw/` changed), `fw-config` and
   `cargo test-quick` on the tests selected by change, whatever `fw` and
   `miri` say, and `land` needs no `miri`.
   Rewording a doc comment counts as a comment; adding or removing one does
   not. The everyday tests run because comments do reach programs:
   `--help` texts and schemas are made from doc comments, and some tests
   read sources. Not run is the firmware's clippy, which goes with the
   images and has lints on doc comments: the nightly run finds those. `full` switches this off.
6. **The gate's workspace.** The checks do not run in the branch's
   workspace but in one of the gate's own, `kiseki-ws-gate` beside the main
   checkout (jj calls it `landing-gate`; the first run makes it). With the
   lock held, `jj restore` gives it the files of the tested commit and
   writes only those that differ, so cargo builds what changed since the
   last run and finds the rest built; only one set of the gate's build
   directories is on the disk, however many branches there are. Its commit
   is an odd one out beside `main`: leave it alone, and leave the workspace
   to the gate (removing it costs the next run a full build, no more).
   Another workspace or directory at that path is refused, not touched.
   Everything the commit does not hold is deleted before the checks, except
   directories `target` and `node_modules` beside its files; of `target` the tests' own
   `target/tmp` goes too. When those directories pass 60 GB
   (`KISEKI_GATE_CACHE_GB`) at the start of a run, the builds of this
   repository's crates are deleted, and everything if that does not bring
   them under two thirds of the limit. A run whose checks changed the files
   under test fails.

   The branch's workspace is free during the run: edit there, commit on
   top, or go elsewhere with `jj new`. A validation checks the working copy as it was when the lock was
   taken.
7. **Moving `main`.** `land` and `docs-land` advance `main` to the tested
   commit under a second lock, held for that moment only
   (`/tmp/kiseki-landing-main-<uid>.lock`). It refuses (exit 3) when the
   tested commit was rewritten or abandoned during the run (amended,
   squashed, rebased); commits added on top of it are not landed. `main` only
   ever moves to a commit that contains it. A `docs-land` takes only this
   one, so documentation can land during a landing's checks: that landing
   then puts its branch on top of the documentation, unless there is a
   conflict, and lands it if it differs from what was checked by
   documentation only. `docs-land` refuses code before it rebases.
   `main` moved by anything else fails the landing (exit 3).
   Nothing else moves `main`.

Each part's output is printed when it ends. At the end (also on a failure)
the run prints each part's duration, the total, the mode, which tests were
selected and why (the filter's own lines), what the serial step ran or why
it was skipped, the notes, whether Miri ran, and the names of failed tests.

On INT, TERM or HUP a run finishes the `jj` command in progress, stops its
parts, exits 130 and has not moved
`main`; signals are ignored while a landing moves it.

**The record.** Every run but a usage error adds one JSON line to
`~/.local/state/kiseki/gate-runs.jsonl` (`$XDG_STATE_HOME` is honoured) and
keeps the output of its parts in `gate-runs/<time>-<pid>/` beside it, for
the last 50 runs. The fields:

| field | meaning |
|---|---|
| `start`, `workspace`, `words`, `mode` | when, where and what was asked (`land`, `docs-land`, `validation`) |
| `outcome`, `exit`, `reason` | `passed`, `failed`, `refused`, `changed` (the tested commit was rewritten), `interrupted`, `lock-timeout`; the message's first line |
| `wait_s`, `total_s` | seconds waiting for the lock; seconds from then to the end |
| `parts` | each part's `name`, `at_s` (start, from the lock), `s` (duration), `result` |
| `failures` | the names of the failed tests and steps |
| `change`, `commit`, `landed`, `rebased` | what was tested; what `main` was moved to; whether the run rebased the branch |
| `comments_only`, `selection` | step 5; the filter of the tests selected by change |
| `cache_gb` | the size of the gate's build directories when the run began |
| `load_start`, `load_end`, `serial` | load averages; how long the serial step waited and the CPU use it began at |

```sh
cd ~/.local/state/kiseki
# landings of a day: total, wait, result
jq -r 'select(.mode=="land" and (.start|startswith("2026-12-22"))) | [.start,.workspace,.total_s,.wait_s,.outcome]|@tsv' gate-runs.jsonl
# which tests fail most
jq -r '.failures[]?' gate-runs.jsonl | sort | uniq -c | sort -rn
# seconds by part
jq -s '[.[].parts[]?] | group_by(.name) | map({name:.[0].name, runs:length, s:(map(.s)|add)})' gate-runs.jsonl
```

### Firmware checks: normal and full

Every firmware image a check builds is a **test config** file:
`fw/test-configs/<name>.kdl` (normal
set) or `fw/test-configs/full/<name>.kdl` (full set), one image each, a
`test-build` header (the board, or a printer config and device; the checks:
`clippy`, `tick-code`; cargo `features`; bench `set` options) followed by
board-mode config nodes. `cargo fw build --test-config <file>` builds it; `cargo fw plan` shows
its `test:` checks and the `same as:` command line, the board-mode or
printer-config command that gives the same options and build hash. Every
file's resolved options, features and build hash are pinned in
`crates/kiseki-fwbuild/tests/test-configs.pinned`
(`test_config_options_are_pinned`): a change to a test config, a board, or
how a node maps to an option fails that test until the pin is rewritten
(`KISEKI_PIN_TEST_CONFIGS=write`, the test's doc) and its diff reviewed.

Building every firmware variation takes long, and most variations differ
from another image by one option. `scripts/check-fw.sh` runs fmt, builds
the **normal** set and runs the fw-support tests. The normal set is the build tool's tightest
real image (`trident-tool`, EBB36 CAN) and, per chip family, the images of
the repo's printers and the most complete feature images (so every optional
feature, I2C, SPI, accelerometer, socket modules, CAN bridge, timed steps,
F1 USB, is in at least one built and linted image). For each file it runs
`cargo fw plan --test-config <file>` (reading the `test:` and `elf:` lines), the
build, `fw/check-tick-code.sh <elf>` at once when the header has
`tick-code`, and `cargo fw clippy` when it has `clippy`.

The images are built in **lanes**, side by side, because the link of an
image is one thread for seconds. A lane is the images of one target and
profile, at most eight; a larger group is split, chip by chip. Within a
lane the images follow one another, each checked before the next build
replaces its ELF, and each lane has a target directory of its own,
`fw/target/lanes/<target>.<profile>.<n>` (about 1 GB each, since each
holds the dependencies), with a lock beside it, so that a second run of the
script in the same workspace waits for the lane. A failing image stops the other lanes before their
next image, and the output of the failed lanes comes last. A single link
costs little beside the others in its lane, so an image is worth leaving
out of the normal set only when another one covers it entirely.

The stack frame check of
the images with the stack below the statics (every STM32F103 image: no
frame over the budget that keeps an overflow's first write in the
reserved range below the SRAM, K-618) is part of `cargo fw` itself
(`kiseki-fwbuild`'s `frames.rs`, after the link; the build fails with it), so
the build step covers it. `fw/check-rp-ram-test.sh`, the self-test of the
RP2040 image guard, runs with fmt and the fw-support tests. Both guards find
`llvm-objdump`, `llvm-nm` and `llvm-readobj` on PATH or in the Rust
toolchain (`rustup component add llvm-tools`; `fw/llvm-tools.sh`). `scripts/check-fw.sh full`
adds `fw/test-configs/full/`: other boards of a family (Octopus H723), a
feature on another bus or board (G0 I2C pins, H723 SPI1 and SPI3, the H750
CAN bridge), features left out (the plain EBB36, H750 and toolhead images,
the Eddy USB without its probe: the "off" side of each `cfg`), the EBB36
USB image, the bench image, and the F1 USB/CAN refusals in `build.rs` and
`compile_error!` (the only raw cargo builds left, fed by the options files
in `fw/test-configs/refusals/`). The full set runs on demand or daily
(CI), and at a landing gate for a change to build options or board
selection (`fw-full`). A new board or option: its most complete image a
test config in the normal set, further variations in the full set.
`scripts/check-fw.sh --out DIR` keeps every image (and its `print` text)
in `DIR/<name>/`; without it each build overwrites the last one in its lane.

### Comparing images

`scripts/compare-images.sh BASE [REV] [NAME...]` checks that a change
leaves firmware images byte for byte as they were: it builds test configs
at revision `BASE` and at `REV` (default `@`, the working copy) and
compares each image's loadable binary (`llvm-objcopy -O binary`) and the
name, address and size of its allocated sections. Both revisions are
built in one temporary jj workspace beside the repo (`kiseki-cmpimg-<pid>`),
at the same path: the path enters the crates' metadata hashes, so builds
from two directories differ in layout even from one source. Default
configs: every file of the normal and the full set at `BASE` whose
planned options (`cargo fw plan`) have no `motor-groups` (the plain
images; the skipped ones are named). It prints a table and exits 1 on any
difference, a build failing at one revision only or a config missing at
`REV` (0: all identical). `--out DIR` keeps the ELFs, binaries and build
logs; `--keep` keeps the workspace (its `fw/target`) for a rerun.

**defmt ids.** defmt numbers its log strings by sorting their symbols,
and a symbol's disambiguator is a hash of the call site's span: byte
offsets in the compiler's source map, which move when any source file
loaded before the call site changes size, a dependency's included (a
change to `fw/kiseki-fw-support` can do it). Two log calls with the same
text can then swap ids: the binaries differ in those ids and in the
image id (a hash of the image), and the decoded log is the same.
`scripts/compare-images-defmt.py` checks it: each same-text family has
the same ids at both revisions; every differing byte is in the
`IMAGE_ID` static at its own offset or in a site holding a family id (a
literal word, or a Thumb-2 `movw` immediate with the rest of the
instruction unchanged) whose new value is an id of the same family; and
the changes form one permutation (no id mapped two ways, every moved id
also a target). Not proven: that such a site is an id load and not
another constant equal to a family id at both revisions. The table shows
such an image as `defmt ids only`. For images without motor groups the
check is `--allow-defmt-ids`, which counts them as identical: code, data
and allocated sections identical, only same-text defmt ids permuted and
the image id changed (user decision 2026-12-15, `docs/decisions.md`
"Motion", motor groups).

It is not part of the gate: about 10 minutes for the 53 plain images
(2026-12-15; each revision about 4 to 5 minutes, the temporary
workspace's `fw/target` cold). Run it, with the
table in the handoff, for a change that must not move plain images:
any later motor-group slice and the unification of `Merger` and
`GroupMerger` (`docs/motion.md` "Motor groups on precise-ring"),
or a refactor of `fw/kiseki-fw-support` shared by every image.

### Slow tests

Left out of `cargo test-quick` (the `default-filter` in
`.config/nextest.toml`; keep that list and this table in step). A task
that touches a test's area runs it itself before review, for example
`cargo nextest run --workspace --profile gate -E 'package(kiseki-machine) & test(/^thermal::/)'`;
everything else meets these tests at the landing gate of a change that
selects them ("Tests selected by change"), and at the nightly full run
on `main`. A test goes on the list when it takes 10 s or more in the full
parallel run. In the
`kiseki-machine`, `kiseki-gcode` and `kiseki-printer` rows the test file
is a module of the `integration` binary: `thermal`: `x` below is the test
`thermal::x` of `binary(integration)` in the filter.

A test on this list that is also in the `realtime` test group (the
`[[profile.default.overrides]]` of `.config/nextest.toml`, which every
profile inherits) still runs one at a time among that group at the gate;
the test group and the serial step (profile `realtime`) are different
things.

Rows marked **serial step** are also left out of `cargo test-gate` and run
only in `cargo test-realtime` (profile `realtime`, filter repeated in the
`default` and `gate` filters: keep the three in step); a task touching
their area runs `cargo test-realtime` (all of it, about 50 s) on its own,
outside the gate runner like the slow tests of a task's area.
A test goes in the serial step when it asserts an absolute wall-clock
bound and has a recorded failure under parallel load.

| test | area: a task touching this runs it |
|---|---|
| `kiseki-machine` `thermal`: `detachment_worst_cases`, `sensor_reading_low_is_caught_by_the_model`, `a_fast_hotend_is_calibrated_and_prints`, `filament_fed_explains_a_higher_duty`, `filament_fed_before_a_calibration_does_not_fault_after_it`, `bed_heat_soak_does_not_fault_the_idle_hotend` | heaters, thermistors, controllers, the runaway monitor, device-side thermal safety (`kiseki-thermal`, the thermal parts of `kiseki-machine`, `kiseki-fw-core` and `kiseki-sim`) |
| `kiseki-machine` `periph`: `cooling_fan_holds_the_sensor_and_never_faults_when_it_cannot` | fans bound to a sensor or to the motors, temperature sensors without a heater |
| `kiseki-machine` `accel_share`: `the_hotend_holds_through_a_120_s_stream_that_outruns_the_can_path`, `supervision_of_the_streaming_toolheads_hotend_reacts_in_its_normal_time` | the accelerometer stream on CAN and what it shares the device's transmit queue with (`kiseki-fw-core::accel`, `Outbox::grant_stream`, the simulator's CAN drain model), heater supervision on a streaming device |
| `kiseki-machine` `eddy_probe`: `reading_frozen_just_above_the_trigger_stops_above_half_the_trigger_height`, `a_frozen_reading_never_homes` | the eddy probe, probe homing, the probe trigger in fw-core |
| `kiseki-machine` `homing_hop`: `z_homes_with_a_hop_from_as_high_as_without_one` | homing with any kind of Z endstop, the hop, the bound of an approach |
| `kiseki-machine` `bed_scan`: `a_bump_in_a_row_stops_the_scan`, `a_shared_dma_probe_is_held_and_given_back` | the bed mesh by scanning, the eddy travel guard on a travel, the eddy probe's stream |
| `kiseki-machine` `ztilt`: `noise_near_the_tolerance_never_reads_as_divergence` | Z tilt, probing at a point |
| `kiseki-machine` `gantry_level`: `a_low_trigger_height_limits_how_far_out_a_gantry_may_be`; `gantry_level_eddy`: `a_reversed_correction_is_undone`, `an_eddy_run_is_shorter_than_a_switch_run`, `the_reference_follows_the_corrections_at_the_homing_point`, `it_levels_with_the_guard_off`, `a_lower_budget_does_not_lower_the_first_guard` | the quad gantry level, the eddy travel guard |
| `kiseki-machine` `probe`: `switch_probe_at_a_nonzero_homing_position`, `mesh_and_tilt_points_are_not_the_last_probe` | probing at a point and its last result, Z tilt, bed mesh (the switch probe's reference) |
| `kiseki-machine` `tap_sensitivity`: `a_drifted_probe_presses_no_deeper` | measuring the tap's `sensitivity` (`crates/kiseki-machine/src/tap_sensitivity.rs`) |
| `kiseki-machine` `tap_safety`: `a_coil_that_freezes_during_a_run_presses_no_deeper_than_max_press`, `a_coil_that_freezes_between_two_touches_of_a_mesh`, `a_nozzle_left_on_the_bed_by_the_sensitivity_is_not_dragged`, `a_false_contact_is_refused_unless_drift_explains_it`, `trouble_in_a_mesh_ends_it`, `trouble_in_a_mesh_with_the_probe_on_its_own_board_ends_it`, `trouble_in_the_sensitivity_ends_it`, `trouble_in_the_sensitivity_with_the_probe_on_its_own_board_ends_it` | how deep a tap can press and what one that is cut short leaves (`crates/kiseki-machine/src/tap.rs`) |
| `kiseki-machine` `tap_points`: `a_mesh_by_tap_is_the_bed`, `a_mesh_in_force_changes_no_tapped_height`, `a_levelling_that_fails_after_a_correction_undoes_it`, `an_abort_and_an_emergency_stop_end_every_procedure`, `gantry_level_by_tap_levels_a_twisted_gantry`, `gantry_level_by_tap_levels_a_strongly_tilted_gantry`, `z_tilt_by_tap_levels_a_tilted_bed`, `z_tilt_by_tap_levels_a_strongly_tilted_bed`, `refusals_before_anything_moves` | probing by tap (`crates/kiseki-machine/src/tap.rs`), Z tilt, gantry level and the bed mesh with `METHOD=tap` |
| `kiseki-gui` `e2e`: `apply_sets_only_the_result_shown_across_another_clients_runs` (three resonance measurements on the simulated CoreXY) | ks-gui's Calibrate input shaper page, Apply, the session's read before an apply |
| **serial step:** `kiseki-machine` `realtime` (both tests; real time over ptys) | the serial link, clock sync, the relay hub and its threads, anything real-time in `kiseki-host` or `kiseki-link`, the machine's real-time threads |
| **serial step:** `kiseki-host` `triggered_links`: `pty_to_pty_clean_trigger`, `pty_stalled_motor_link_does_not_delay_the_healthy_one` (relay latency bounds over ptys) | the same |
| **serial step:** `kiseki-gui` unit test `touch::tests::stop_latency_over_a_real_socket` (the touchscreen's emergency stop over a Unix socket, 0.5 s bound) | ks-gui's touch thread and stop line, the stop path it shares with ks-tui (`kiseki-tui::stop`, `kiseki-cli`'s socket transport) |
| `kiseki-machine` `ztilt_eddy`: `noise_near_the_tolerance_never_reads_as_divergence`, `eddy_stream_stale_or_erroring_during_a_pass`, `no_path_after_a_correction_goes_below_the_homed_approach_floor` | Z tilt, probing at a point, the eddy probe readings |
| `kiseki-gcode` `safety`: `motion_thread_panic_faults_and_turns_heaters_off`, `service_thread_panic_faults_and_turns_heaters_off`, `abort_during_m109_turns_heaters_off` | fault handling, panics in machine threads, halting, heater-off on abort (`kiseki-machine` supervision, the G-code heater waits) |
| `kiseki-gcode` `job`: `range_wait_deadline_runs_through_pause_and_expires_while_paused` (30 virtual minutes) | `TEMPERATURE_WAIT` in a job: its deadline, pause and resume in the wait |
| `kiseki-gcode` `mesh`: `trident_home_z_tilt_mesh_and_a_heated_print`, `trident_eddy_home_z_tilt_mesh_and_a_heated_print` | bed mesh, Z tilt, homing by probe, a whole print on the Trident example and the simulated eddy Trident |
| `kiseki-config` `config`: `mutated_configs_never_panic` | the printer config loader, `kiseki-kdl`, board files, the example configs |
| `kiseki-config` `runaway_corners`: `no_corner_faults_a_healthy_heater` (6-11 s: simulated plants at every accepted runaway bound) | the `runaway` bounds in `kiseki-config` `thermal.rs`, `kiseki-thermal` monitor rules, the simulated plants |
| `kiseki-printer` `ownership` (all tests; real time) | device ownership between processes, opening a device, `ks` sessions against real links |
| **serial step:** `kiseki-printer` `real_device` (real time, the real binary over a pty) | the daemon's real-device path: bring-up retry, link loss, reconnect, signals, shutdown |
| `kiseki-printer` `host_process`: `a_program_never_misses_a_lost_reference` (a plugin process through homings, releases, a fault, a reconnect and a reload, three times) | reference epochs and motor events (`crate::references`, `core_driver.rs`), plugin processes over a reconnect or a reload |
| `kiseki-printer` `exclude_object`: `the_api_request_prints_what_the_gcode_command_prints` (three whole prints) | excluding an object of a running job: `job.exclude_object`, `EXCLUDE_OBJECT` in `kiseki-gcode` |
| `kiseki-gcode` `stepgen_compare`: `stepgen_compare_on_the_simulated_zero` (the step generation comparison file three times: unlimited, queue depth 64 and 127) | the segment-rate limits and the queue-time segment budget (`Inner::link_limit`, `seg_budget`), segment merging, the device queue depth |
| `kiseki-cli` `client_bin`: `commands_batch_skip_dwell_console_and_exit_codes` (about 30 s after an edit below `kiseki-printer`, about 2 s otherwise: the test builds `ks-printer` with `test-hooks` itself; also in the `realtime` test group) | `ks` commands against a running daemon: `batch`, dwell skipping, `console`, exit codes |
| `kiseki-machine` `bridge`: `the_sovol_zero_rising_hotend_sensor_faults_open_short_and_stuck` | the Sovol Zero's rising hotend sensor, sensor fault detection (open, short, stuck) |
| `kiseki-machine` `liveness`: `idle_session_with_a_probe_only_rp2040_holds_ten_minutes`, `bare_idle_session_with_a_probe_only_rp2040_holds_ten_minutes`, `idle_usb_and_can_session_holds_ten_minutes`, `bare_idle_usb_and_can_session_holds_ten_minutes` (ten virtual minutes of an idle session) | keepalive and liveness of idle sessions, the mix of USB, CAN and probe-only devices |
| `kiseki-machine` `load_cell_homing`: `a_mesh_keeps_each_reading_with_its_approach_s_tare`, `an_approach_longer_than_half_the_tick_wrap_homes`, `a_slower_approach_longer_than_half_the_tick_wrap_homes`, `each_homing_touches_another_point_and_the_mesh_is_zero_there` | the load cell probe: homing, tare, bed mesh readings, tick wrap handling |
| `kiseki-machine` `mesh`: `clearing_is_refused_while_moving_and_when_logical_z_would_leave_the_limits`, `lifetime_homing_z_discards_it_x_keeps_it_unhomed_suspends_it` | the bed mesh's lifetime: clearing, homing, suspending |
| `kiseki-machine` `motor_groups`: `halt_during_joined_z_homing`, `ztilt_split_refused_nothing_moved` | joined Z motor groups: homing, halting, Z tilt split |
| `kiseki-machine` `motor_offset`: every test named `matrix_...` (circles, short moves, walls and ripples at queue depths 127 and 64, stops, levelling; 12 to 22 s each) | motor-offset stages (`offset.rs`, `motor_offset.rs`), the segment generator (`trajectory.rs`), the planner's segment budget |
| `kiseki-machine` `thermal`: `fault_injection_ends_with_heaters_off`, `range_wait_for_a_heater_to_cool_with_zero_target` | fault handling that turns heaters off, temperature range waits |
| `kiseki-printer` `daemon`: `the_same_seed_gives_the_same_event_log` | the daemon's determinism under `--sim` with a seed |
| `kiseki-printer` `capabilities`: `capabilities_agree_with_the_refusals_on_every_config` (every shipped config twice, unhomed and after `G28`: about 90 s) | `kiseki_config::capabilities` rules against the refusals of the machine's procedures |
| `kiseki-tui` unit tests `tests_e2e::check_measure_and_apply_a_resonance_result` (a resonance measurement), `tests_e2e::an_eddy_tap_by_keys` (the tap: sensitivity, homing, saved offset; about 25 s), `tests_s5::every_look_at_the_thresholds` (every look of every screen at every size threshold; about 20 s together) | the TUI's Calibrate resonance and eddy tap flows and `kiseki-cli`'s client; every screen's layout and colours |
| `kiseki-fwbuild` `testcfg`: `every_test_config_is_its_same_as_command` (about 12 s) | the firmware test configs (`fw/test-configs/`), board-mode and printer-config option resolution in `kiseki-fwbuild` |
| `kiseki-fwbuild` `remote`: `a_custom_board_file_travels_and_builds_with_its_build_hash` (a real firmware build of a request zip: about 8 s with a warm `fw/target`, minutes cold) | building a request zip on another machine (`ks-fw build <request.zip>`, `remote.rs`, `bundle.rs`), the options and board files a request carries |

### Test speed

Build settings for fast iteration (user decisions 2026-12-09):

- **Line tables only.** `[profile.dev] debug = "line-tables-only"` in
  `Cargo.toml` (the test profile inherits it). A panic and every backtrace
  frame keep their file:line; lost are local variables and types in a
  debugger. For a debugger session build with full debug info in a target
  directory of its own: `CARGO_PROFILE_DEV_DEBUG=true
  CARGO_PROFILE_TEST_DEBUG=true cargo nextest run --workspace --target-dir
  target/debuginfo --no-run`, then run the binary under the debugger.
- **Optimised simulation crates.** The dev profile builds the crates the
  long virtual-time tests spend their time in at `opt-level = 2`
  (`kiseki-fw-core`, `kiseki-motion-eval`, `kiseki-sim`, `kiseki-time`,
  `kiseki-link`, `kiseki-machine`, `kiseki-host`, `kiseki-thermal`,
  `kiseki-config`, `kiseki-kdl`, `kiseki-gcode`; `Cargo.toml`).
- **Optimised GUI and renderer.** `kiseki-gui`, Slint's runtime crates
  (`slint`, `i-slint-core`, `i-slint-common`,
  `i-slint-renderer-software`, `i-slint-backend-selector`), the font,
  text and path crates the software renderer calls (`swash`, `zeno`,
  `skrifa`, `read-fonts`, `font-types`, `parley`, `parley_engine`,
  `fontique`, `harfrust`, `lyon_*`, `euclid`, `tiny-skia`, `icu_*` used
  by text layout, `clru`, `taffy`) and the KDL parser (`kdl`, `winnow`)
  build at `opt-level = 2` too. The GUI's tests drive the software
  renderer over every screen at many display sizes; at `opt-level = 0`
  they took most of their time in it. Measured with the gate profile
  (`cargo nextest run --workspace --profile gate -E 'package(kiseki-gui)'`,
  691 tests, 16 cores, other builds running, load average 20 to 45):
  311 s wall and 43 CPU-minutes before, 22 s and 4 CPU-minutes after;
  the slowest test went from 149 s to 10 s, the settings fuzz from 29 s
  to 3 s. Rebuilding those crates and the GUI's test binaries after
  `cargo clean -p` of them takes about the same wall time (90 s before,
  95 s after, within the load's noise) and about three times the CPU
  (240 CPU-s before, 715 after). The proc-macro and build-script crates
  (`i-slint-compiler`, `slint-build`, `slint-macros`) stay at 0: they
  run at build time only.
- **Optimised terminal front end.** `kiseki-tui`, `kiseki-cli`,
  `kiseki-monitor`, `kiseki-telemetry`, `kiseki-api`, `kiseki-term`,
  `kiseki-httpd`, `ratatui` and its crates (`ratatui-core`,
  `ratatui-widgets`, `ratatui-crossterm`), `crossterm`, `serde`,
  `serde_json`, `flate2`, `miniz_oxide`, the text-width crates
  (`unicode-width`, `unicode-segmentation`, `unicode-truncate`),
  `compact_str`, `hashbrown`, `lru`, `kasuari`, `itertools` and `memchr`
  build at `opt-level = 2`. The tests draw every screen at many sizes
  through ratatui's buffers and spent their time there. Measured with
  the gate profile (`cargo nextest run --workspace --profile gate -E
  'package(kiseki-tui)'`, 378 tests, 16 cores, other builds running,
  load average 22 to 38): 79 s wall and 9.5 CPU-minutes before, 27 s and
  2.6 CPU-minutes after; the slowest test went from 54 s to 25 s, and 16
  tests of 10 s or more became 3. `kiseki-cli`'s
  `resonance_through_the_binary_and_the_console` went from 42 s to under
  10 s. The rebuild after an edit costs nothing visible: `cargo nextest
  run --workspace --no-run` after touching a file of `kiseki-api` took
  31 s wall and 35 CPU-s user with the entries, 28 s and 33 without;
  after touching one of `kiseki-cli`, 28 s and 36 with, 30 s and 42
  without (load average 18 to 47 from other work, so the noise is larger
  than the difference).
- **One test binary per large crate** ("nextest only" above): an edit to a
  library relinks one binary instead of dozens.
- **Niced everyday checks.** The check scripts run at `nice -n 10`, also
  in a validation run of the gate; a landing (`land`) runs them, and its
  serial step, at normal priority, so the run that advances `main` gets the CPU first
  (`scripts/checks-lib.sh` and the gate, `KISEKI_CHECK_NICE`: an integer 0
  (off) to 19). In the gate the firmware and Miri parts run lower than the
  host tests beside them.
- **The longest tests first.** `[[profile.gate.overrides]]` in
  `.config/nextest.toml` gives the two longest tests (over two minutes
  each) a `priority`, so `cargo test-gate` ends with the others instead of
  waiting for them. A new test of that length joins them.
- **Tests selected by change.** `scripts/affected-filter.sh` maps what
  the branch changed (`jj diff --from 'heads(::@ & ::main)' --to @`, or
  `KISEKI_AFFECTED_REV` as the start) to a nextest filter: the crates
  with a changed path under `crates/<crate>/` and their reverse
  dependencies, `rdeps(=a) | rdeps(=b)`. A crate's own `Cargo.toml` is
  the exception: it can turn on a feature of a dependency other crates
  share, and cargo unifies features across the workspace's test build, so
  it selects every test. A changed path outside a single crate's
  directory that is not documentation (configs, board files, `fw/`,
  `web/`, `scripts/`, the files in `docs/user/examples/`, `Cargo.toml`,
  `Cargo.lock`, `.cargo/`, `.config/`) selects every test, because tests
  read those files or they change the build. Documentation is what
  `docs-land` accepts (above): a regular `*.md` file, or `*.txt` outside
  `crates/`, `fw/`, `web/`, `data/` and `.config/`. A diff of
  documentation only selects no test and no doc-test; clippy, fmt and
  the no_std build still run. No change at all selects every test. A
  selection that holds no test passes (nextest warns). The filter's own
  checks, `scripts/test-affected-filter.sh` (synthetic diffs through
  `--stdin`), run with fmt and clippy in `check-host.sh lint`. The landing gate (`land`) always runs this
  selection; a validation run does with the word `affected`, for
  iterating (the check before review stays the full validation run). The
  word `full` runs every test instead. The filter prints what it chose and
  why, and the gate's summary repeats it.
  - The doc-tests run in full even then. `cargo test --doc` selects crates
    only by `-p`, and a subset of packages resolves other features of
    their dependencies, so it would build a second copy of them next to
    the workspace's ("Iterate in the workspace's feature set" above), which
    costs more than the doc-tests the selection would leave out.
  - fmt, `cargo clippy --workspace --all-targets` and the no_std build run
    in full, so every crate and every test still compiles.
  - **The sweep tier** (`.config/sweep-tier.txt`): exhaustive test
    binaries whose inputs are their own crate and a few named inputs (a
    crate, or a path such as another crate's test fixtures). In a
    selection they run only when one of those inputs changed; a change
    that selects every test runs them too. The inputs are closed under
    dependencies (an input crate's workspace dependencies are inputs). The
    members are the `kiseki-gui` binaries `calibrate`, `fit`, `glance`,
    `layout`, `questions`, `reach`, `rotate`, `screens` and `stop`, with
    the inputs `kiseki-api`, `kiseki-time`, `kiseki-kdl`, `kiseki-term`
    and `crates/kiseki-tui/tests/fixtures/`: they drive the library
    through its view, platform, touch queue and request queue, which use
    no code of `kiseki-cli`, `kiseki-tui` or `kiseki-httpd`. The
    `kiseki-gui` test `tests/sweep_inputs.rs` keeps the table honest: it
    fails when a line names a binary that is not a test target of the
    crate, when a sweep names a crate outside its inputs, reads (through a
    `"../` path literal) a file of another crate or a documentation file
    that is not a declared input, when an input's dependency is missing,
    when a library module other than the known ones (the session, the
    touch thread, start-up, the preview, the settings file read) uses one
    of the crates left out, or when a sweep or any other library module
    names an item through which those modules reach them. It reads the
    sources, so it is a heuristic, not a proof; its doc comment lists
    what it does not see. `settings` is not a
    sweep: it reads the settings file through `kiseki-tui`'s bounded read.
    `e2e` and `startup` run the daemon or the client: never sweeps.
  - **The backstop** is a scheduled nightly run of every check on
    `main`, in a workspace of its own (created once, from the main
    checkout: `jj workspace add --name nightly -r main ../kiseki-ws-nightly`):

    ```
    cd ../kiseki-ws-nightly && jj new main && scripts/landing-gate.sh full all
    ```

    `full` runs every host test (`cargo test-gate`, then the whole serial
    step), `all` the firmware, web and Miri checks. It is a validation
    run: it never moves `main`, and waits for the gate lock like any
    other. Exit 0 passed, 1 a check failed, 75 the lock wait ran out. A
    failure means `main` is broken in a way no landing's selection saw: it
    is reported to the user and filed as a `bug` issue, and fixing it
    comes before the next landing. The coordinator schedules the run.
- **No compiler cache between workspaces** (`docs/decisions.md`). sccache
  0.21 with `SCCACHE_BASEDIRS` set per workspace (it is read per compile,
  so one server would serve every workspace) was measured on 32 cores
  (K-839, 2026-12-15). A fresh workspace with the cache warmed by another
  got 151 of 155 cacheable compiles as hits, yet its test build (`cargo
  nextest run --workspace --no-run`) took 42.8 s and 628 CPU-s against
  39.1 s and 589 CPU-s without the wrapper. The dependencies are 220 of
  352 units but 65 of 360 unit-seconds, and all of them have finished 6 s
  into the build; the critical path is workspace members, which are
  incremental and so never cached, and test binaries, which are linked.
  An edit to `kiseki-machine` rebuilds in the same time either way
  (about 4.9 s). Clippy's dependency builds hit as well (152 of 156)
  and gain nothing either: 22.7 s against 23.1 s. Of 153 dependency rlibs, 19 (every
  dependent of a proc-macro, e.g. `serde`, `thiserror`, `postcard`)
  differ between two workspaces in the crate hashes they record, so a hit
  is not the rlib the workspace would build; in release builds, workspace
  members are cached too, where `env!("CARGO_MANIFEST_DIR")` would carry
  the other workspace's path. Firmware builds (`fw/`) would not see a
  user-level wrapper anyway: `fw/.cargo/config.toml` sets its own
  (`rustc-remap.sh`) and `cargo fw` removes `RUSTC_WRAPPER`.

## Running a printer on the simulator

```sh
cargo run -p kiseki-printer -- check --config configs/printers/ender3-skr-mini-test-fixture.kdl
cargo run -p kiseki-printer -- exec --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim --sim-start 20,20,3 \
    M17 G28 "G1 X100 Y100 Z10 F6000" M114
cargo run -p kiseki-printer -- serve --config configs/sim/corexy-4z-ebb36.kdl --sim --sim-pty   # daemon, devices on ptys;
cargo run -p kiseki-cli -- console                                                 # its interactive client
cargo run -p kiseki-printer -- exec --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim --sim-start 20,20,3 \
    --file data/test-data/square.gcode --stats   # virtual time: machine time, wall time, speed-up
cargo run --release -p kiseki-printer -- exec --config configs/sim/corexy-4z-ebb36.kdl --sim --sim-start 150,150,10 \
    --unknown warn --file data/test-data/test-print.gcode --stats   # motion statistics, segment rates
cargo run --release -p kiseki-printer -- run --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim \
    data/test-data/test-print.gcode  # print job: progress line, Ctrl-C cancels, a second Ctrl-C estops
cargo run --release -p kiseki-machine --example shaping_experiment   # offline input shaping numbers
```

`data/test-data/test-print.gcode` is generated by `cargo run -p kiseki-gcode
--example gen_test_print > data/test-data/test-print.gcode` (8 layers: circle
perimeters of 0.1 mm chords, a boss of 0.05 mm chords, a rounded square,
zig-zag infill, retractions and z-hop travel; 23 k lines).

With `--sim`, the one-shots (`check`, `run`, `exec`) run in **virtual
time** (as fast as the CPU allows; `--sim-seed N` seeds the simulated link
jitter; `--sim-pace N` holds it to N times real time); the daemon, `--sim-pty`
and `--sim-realtime` run in real time (`--sim-scale` applies there only).
`docs/user/14c-other-command-line-tools.md` has the full grammar.

Firmware: images are built only with `cargo fw` from the top directory
(`docs/user/04-building-firmware.md`); every checked image is a test
config in `fw/test-configs/`:

```sh
cargo fw build --board btt-skr-mini-e3-v3.0                # one board (board mode)
cargo fw build --test-config fw/test-configs/eddy-usb.kdl                 # one test config (RP2040, BTT Eddy USB with its probe; docs/rp2040.md)
cargo fw clippy --test-config fw/test-configs/skr-precise-ring.kdl                    # clippy on it
cargo fw plan --test-config fw/test-configs/skr-precise-ring.kdl                     # its checks (`test:`) and the equivalent command (`same as:`)
scripts/check-fw.sh skr-precise-ring eddy-usb                           # build and check some test configs as the firmware check does
(cd fw && cargo fmt --check && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)
```

### CAN

SocketCAN support is always built on Linux (`cfg(target_os = "linux")`,
no cargo feature); on another host a config with a CAN device is refused
at bring-up. The tests that need a real `vcan` interface are `#[ignore]`d
(reason "needs a vcan interface: ...") and run only when asked. They keep
`-p` and `cargo test --test`: the "never `-p`" rule is for the merged
`integration` binaries, and `kiseki-host` and `kiseki-link` still have one
binary per file:

```sh
sudo ip link add dev vcan0 type vcan && sudo ip link set up vcan0
cargo nextest run -p kiseki-link -p kiseki-host --run-ignored only -E 'test(/vcan/)'
# or with cargo test:
cargo test -p kiseki-link --test socketcan_vcan -- --ignored
cargo test -p kiseki-host --test triggered_links -- --ignored vcan    # relay over vcan + pty
cargo test -p kiseki-host --test vcan_sim_process -- --ignored        # ks-sim process + host on one vcan
```

Run with the interface missing, they print `SKIP` and pass. `KISEKI_VCAN`
picks another interface name.

Real CAN bus (EBB36 CAN firmware, `fw/README.md` "CAN link"): the OS sets
the bit rate, which must equal the firmware's `can-bitrate` and the
printer config's `link "can" bitrate=`. These lines last until the adapter
leaves USB (a Kiseki mainboard's CAN bridge: every reset); the setup that
survives it is systemd-networkd (`docs/user/03j-can-adapter.md`,
"Setting up the interface so that it survives a reset"):

```sh
sudo ip link set can0 type can bitrate 1000000
sudo ip link set can0 txqueuelen 128     # default 10: bursts hit ENOBUFS
sudo ip link set up can0
cargo run -p kiseki-device -- devices --can can0
ip -details -statistics link show can0   # error state and counters
```

The host's SocketCAN path needs nothing board-specific: framing,
discovery and timeouts are the same as on vcan (`DiscoveryOptions::for_bitrate`).

## Time in tests

Tests run in virtual time unless they are about real threads or real
links. The rules, fail-fast worlds, the tests that run in real time on
purpose, and where every test lives:
[`docs/dev/10-simulator-and-tests.md`](dev/10-simulator-and-tests.md)
"End-to-end tests in virtual time" and "Where the tests are".

## Lints policy

Workspace `Cargo.toml`: `unsafe_code = forbid`, `missing_docs = warn`,
`unused_must_use = deny`; clippy `unwrap_used`, `expect_used`, `panic` warn
(allowed in tests); `needless_range_loop` is allowed workspace-wide (indexed
loops stay where they read better). Any clippy warning on the host workspace
fails `scripts/check-host.sh` (`-D warnings`), and so the landing gate; fix
it rather than `#[allow]` it (the allows on test modules are the exception).
No toolchain is pinned, so a lint added in a new stable clippy can fail the
strict check on unchanged code; fix it (or allow it workspace-wide on the
user's word) when that happens. The firmware clippy (`cargo fw clippy`
in `scripts/check-fw.sh`) is strict for `kiseki-fw-f042` and the crates it
is built from, `kiseki-fw-support` among them; the other two firmware
crates may still warn. Device crates (`kiseki-motion-eval`, `kiseki-fw-core`,
`kiseki-link::can`) additionally warn on `indexing_slicing` and
`arithmetic_side_effects`: no panics on any input; errors are typed replies
or faults. Device crates are no_std, no alloc. Firmware profiles: `docs/dev/11-build-system.md` "Profiles and
optimisation level".

## CLI messages

What the programs print is read by a person at a terminal, so it is short
(K-733):

- One fact per line, no reasoning chains and no parenthetical asides. The
  line says what happened, not why the tool decided it.
- A blank line between phases; never repeat what an earlier line already
  said (the device path, the id, the image).
- A banner of one line per program (`Kiseki Printer 0.2.4`), then what it
  works on (`Using config: <path>`).
- Three styles, through `kiseki-term` (`bold`, `notice`, `failure`, on
  `anstyle`): **bold** for the thing the line is about (a path, a device,
  a hash), yellow for a notice the user should read, red for a failure.
  Styles are always written into the strings; the output goes through
  `kiseki_term::StdTerm::stdout()` / `stderr()` (or `kiseki_term::stdout()`
  / `stderr()`, `anstream`'s streams), which strip them per stream when
  that stream is not a terminal or `NO_COLOR` is set (`CLICOLOR_FORCE`
  keeps them even in a pipe, but `NO_COLOR` wins over it), so tests, pipes and log files see plain text, and stdout
  piped with stderr on a terminal colours only stderr. Text that leaves
  for the API, the daemon's state, a log or `--print` is plain
  (`kiseki_term::plain`, or a `Message`'s `Display`); `plain` removes
  every control sequence, not only styles, so a config value or a device's
  text cannot carry one into the API.
- Never `println!` / `eprintln!`: they panic on a closed pipe
  (`ks-device ... | head -1`) or a hangup, which would skip a command's
  cleanup. Plain lines use `kiseki_term::outln!` / `out!` / `errln!` /
  `err!`, which write to the stripping streams and ignore a failed write;
  a loop that prints forever checks the write's result and ends
  (`ks monitor --plain`).
- A script or test that captures and parses a program's output sets
  `NO_COLOR=1` (`scripts/check-fw-config.sh`, `scripts/deploy.sh`;
  nextest runs every test with it, through `scripts/nextest-setup.sh`),
  so a `CLICOLOR_FORCE` in the environment cannot put escapes into the
  parsed text. The tests of the colour choice run the program on a pty
  (`script`) with `TERM=xterm` and `CLICOLOR*`/`NO_COLOR` removed from the
  child. The one raw escape is `ks-printer run`'s progress line
  (`\r...\x1b[K`, written to `std::io::stdout()`): `NO_COLOR` does not
  remove it.
- Write with `let _ = writeln!(stream, ..)` (or a `Term`), never
  `println!`/`eprintln!`, nor anstream's own macros: after a hangup the
  write fails with EIO and the macro panics. The CLI crates (`ks-printer`,
  `ks`, `ks-fw` and its flash step) warn on `clippy::print_stdout` and
  `print_stderr`; `ks-device` warns too, with an `allow` on each function
  that still has its older unstyled `println!` lines.
- A hazard is stated calmly, in proportion and once, with what to do about
  it (`docs/writing.md`): no capitals.
- A question is one line: `Continue? [y/N]`; the lines above it say what
  is about to happen.
- A failure is a short first line, then at most a few lines of state and
  one `help:` line with the way out; lists come last, indented under
  their own heading (`Katapult nodes on can0:`). Facts that hold for a
  whole class of exits (`Nothing was touched.` for a refusal, `Nothing was
  written.` for one after the board was reset or its node id set) are
  printed once by the program, not repeated in every message.
- A message is a `kiseki_term::Message` (level, an optional location,
  text, details, one `help`, a list), rendered the same way everywhere:
  the first line coloured (red error, yellow warning or notice), the
  details, `  help: ...` indented, the list last under its heading. The flash
  step's `kiseki_flash::Failure` carries one (`Failure::message`), built
  with `Message::error(..).detail(..).help(..).list(heading, items)`;
  `cargo fw`'s `report()` prints it with `Term::message`.
  Diagnostics (`kiseki-kdl`, `Diagnostic::message`): **`file:line:col:`**
  then yellow `warning` or red `error`, a short message, and at most one
  short `help:` line; no help that only restates the message.

## Developing for a printer host that cannot build

The Trident's host is a Raspberry Pi CM5 (aarch64, Debian 12, glibc 2.36,
4 GiB RAM, a 16 GB eMMC). Nothing is built on it ([decisions](decisions.md)
"Scope and process"): the host programs are cross-built here with
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) for
`aarch64-unknown-linux-gnu.2.31`, copied with rsync and run over ssh.
Linking against glibc 2.31 (not the CM5's 2.36) lets the same binaries run
on older printer hosts too (Debian 11); a newer glibc runs them unchanged.
The
printer host needs ssh and rsync only: no Rust, no zig, no Node. The host
dependency tree has no C library (USB through `nusb`, serial and SocketCAN
in Rust, probe-rs an external program), so zig only links.

Once on the development machine:

```sh
cargo install cargo-zigbuild --locked
rustup target add aarch64-unknown-linux-gnu
# zig: from ziglang.org or a version manager; cargo-zigbuild finds it on PATH
```

The ssh host below (`bigfoot`, the Trident's CM5) is an example; the scripts
take any host and hard-code none.

**Deploy** (`scripts/deploy.sh HOST [PRINTER.kdl]`, `--help` for the
switches): cross-builds `ks-printer`, `ks`, `ks-tui`, `ks-gui`,
`ks-device` and `ks-fw` (release), builds the firmware image of every
device of the config (`cargo fw build --config PRINTER.kdl --device NAME
--out DIR`; the devices come from `cargo fw plan` of the config, which
skips one without firmware, such as a process of the host), builds the
web app (`web/dist`; the daemon serves it from files, found next to its
binary, so it is copied) and copies all of it with `configs/` to
`HOST:~/kiseki-dev/<id>/`. The config must be under `configs/` (only
that is copied); a relative path is taken from the directory the script
is run in.

```
~/kiseki-dev/<id>/bin/            the six host programs
~/kiseki-dev/<id>/fw/             <printer>-<device>.elf per device
~/kiseki-dev/<id>/configs/        configs/ of the tree (boards, printers, sim), plus host-written files
~/kiseki-dev/<id>/web/dist/       the web app
~/kiseki-dev/<id>/DEPLOY          id, build time, config, commit
~/kiseki-dev/<id>/CONFIGS.sha256  checksums of the configs/ files this deploy shipped
~/kiseki-dev/<id>/COMPLETE        written last: only a directory with it is a deploy
~/kiseki-dev/current -> <id>      switched atomically after the copy
```

`<id>` is `<jj change>-<commit>` of the working copy (of its parent when the
working copy is empty), with `-dirty` when the working copy has changes,
and `.2`, `.3`, ... when a directory of that name exists already (a
redeploy of the same tree with other switches, or after a rebuild). A
deploy never writes into an existing deploy, `current` least of all: rsync
copies into a fresh `~/kiseki-dev/.stage-*` (`--link-dest` against `current`),
and only when rsync exits 0 is the copy finished on the host (host-written
config files carried over, `COMPLETE` written), renamed to its final name
and made `current`. A failed or interrupted copy leaves `current` as it
was; its staging directory is removed by a later deploy (after an hour).
Pruning and the count of `--keep N` (default 5, `current` included) see
only directories with `COMPLETE`. Files are compared by checksum and their
time stamps are not kept, so a file the current deploy has with the same
content is hard-linked, not sent, whatever its time stamp (`configs/` is
the exception: each deploy has its own copy, so an edit on the host stays
in that deploy). `--no-build` deploys what is built and says so in
`DEPLOY` (the programs are not checked against the commit; the firmware's
build hash still is, at bring-up); `--no-fw` and `--no-web` leave those
out; `--dry-run` builds nothing but the firmware images (it implies
`--no-build`), shows what rsync would copy and changes nothing on the host.

`KISEKI_DEPLOY_DIR=NAME` puts the deploys in `~/NAME` instead; set it for
`scripts/remote-run.sh` (below) too. `~/kiseki` is left to a release
(`scripts/install.sh`).

**Files written on the host.** A deploy replaces `configs/` wholesale. A
file under `current/configs/` that the tree does not have (written on the
host: the saved data `<printer>.saved-data.kdl` with the calibrations,
written next to the config) is carried into the new deploy, and the deploy
lists it. A file the tree also has, changed on the host since the last
deploy shipped it (told by `CONFIGS.sha256`) and different from the tree's
version, is a host edit: the deploy refuses and lists those files; copy
them back into the tree, or deploy with `--overwrite-host-edits`, which
ships the tree's version and keeps the host's beside it as
`<file>.host-edit-<old id>` (carried on by later deploys like any host
file). A deploy made before `CONFIGS.sha256` existed cannot tell host edits
from changes in the tree; the next deploy says so and replaces them. Edit
configs in the tree, not on the host.

```sh
scripts/deploy.sh bigfoot configs/printers/trident-manta-ebb36.kdl
ssh bigfoot 'cd ~/kiseki-dev/current && ./bin/ks-printer check --config configs/printers/trident-manta-ebb36.kdl'
ssh -t bigfoot 'cd ~/kiseki-dev/current && ./bin/ks tui'
```

The binaries need glibc 2.30 at most (`aarch64-linux-gnu-objdump -T
bin/ks-printer | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1`).

The programs find the deploy's own `configs/` by themselves, so a printer
config kept elsewhere, such as `~/.config/kiseki/printer.kdl`, needs no
`--board-dir` or `--include-dir`. A deployed image is flashed with
`~/kiseki-dev/current/bin/ks-fw flash --device NAME`, which asks before it
uses the image.

**Release package** (`scripts/build-release-package.sh TARGET
[--id ID] [--bin-dir DIR]`, `--help`; K-722): the same
cross-build for any target
(`aarch64-unknown-linux-gnu.2.31`), packed with `configs/`, `web/dist/` and
the firmware source into `target/release-package/kiseki-<id>-<TARGET>.tar.gz`
(`<id>` as a deploy's). The host crates under `crates/` are the path
packages of `cargo metadata` in `fw/` (no hand-kept list), the root
`Cargo.toml` comes along for their inherited fields, and only files jj
tracks are copied (no `fw/target`, no saved data). The crates.io
dependencies of `fw/` are not in it: `--fw-deps` in place of the target
makes `kiseki-<id>-fw-deps.tar.gz`, one for every target, which unpacks
over the package for firmware builds without a network. It holds
`cargo vendor`'s `fw/vendor/`, and its source replacement in the package
root's `.cargo/config.toml` with `directory = "fw/vendor"`;
`fw/` stays as in the checkout, so the firmware source id in the saved
images' keys is the same with and without it. The packaged `ks-fw` builds
against the package (`fw/README.md`, "Which tree") and saves every image
it builds in `firmware-builds/<YYYYMMDD>-<id>/` of the data directory
(`$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else
`~/.local/share/kiseki`; its cargo target directory is `fw-target/`
there), which `ks-fw flash` and `ks-fw debug-run` then use instead of
building (`fw/README.md`, "Saved builds"; made on first use, outside the
package, so an upgrade carries nothing but configs).
A Linux package also carries `ks-gui` (`-p kiseki-gui` joins the build);
its binary is GPL-3.0 because it links Slint, so the package has a
`NOTICE` saying which licence covers which program and where the source
of `ks-gui` is (the repository at the commit `RELEASE` names), the
GPL-3.0 text (`crates/kiseki-gui/LICENSE-GPL-3.0`) and the font's OFL
under `licences/`. `scripts/third-party-notices.py` writes
`licences/THIRD-PARTY-<program>.txt` for every program: the crates.io
crates of `cargo tree -e normal --target <triple>` under its package,
with every packaged package selected at once (features unify as in the
one build; `--no-dedupe`, since cargo tree otherwise lists a shared
crate under the first root only), their licence expressions, and the
licence files of their registry directories (`LICENSE*`, `LICENCE*`,
`COPYING*`, `NOTICE*`, `UNLICENSE*`, `LICENSES/`), each text once per
file. A crate that ships no licence file takes its texts from
`scripts/licence-texts/<name>-<version>/`, copied from its repository at
the released version (`scripts/licence-texts/README.md` says where each
came from); a crate with neither stops the script with an error naming
it, so no package is made with a licence text missing. A new version of
such a crate needs its texts copied again. It reads the tree rather than `cargo metadata`'s resolve, whose
features are those of the whole workspace with its build and dev
dependencies, and which names about 190 more crates for `ks-gui`.

**Release workflow** (`.github/workflows/release.yml`, K-771): a pushed
tag `v*` builds the package for `x86_64-unknown-linux-gnu.2.31`,
`aarch64-unknown-linux-gnu.2.31` and `aarch64-apple-darwin`, and the
`fw-deps` package, named by the tag (`--id`), and publishes them with
their `SHA256SUMS` as the tag's GitHub release. All files are attached before the release is published, so
that GitHub's immutable releases can be on. Before the tag, set the
release's number as `version` in the root `Cargo.toml` and `fw/Cargo.toml`,
with the lock files (`cargo metadata` in the root, `fw/` and
`fw/step-time-bench/` updates them), and land it: the programs and the
firmware show that number. To write the release notes
first, save the release as a draft, then push the tag: the workflow fills
the draft and you publish it. Do not publish a release by hand before the
workflow has run: with immutable releases it can take no files any more.
Re-running replaces the files of a draft, or of a release that is not
immutable. It never publishes a draft, also not one that a broken-off run
left behind: publish that by hand. The workflow also attests the packages' build provenance
(`actions/attest`; the [installer page](user/14d-installer.md) says how to
check it). Actions that are not GitHub's own are pinned to a commit, with
the version in a comment; update both together. A run by hand
(workflow_dispatch) keeps the packages as run artifacts, named by the
commit. CI checks out with git, so the script uses git when there is no
jj working copy (the files git tracks, the commit). The Linux programs
are cross-built in the script with cargo-zigbuild; the macOS ones are
built natively on a macOS runner and packaged there with `--bin-dir`,
with Homebrew's GNU tar, coreutils and rsync first on `PATH` (the script
wants them; macOS ships bsdtar and openrsync). Before packaging,
`scripts/sign-macos.sh` signs the macOS programs with a Developer ID
certificate and has Apple notarize them. Its secrets
(`scripts/sign-macos.sh --help` lists them) are in the GitHub
environment `release`, which admits only `main` and tags `v*`, so a run
by hand on another branch builds no macOS package. Without the secrets a
tag fails and a run by hand packages unsigned programs with a warning. A
bare program cannot carry its notarization ticket: Gatekeeper asks Apple
for it, so the first start of a program downloaded with a browser needs
a network. The packages build side by side; publishing waits for every
one, so a release gets all its packages or none. On macOS, `ks-fw flash`
refuses CAN (SocketCAN) and RP2040 PICOBOOT, which are Linux only.
The Windows package is cross-built with the Linux ones and holds only
`ks-fw`: the other programs do not build there (K-772), and `ks-fw` leaves
out flashing. The job `test-windows` installs it with `scripts/install.ps1`
on a Windows runner, with no Rust or compiler on `PATH`, and builds a
firmware request that the Linux package made; publishing waits for it. The
host checks run clippy on `ks-fw` for Windows
(`rustup target add x86_64-pc-windows-gnu`).

Flashing from the printer host: the deployed `ks-fw` is `cargo
fw` without cargo; `ks-fw flash` offers the deploy's own images, and
`ks-fw flash --elf FILE` writes any prebuilt image
(docs/user/05-flashing.md).

**Run one binary on the host** (`.cargo/config.toml` sets
`scripts/remote-run.sh` as the runner of `aarch64-unknown-linux-gnu`): it
copies the binary to `HOST:~/kiseki-dev/run/bin/` and runs it over ssh in
`~/kiseki-dev/current`, so relative config paths resolve against the last
deploy. That deploy may be of another tree: the binary is this tree's, the
configs, `fw/` and web app are the deploy's (a changed config format then
fails to load; the firmware build hash still guards bring-up). Without a
deploy it says so and runs in `~/kiseki-dev`. `KISEKI_REMOTE_HOST` names the
host; unset, the runner refuses. When stdin is a terminal the program gets
one on the host (`ssh -t`; stdout and stderr then both come through it):
Ctrl-C reaches it, and a dropped connection hangs it up. When stdin is not
a terminal (cargo test, nextest, a script) the program runs with stdin from
`/dev/null` under a small wrapper that stops it (SIGTERM) when the
connection closes, and a Ctrl-C here closes the connection: no program is
left running on the host either way. Binaries not run for two days are
removed from `run/bin/`. cargo-zigbuild's `run` is a command of the
`cargo-zigbuild` binary, not of `cargo zigbuild`:

```sh
KISEKI_REMOTE_HOST=bigfoot cargo-zigbuild run --release \
    --target aarch64-unknown-linux-gnu.2.31 -p kiseki-device -- --serial /dev/ttyACM0 identify
```

**Tests on the host.** `.cargo/config.toml` also sets the target's linker
to `scripts/zig-cc-aarch64.sh` (zig through cargo-zigbuild, glibc 2.31), so
plain cargo commands build for the Pi too. Without anything installed there,
cargo's runner runs test binaries on it one after the other:

```sh
KISEKI_REMOTE_HOST=bigfoot cargo test --target aarch64-unknown-linux-gnu -p kiseki-motion-eval
```

For nextest, build an archive here and run it there; the host then needs
the `cargo-nextest` binary (a prebuilt aarch64 Linux release from
nexte.st, 0.9.123 or newer, copied to `~/kiseki-dev/` for example; it runs
without cargo).
Turn debug info off: with it the whole workspace archives to 2.2 GB, without
it to 236 MB (`-p` keeps it smaller still):

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_STRIP=debuginfo \
  cargo nextest archive --workspace --target aarch64-unknown-linux-gnu \
    --archive-file target/kiseki-tests-aarch64.tar.zst
rsync target/kiseki-tests-aarch64.tar.zst bigfoot:kiseki-dev/
# on the host, from a directory holding the source tree's files the tests read:
~/kiseki-dev/cargo-nextest nextest run --archive-file ~/kiseki-dev/kiseki-tests-aarch64.tar.zst \
    --workspace-remap ~/kiseki-dev/src -E 'package(kiseki-motion-eval)'
```

Tests that read files of the source tree (configs, fixtures) need those
files under the remapped workspace (rsync the tree without `target/`;
nextest reads `.config/nextest.toml` from there, and runs every test
through `scripts/` of that tree). The serial step (`--profile realtime`)
there also needs `flock` on the host, which then holds the lock itself;
tests built with absolute `CARGO_MANIFEST_DIR` paths see this machine's
paths and fail there.


## Real-time priority for the relay threads

A real machine's relay (hub) threads ask for `SCHED_FIFO` priority 10 by
default (`machine { realtime-priority #false }` in the printer config or
`ks --no-rt` turns it off; simulators never ask). Without the
privilege the threads run normally and the CLI prints one note. To grant it
to the user that runs the host:

```sh
# /etc/security/limits.d/kiseki.conf (log in again afterwards)
<user>  -  rtprio  20
# check: ulimit -r   (prints 20)
```

or give the binary the capability (applies to anyone running it):

```sh
sudo setcap cap_sys_nice=ep target/release/ks
```

Under systemd: `LimitRTPRIO=20` (or `AmbientCapabilities=CAP_SYS_NICE`) in
the unit of a system service. A user unit cannot go above the limit of the
user manager, which reads `limits.d` when it starts: restart it
(`sudo systemctl restart user@$(id -u)`, which stops every service of the
user) or the computer. Tests and the simulator never request it.
