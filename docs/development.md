# Development

## Checks

The checks are scripts (each step under `timeout 600`, stopping at the
first failure). Each prints every step's duration and ends with the steps
of 10 s or more and the total; agents report these numbers (`AGENTS.md`
"Checks and tests") so the cost of the checks can be tracked:

| script | contents |
|---|---|
| `scripts/check-host.sh [gate \| affected]` | the host workspace block below: tests (`cargo test-quick`; `gate`: `cargo test-gate`; `affected`: `cargo test-quick` limited to the changed crates and their dependents, "Test speed"), doc-tests, clippy, fmt, the device crates' no_std cross-build |
| `scripts/check-fw-config.sh` | `cargo fw plan ...` for every board, printer config device and build option, and the flash plans; builds no image |
| `scripts/check-fw.sh [full] [--out DIR] [NAME...]` | the firmware workspace: the test configs of the normal set or of every variation ("Firmware checks: normal and full" below); `--out DIR` keeps each image in `DIR/<name>/`, `NAME` builds only those files |
| `scripts/check-web.sh` | `npm ci`, check, lint, test, build in `web/` |
| `scripts/check-miri.sh` | the two Miri lines (landing gate only) |
| `scripts/landing-gate.sh [WORD...]` | the landing gate, one at a time ("The landing gate" below) |

Host workspace (repo root; `fw/` is a separate workspace and not included):

```sh
cargo test-quick                           # everyday: every test except the slow ones and the serial step's ("Slow tests" below)
cargo test-gate                            # every test except the serial step's; landing gate, and tasks in a slow test's area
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
machine while passing alone (beans ksk-g92r, ksk-74xx). The `realtime`
test group did not help: it keeps those tests apart from each other, not
from the rest of the suite. Neither parallel run contains them; the step
runs them one at a time with nothing else of the suite running. Run it on
its own, never next to another test run. A failure in it on a quiet
machine is a real failure to diagnose, not to rerun. When it fails, record
the load average (`uptime`) and the failure output in the test's flake
issue (the Lific issues of beans ksk-74xx or ksk-g92r). If other work was
loading the machine, run the step once more when it is quiet; a failure on a quiet machine stands. The tests
are listed in "Slow tests" below.

**The machine-wide lock.** Inside one invocation `test-threads = 1` keeps
the step's tests apart; across invocations (two agents in two workspaces
running the step at once) a lock does. Every test of the `realtime`
profile runs under the nextest wrapper script `scripts/realtime-lock.sh`
(experimental nextest wrapper scripts, `[experimental]` in
`.config/nextest.toml`; nextest 0.9.123 or newer is required, an older one
stops with a version error). The wrapper holds an exclusive `flock` on
`/tmp/kiseki-realtime-<uid>.lock` (`<uid>` from `id -u`) for that one test
and releases it when the test process exits, so two steps started at once
interleave test by test and never run two of these tests at the same
moment. Only running takes the lock: `cargo nextest list` does not, and
`default` and `gate` have no wrapper.

- *Why that path:* it is the same for every workspace and agent of a user
  whatever their environment (`$XDG_RUNTIME_DIR` is unset outside a login
  session, for example under cron or some sandboxes, and a fallback would
  split the lock in two), it is outside every
  workspace, `target/` and `~/.cache`, and `/tmp` always exists. The lock
  is per user: two users on one machine do not wait for each other, and
  another user cannot hold yours. A sandbox with a private `/tmp` does not
  share it with processes outside the sandbox.
- *A wait* prints, in the test's output,
  `realtime-lock: HH:MM:SS waiting for /tmp/kiseki-realtime-1000.lock ...`
  and then `... got the lock`. nextest shows a passing test's output only
  with `--no-capture`; a failing one's always. The wait counts as the test's
  time: its duration in the PASS line includes it, and nextest's 60 s SLOW
  report and 300 s kill include it. The wrapper gives up after 240 s,
  prints `gave up after 240 s waiting for ...; the test did not run` and
  fails the test (exit 75); a wait that runs out never passes. One run of
  the step takes about 41 s and its longest test about 22 s, so the longest
  test still finishes under the 300 s kill after a full wait. Waiters are
  not served in the order they came (`flock` is not first-come-first-served):
  two steps at once alternate test by test, but with three or more a test
  can lose the lock each time it is released and run out of the 240 s even
  though the other steps' work would fit in it. Such a failure says nothing
  about the test: rerun the step when fewer steps are queued. (A test that
  itself exited with status 75 would also be reported as "gave up"; no
  Rust test does, a panic exits 101.)
- *A stuck or stale holder:* the lock is held by the `flock` process that
  runs the test (the test is its child) and is released when the test
  exits or is killed; the test runs with the lock's descriptor closed, so a
  process the test leaves behind does not hold it, and a lock file left in
  `/tmp` holds nothing. If a step keeps waiting,
  `fuser -v /tmp/kiseki-realtime-$(id -u).lock` (or `lsof`) names the
  waiting and holding processes, all of them `flock`. The holder's child is
  the test: `ps -o pid,args --ppid <flock pid>` shows the test binary and
  its test name, `ps -o pid,args -p $(ps -o ppid= -p <flock pid>)` the
  wrapper, and `ls -l /proc/<flock pid>/cwd` the crate directory, and so the
  workspace, it runs in.
  Let it finish, or kill that step (nextest stops the whole process group,
  `flock` included).
- *Failures of the wrapper* fail the test, never pass it: `flock` missing
  or the lock file not creatable print a `realtime-lock:` line and exit 1.
  The test's exit status passes through (a test killed by a signal shows as
  exit 128 + the signal number rather than by the signal's name).
- *What the lock does not do:* it keeps serial steps apart from each other
  only. It does not protect the step from the load of builds and parallel
  test runs in other workspaces; "run it on its own" above still holds.

**nextest only.** The integration tests of `kiseki-machine`,
`kiseki-gcode` and `kiseki-printer` are one test binary per crate,
`tests/integration/main.rs` with each former `tests/<name>.rs` as the
module `<name>` (user decision 2026-12-09,
`docs/iteration-speed-proposal.md`): binary `integration`, tests named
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
workspace's, and every later edit compiles both (measured in
`docs/iteration-speed-proposal.md` §2.4).

### Two levels of checking

User decision 2026-12-01 ([decisions](decisions.md) "Scope and
process"; the rule itself is in `AGENTS.md` "Checks and tests").

| | everyday checks | landing gate |
|---|---|---|
| who, when | an agent validating its own work: builder, fixer, reviewer | once, on the rebased result, just before `main` is advanced |
| tests | `cargo test-quick` and the doc-tests | `cargo test-gate` and the doc-tests |
| serial step | `cargo test-realtime`, only by a task that touches its area ("Slow tests") | `cargo test-realtime`, as its own command after `cargo test-gate` has finished |
| Miri | no | both lines, only when the branch touches what they cover (`AGENTS.md` "Checks": `fw/kiseki-fw-support`, `kiseki-fw-core`, `kiseki-proto`, `kiseki-motion-eval`, `kiseki-link`, or the Miri lines themselves) |
| clippy, fmt, thumbv6m build, `cargo fw plan` lines | yes (`scripts/check-host.sh`, `scripts/check-fw-config.sh`) | yes |
| firmware, web | `scripts/check-fw.sh`, `scripts/check-web.sh` when the change touches what they build | the words `fw`, `web` (`fw-full` for a change to build options or board selection) |
| the whole | the scripts above | `scripts/landing-gate.sh` |

### The landing gate

`scripts/landing-gate.sh [fw|fw-full] [web] [miri|skip-miri] [land]` (`--help`), in
the branch's workspace, on the chain rebased onto the latest `main`:

1. It takes a lock (`flock` on `/tmp/kiseki-landing-gate-<uid>.lock`).
   When another gate holds it, it runs nothing, prints who holds it and
   what to do (wait about 30 s, check whether `main` moved, rebase if it
   did, run again) and exits 75. Without the lock several agents raced to
   land, each ran the long gate, found `main` had moved and started over.
2. It refuses to start (exit 3) when the working copy does not contain the
   current `main`, a commit between them is conflicted, or there is
   nothing to land; and (exit 2) when the branch touches what Miri covers
   and neither `miri` nor `skip-miri` was given. `skip-miri` runs no Miri
   and is only for a branch the user said to land without it; the summary
   says Miri was skipped. It notes `fw/`, `web/` or `kiseki-api`
   changes when `fw`/`web` were not given.
3. It runs `check-fw-config.sh`, `check-host.sh gate`, `cargo test-realtime`
   on its own, then the sets the words name, and prints each part's
   duration and the total at the end (also on a failure).
4. It fails (exit 3) when `main` or the working copy changed during the
   run.
5. With `land` (the working copy `@` must be empty; the tested commit is
   `@-`) it advances `main` to the tested commit before releasing the
   lock, so the next gate starts from the new `main`. Without `land` it
   prints the command to do it.

### Firmware checks: normal and full

Every firmware image a check builds is a **test config** file
(`docs/fw-test-configs-proposal.md`): `fw/test-configs/<name>.kdl` (normal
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
from another image by one option. `scripts/check-fw.sh` runs fmt and the
fw-support tests, then builds the **normal** set: the build tool's tightest
real image (`trident-tool`, EBB36 CAN) and, per chip family, the images of
the repo's printers and the most complete feature images (so every optional
feature, I2C, SPI, accelerometer, socket modules, CAN bridge, timed steps,
F1 USB, is in at least one built and linted image). For each file it runs
`cargo fw plan --test-config <file>` (reading the `test:` and `elf:` lines), the
build, `fw/check-tick-code.sh <elf>` at once when the header has
`tick-code`, and `cargo fw clippy` when it has `clippy`. The stack frame check of
the images with the stack below the statics (every STM32F103 image: no
frame over the budget that keeps an overflow's first write in the
reserved range below the SRAM, K-618) is part of `cargo fw` itself
(`fw/check-stack-frames.sh` after the link; the build fails with it), so
the build step covers it; its self-test `fw/check-stack-frames-test.sh`
runs with fmt and the fw-support tests. Both guards find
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
in `DIR/<name>/`; without it each build overwrites the last of its target
and profile in `fw/target`.

### Slow tests

Left out of `cargo test-quick` (the `default-filter` in
`.config/nextest.toml`; keep that list and this table in step). A task
that touches a test's area runs it itself before review, for example
`cargo nextest run --workspace --profile gate -E 'package(kiseki-machine) & test(/^thermal::/)'`;
everything else meets these tests at the landing gate. A test goes on the
list when it takes 10 s or more in the full parallel run. In the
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
their area runs `cargo test-realtime` (all of it, about 45 s) on its own.
A test goes in the serial step when it asserts an absolute wall-clock
bound and has a recorded failure under parallel load.

| test | area: a task touching this runs it |
|---|---|
| `kiseki-machine` `thermal`: `detachment_worst_cases`, `sensor_reading_low_is_caught_by_the_model`, `bed_heat_soak_does_not_fault_the_idle_hotend` | heaters, thermistors, controllers, the runaway monitor, device-side thermal safety (`kiseki-thermal`, the thermal parts of `kiseki-machine`, `kiseki-fw-core` and `kiseki-sim`) |
| `kiseki-machine` `periph`: `cooling_fan_holds_the_sensor_and_never_faults_when_it_cannot` | fans bound to a sensor or to the motors, temperature sensors without a heater |
| `kiseki-machine` `accel_share`: `the_hotend_holds_through_a_120_s_stream_that_outruns_the_can_path`, `supervision_of_the_streaming_toolheads_hotend_reacts_in_its_normal_time` | the accelerometer stream on CAN and what it shares the device's transmit queue with (`kiseki-fw-core::accel`, `Outbox::grant_stream`, the simulator's CAN drain model), heater supervision on a streaming device |
| `kiseki-machine` `eddy_probe`: `reading_frozen_just_above_the_trigger_stops_above_half_the_trigger_height` | the eddy probe, probe homing, the probe trigger in fw-core |
| `kiseki-machine` `ztilt`: `noise_near_the_tolerance_never_reads_as_divergence` | Z tilt, probing at a point |
| `kiseki-machine` `probe`: `switch_probe_at_a_nonzero_homing_position` | probing at a point, Z tilt, bed mesh (the switch probe's reference) |
| **serial step:** `kiseki-machine` `realtime` (both tests; real time over ptys) | the serial link, clock sync, the relay hub and its threads, anything real-time in `kiseki-host` or `kiseki-link`, the machine's real-time threads |
| **serial step:** `kiseki-host` `triggered_links`: `pty_to_pty_clean_trigger`, `pty_stalled_motor_link_does_not_delay_the_healthy_one` (relay latency bounds over ptys) | the same |
| **serial step:** `kiseki-host` unit test `relay::tests::a_blocked_link_does_not_delay_the_stop_to_another` (a few ms latency bound) | the same |
| `kiseki-machine` `ztilt_eddy`: `noise_near_the_tolerance_never_reads_as_divergence`, `eddy_stream_stale_or_erroring_during_a_pass`, `no_path_after_a_correction_goes_below_the_homed_approach_floor` | Z tilt, probing at a point, the eddy probe readings |
| `kiseki-gcode` `safety`: `motion_thread_panic_faults_and_turns_heaters_off`, `service_thread_panic_faults_and_turns_heaters_off`, `abort_during_m109_turns_heaters_off` | fault handling, panics in machine threads, halting, heater-off on abort (`kiseki-machine` supervision, the G-code heater waits) |
| `kiseki-gcode` `job`: `range_wait_deadline_runs_through_pause_and_expires_while_paused` (30 virtual minutes) | `TEMPERATURE_WAIT` in a job: its deadline, pause and resume in the wait |
| `kiseki-gcode` `mesh`: `trident_home_z_tilt_mesh_and_a_heated_print`, `trident_eddy_home_z_tilt_mesh_and_a_heated_print` | bed mesh, Z tilt, homing by probe, a whole print on the Trident example and the simulated eddy Trident |
| `kiseki-config` `config`: `mutated_configs_never_panic` | the printer config loader, `kiseki-kdl`, board files, the example configs |
| `kiseki-config` `runaway_corners`: `no_corner_faults_a_healthy_heater` (6-11 s: simulated plants at every accepted runaway bound) | the `runaway` bounds in `kiseki-config` `thermal.rs`, `kiseki-thermal` monitor rules, the simulated plants |
| `kiseki-printer` `ownership` (all tests; real time) | device ownership between processes, opening a device, `ks` sessions against real links |
| **serial step:** `kiseki-printer` `real_device` (real time, the real binary over a pty) | the daemon's real-device path: bring-up retry, link loss, reconnect, signals, shutdown |
| `kiseki-printer` `exclude_object`: `the_api_request_prints_what_the_gcode_command_prints` (three whole prints) | excluding an object of a running job: `job.exclude_object`, `EXCLUDE_OBJECT` in `kiseki-gcode` |
| `kiseki-gcode` `resonance_towers`: `full_tower_on_the_ender`, `full_tower_on_the_trident` (whole default towers to the top), `towers_stay_on_the_bed` (both towers at the four extreme positions, both printers) | the resonance macros in `ender3-skr-mini-eddy.kdl` and `trident-manta-ebb36.kdl` (`RINGING_TOWER`, `SHAPER_TOWER`, `RINGING_RESULT`), the print-time planner's speed and acceleration limits they rely on |
| `kiseki-cli` `client_bin`: `commands_batch_skip_dwell_console_and_exit_codes` (about 30 s after an edit below `kiseki-printer`, about 2 s otherwise: the test builds `ks-printer` with `test-hooks` itself; also in the `realtime` test group) | `ks` commands against a running daemon: `batch`, dwell skipping, `console`, exit codes |
| `kiseki-fwbuild` `testcfg`: `every_test_config_is_its_same_as_command` (about 12 s) | the firmware test configs (`fw/test-configs/`), board-mode and printer-config option resolution in `kiseki-fwbuild` |
| `kiseki-fwbuild` `remote`: `a_custom_board_file_travels_and_builds_with_its_build_hash` (a real firmware build of a request zip: about 8 s with a warm `fw/target`, minutes cold) | building a request zip on another machine (`ks-fw build <request.zip>`, `remote.rs`, `bundle.rs`), the options and board files a request carries |

### Test speed

Build cost, measured 2026-12-09 with the changes of
`docs/iteration-speed-proposal.md` (user decisions 2026-12-09; its "As
built" section has the figures before and after):

- **Line tables only.** `[profile.dev] debug = "line-tables-only"` in
  `Cargo.toml` (the test profile inherits it). A panic still shows
  `panicked at file:line:col` and every backtrace frame keeps its
  file:line; frame names are shorter. Lost: local variables and types in
  a debugger. For a debugger session build with full debug info, in a
  target directory of its own so the everyday one is not rebuilt twice:
  `CARGO_PROFILE_DEV_DEBUG=true CARGO_PROFILE_TEST_DEBUG=true cargo
  nextest run --workspace --target-dir target/debuginfo --no-run` (or
  `cargo build` with the same variables), then run the binary under the
  debugger.
- **One test binary per large crate** (see "nextest only" under
  "Checks"). Editing one test file of those crates recompiles that crate's
  whole test binary (a few seconds); an edit to a library relinks one
  binary instead of dozens.
- **The workspace feature set.** Iterate with `cargo test-quick -E
  'package(x)'`, not `-p x` ("Checks").
- **Niced everyday checks.** `scripts/check-host.sh`, `check-fw.sh`,
  `check-web.sh` and `check-fw-config.sh` run at `nice -n 10` when an
  agent runs them; the landing gate runs them, and its serial step, at
  normal priority, so with several agents building at once the run that
  advances `main` gets the CPU first (`scripts/checks-lib.sh`,
  `KISEKI_CHECK_NICE`).
- **Affected crates only, opt-in.** `scripts/check-host.sh affected` runs
  only the tests of the crates the branch changed and of the crates that
  depend on them: it maps `jj diff --summary --from 'heads(::@ & ::main)'
  --to @` (or `KISEKI_AFFECTED_REV` as the start; both sides of a rename)
  to packages and runs `cargo test-quick -E 'rdeps(a) | rdeps(b)'`. A
  changed path outside a single `crates/<crate>/` directory (configs,
  board files, `fw/`, scripts, `Cargo.lock`, `.config/`) selects every
  test, because tests read those files at run time. A diff of
  documentation only (`*.md` outside `crates/`, `.claude/`, anything
  under `docs/`) runs no test, even the one test that reads a file
  under `docs/user/examples/` (user decision), and no doc-test and no doc-test: it says so and still runs clippy, fmt and the
  no_std build. No change at all runs every test. It prints what it
  chose and why. `KISEKI_CHECK_NICE` must be an integer, 0 (off) to 19;
  without `nice` on the path the checks run un-niced with a warning. For
  iterating only: the check before review and the reports stay the full
  `scripts/check-host.sh`.

Measured once on 2026-12-01 (16 logical CPUs, dev profile, the machine
under load from other builds, so read the figures as rough; 1181 tests):

| run | wall |
|---|---|
| `cargo test --workspace`, one binary after another (before) | 431 s |
| nextest, every test, before the profile change | 151 s |
| nextest, every test (`cargo test-gate`), simulation crates at `opt-level = 2` | 67 s |
| `cargo test-quick` (20 slow tests left out) | 36 s |

The dev profile optimises (`opt-level = 2`, debug info kept) the crates
the long virtual-time tests spend their time in: `kiseki-fw-core`,
`kiseki-motion-eval`, `kiseki-sim`, `kiseki-time`, `kiseki-link` (earlier)
and `kiseki-machine`, `kiseki-host`, `kiseki-thermal`, `kiseki-config`,
`kiseki-kdl`, `kiseki-gcode` (2026-12-01). A build of every test binary
from nothing took 39 s before; the rebuild after the profile change took
50 s (not a like-for-like cold figure). Miri: fw-core 239 s, fw-support
14 s with a warm cache (same day).

Run a whole printer on the simulator:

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
cargo run --release -p kiseki-machine --example shaping_experiment   # numbers of docs/motion-shaping-proposal.md
```

`data/test-data/test-print.gcode` is generated by `cargo run -p kiseki-gcode
--example gen_test_print > data/test-data/test-print.gcode` (8 layers: circle
perimeters of 0.1 mm chords, a boss of 0.05 mm chords, a rounded square,
zig-zag infill, retractions and z-hop travel; 23 k lines); speed in
"Virtual-time speed-up".

With `--sim`, the one-shots (`check`, `run`, `exec`) run in **virtual
time** (as fast as the CPU allows; `--sim-seed N` seeds the simulated link
jitter; `--sim-pace N` holds it to N times real time); the daemon, `--sim-pty`
and `--sim-realtime` run in real time (`--sim-scale` applies there only).
`docs/user/07-other-commands.md` and `06-running-kiseki.md` have the full grammar.

Firmware: images are built only with `cargo fw` from the top directory (`docs/user/04-building-firmware.md`; user decision 2026-12-08: a bare `cargo build` in `fw/` fails at once, the `KISEKI_*` option variables are no longer read: ignored). Every checked image is a test config in `fw/test-configs/`:

```sh
cargo fw build --board btt-skr-mini-e3-v3.0                # one board (board mode)
cargo fw build --test-config fw/test-configs/eddy-usb.kdl                 # one test config (RP2040, BTT Eddy USB with its probe; docs/rp2040.md)
cargo fw clippy --test-config fw/test-configs/skr-precise-interrupt.kdl               # clippy on it
cargo fw plan --test-config fw/test-configs/skr-precise-interrupt.kdl                # its checks (`test:`) and the equivalent command (`same as:`)
scripts/check-fw.sh skr-precise-interrupt eddy-usb                      # build and check some test configs as the firmware check does
(cd fw && cargo fmt --check && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)
```

Reviewing a branch next to `main`: give each checkout its own `CARGO_TARGET_DIR`; one shared target dir reuses a stale `kiseki-board`/`kiseki-fwbuild` of the other checkout (wrong board paths, hash tests failing).

See `fw/README.md` for board selection (`board`), chip features and
flashing (probe-rs, SD card, Katapult, ROM DFU for the EBB36).

SocketCAN support is always built on Linux (no cargo feature; `cfg(target_os
= "linux")`, PROPOSED in `docs/decisions.md`); on another host a config with a
CAN device is refused at bring-up. The tests that need a real `vcan`
interface are `#[ignore]`d (reason "needs a vcan interface: ...") and run
only when asked:

These two keep `-p` and `cargo test --test` (the "never `-p`" rule is for
the merged `kiseki-machine`, `kiseki-gcode` and `kiseki-printer`
binaries; `kiseki-host` and `kiseki-link` still have one binary per file):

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
survives it is systemd-networkd (`docs/user/03-printer-configuration.md`,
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

## Test layout

| where | what |
|---|---|
| `crates/kiseki-motion-eval/src/lib.rs`, `tests/prop.rs` | evaluator unit + property tests (sample loop == closed form, error bounds) |
| `crates/kiseki-proto/src/lib.rs` | key uniqueness, size bounds (`max_messages_fit`), hash stability |
| `crates/kiseki-link/src/can.rs`, `tests/can_prop.rs`, `tests/socketcan_vcan.rs` | CAN framing incl. loss/duplicate property tests; vcan |
| `crates/kiseki-fw-core/src/tests.rs` | device logic: streams, seq, faults, credit, pins |
| `crates/kiseki-fw-core/src/tests_groups.rs` | stop groups, triggers, filter, keepalive, idempotent/stale stops |
| `crates/kiseki-fw-core/src/tests_driver.rs`, `src/tmc_uart.rs` | motor enable, driver register jobs; TMC UART datagrams and CRC |
| `crates/kiseki-sim/src/tmc.rs` | simulated TMC2209 register file and faults |
| `crates/kiseki-host/src/tmc2209.rs`, `tests/tmc.rs` | current/CS/vsense worked examples, register values; apply/verify and enable against the simulator |
| `crates/kiseki-host/tests/e2e.rs` | host + simulated device over in-memory CAN with fault injection: end_to_end, lost credits, >2^31-tick streams, stalls, schema mismatch, wire sizes |
| `crates/kiseki-host/tests/triggered_links.rs` | triggered stops through the hub over real link types: sim devices behind ptys (serial framing), vcan opt-in; clean trigger, latency distribution, lost stop, sensor link dies, sensor silent, stalled motor link vs healthy one, already triggered after a move, clock-sample timestamp placement |
| `crates/kiseki-host/tests/triggered.rs` | triggered stops on two sim devices with drift and injected link delay: local and relayed paths, reference vs sim ground truth, latency, keepalive loss, races |
| `crates/kiseki-board/src/tests.rs` | board file loader |
| `crates/kiseki-kdl/src/lib.rs` | did-you-mean, line/column |
| `crates/kiseki-config/tests/config.rs` | printer config: both examples, include/replace/remove, error messages with locations and suggestions |
| `crates/kiseki-machine/tests/integration/planner.rs` | trapezoid -> order-2 segments exactly (cartesian, CoreXY) within the rounding bound, ends at rest, wire limit |
| `crates/kiseki-machine/tests/integration/bringup.rs` | board-hash mismatch, missing device, driver not answering, state machine, background clock service |
| `crates/kiseki-machine/tests/integration/slow_uplink.rs` | enable, homing and a move with 20 and 40 ms up-links on one or both devices, and with an up-link that slows after enable (the start lead counts each device's recent round trip per request) |
| `crates/kiseki-machine/tests/integration/machine.rs` | both example printers end to end on the sim: home, square, diagonal; sim motors == host == kinematic targets |
| `crates/kiseki-machine/tests/integration/motion.rs` | cross-device start/end skew vs stated bound, device vanishing mid-move, homing outcomes, relayed 4-Z reference accuracy |
| `crates/kiseki-gcode` (`src/lib.rs`, `tests/integration/gcode.rs`) | G-code parsing (slicer lines, unknown commands); `data/test-data/square.gcode` and `data/test-data/small-print.gcode` (extrusion, G92, M83, policies) on the sim |
| `crates/kiseki-machine/tests/integration/lookahead.rs` | junction speeds vs closed form; property tests of the passes (axis/motor limits, continuity, geometry, time bounds, committed prefix); sampled segments vs the ideal trajectory |
| `crates/kiseki-machine/tests/integration/continuous.rs` | print-time queue: one run with stop-at-corners, lookahead through a circle, input pause and resume, step-rate limit on CoreXY diagonals |
| `crates/kiseki-machine/tests/integration/extruder.rs` | extrusion on both examples ending on every target, cross-device skew with E on the toolhead, cold-extrusion guard, refusal / abort / device loss mid-queue, host stall vs device underrun |
| `crates/kiseki-machine/tests/integration/shaping.rs` | input shaping and pressure advance on the captured wire segments: final positions equal with and without, settings toggled off are bit-identical, residual vibration of a simulated mode per shaper, advance = K x filament speed, junctions and retractions, extruder limits under a large advance, stop and dwell, run-time setters |

| `crates/kiseki-machine/tests/integration/determinism.rs` | the same scenario (relayed homing, moves, device vanishing, recovery) three times, once with random real yields/sleeps at every thread hand-off: bit-identical traces (step logs with ticks, relay records, clock models, reports) |
| `crates/kiseki-gcode/tests/integration/gcode.rs` | generated 300-move program through the whole stack in virtual time (2000-move variant `--ignored`) |
| `crates/kiseki-printer/tests/integration/daemon.rs` | the daemon core on the simulated Ender 3 in virtual time through in-process clients: bring-up, console, a print with pause/resume/cancel, console refused while printing, estop (bound asserted) in every state, a device fault with explicit recover, two clients, typed errors, a vanished client, queue bound, same seed same event log; the stop latch (a stop behind queued commands and a recover, a stop racing a recover at 18 instants, a job file of `M999` against the recover gate), the bound during enable, homing and a heat wait, the state document advancing during homing, job control orderings, shutdown during a `job.start`, the inbox bound |
| `crates/kiseki-printer/tests/integration/exclude_object.rs` | `job.objects` and `job.exclude_object` on the OrcaSlicer test files in virtual time: no job, no labels, the rules and their messages, state and `last_job` fields, event lines, a request while paused, a cancel, and an API exclusion printing the same as the G-code line |
| `crates/kiseki-printer/tests/server.rs` | real sockets: Unix socket framing, mode 0600 and typed errors, WebSocket Origin check (also on a wildcard bind), an oversized WebSocket frame cut at its header, the connection bound, a half-closing Unix client, a socket client driving a daemon in virtual time |
| `crates/kiseki-printer/tests/devices.rs` | slice 2 in virtual time, a link source that behaves as an absent, present or unplugged device: retry in `no-device` (one error event), a device lost mid-job (faulted, prompt estop, recover refused, reconnect absent then present under the latch), reconnect from idle (tap and sink kept, lock hold reported), reconnect refused while printing, estop after a reconnect, shutdown with no device and with a lost link |
| `crates/kiseki-printer/tests/real_device.rs` | real time: the `ks-printer` binary WITHOUT `--sim` against the simulated printer on a pty behind a symbolic link: `no-device`, bring-up by the retry, a move, an estop, the pty closed, `session.reconnect` to a new device, SIGTERM (load sensitive like ksk-74xx) |
| `crates/kiseki-printer/tests/integration/outside_wake.rs` | `Monitor::notify_all` from outside a virtual world: delivered, not deterministic (why the intake polls) |
| `crates/kiseki-api/tests/fixture.rs` | the API fixture for the web types (`KISEKI_UPDATE_FIXTURE=1` rewrites it) |
| `crates/kiseki-time/src/lib.rs` | scheduler: virtual sleeps, deterministic interleaving with perturbation; fail-fast tests (deadlock with daemons, budget, stale deadlines, panicking callbacks and participants, watchdog, shutdown) |
| `crates/kiseki-fw-core/src/tests_thermal.rs` | device thermal: gate, PWM duty, deadlines and the 3 s cap, every limit and runaway rule, stale ADC, host loss, disconnect, fault latching and recovery, reconfiguration (no weaker while on, replaced outright while off), linked fans |
| `crates/kiseki-thermal` (`src/sensor.rs`, `tests/control.rs`) | datasheet spot values and round trips; controllers on the plant (bang-bang band, model overshoot, ±30 % mismatch, part fan), identification, monitor |
| `crates/kiseki-host/tests/thermal.rs` | protocol level on the sim plant: hold, detached sensor, host silence, open/short sensor, stuck heater + cut-off |
| `crates/kiseki-machine/tests/integration/thermal.rs` | whole machine: waits, linked fan, model vs bang-bang, calibration, fault injection with time bounds, heaters off on machine faults, control during homing |
| `crates/kiseki-machine/tests/integration/kin_golden.rs` | golden output of the kinematics (K-588), see below |
| `crates/kiseki-machine/tests/integration/kin_nonlinear.rs`, `crates/kiseki-gcode/tests/integration/kin_nonlinear.rs`, `crates/kiseki-printer/tests/integration/kin_nonlinear.rs` | the kinematics seam's failure paths on the test-only kinematics (K-593), see below |

**Kinematics golden tests** (`kin_golden.rs`, recorded on `main` before
the kinematics seam of `docs/kinematics-trait-proposal.md`). Six
simulator jobs in virtual time: the Ender 3 (cartesian: homing, `move_to`,
`force_move`, a shaped print with pressure advance), the Trident (CoreXY,
three Z: sensorless homing and Z tilt; a bed mesh and a shaped print with
pressure advance under it; limits made to bind with a homing that backs
off on both belts and a CoreXY `force_move`), the eddy Trident (eddy Z homing, a guarded
probe, a probe the travel guard stops) and the four-Z CoreXY with an
accelerometer (a resonance excitation). They pin, per device and motor,
every segment request the simulated device received (with each stream's
start tick; count and FNV-1a digest of the debug text, with a checkpoint
every 16 entries), the TMC2209 register writes per chip, and the reports
and final positions (f64 as `to_bits`; the machine's, the status's and the
telemetry's); a table test pins both
position maps and the shares bit for bit. Each job runs twice, the second
time with random real-time yields at every thread hand-off, and the two
must agree. A failure names fixture, device, motor and the first
divergence (the exact entry for the short streams, a 16-entry window for
segment streams), and dumps every stream under
`target/tmp/kin-golden/` for a diff against the same dump on the base.
`KISEKI_GOLDEN_PRINT=1` with `--no-capture` prints the constants.
Re-record them only for an intended change of motion output, with the
reason in the commit; never to make a kinematics change pass. A change to
a config the jobs read (`trident-manta-ebb36.kdl`, the Ender 3 fixture,
`configs/sim/`) moves them too and re-records on `main` in the commit that
changes the config.

**The test-only kinematics** (`kiseki_config::kinematics::testing`,
`docs/kinematics-trait-proposal.md` "Slice 5"). A test that needs a
kinematics answering what no cartesian or CoreXY does (a point it cannot
reach, no toolhead position, no constant share, wider shares, motor-space
homing, no exact map) installs it on a loaded config:

```rust
use kiseki_config::kinematics::testing::{Region, Switch, TestOptions, install};
let sw = Switch::new();
let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
install(&mut cfg, TestOptions {
    reach: Some(Region { centre: [60.0, 150.0], radius: 10.0, keep_out: true }),
    no_position: Some(sw.clone()),     // sw.set(true): no position from now on
    ..Default::default()
});
```

The rows come from the config's steppers (cartesian or CoreXY); every
option is off by default, and then the variant runs exactly as the linear
kinematics. `TestOptions` documents each option: `warp` (no exact map:
bring-up refuses it), `reach` (a disc it reaches, or one it does not),
`blind` (no position while a motor's travel is in a band: `(i, -inf, 1.0)`
on every motor of a printer homing to 0 gives none until every axis is
homed), `no_position` (a `Switch` the test sets at any moment), `varying`
(no constant share along an axis), `spread` and `worst_extra` (wider
shares), `motors_homing` (`HomeKind::Motors`), `gate` (a `Switch` that
turns `varying` and `motors_homing` on after the printer homed). The
variant keeps the exact map wherever it offers one, so the simulator's
physics (which runs on `linear()`) agrees with the host. It exists only
in test builds: the `test-kinematics` feature of `kiseki-config` is
turned on by the dev-dependencies of `kiseki-config`, `kiseki-machine`,
`kiseki-gcode` and `kiseki-printer`, never by a normal or release build
(not by `sim`, which the daemon always builds), and its config names
(`kinematics "test-warp"`, `"test-varying-x"`) parse only there. Not even
the `kiseki-printer` binary of a workspace test build has it (another
member depends on `kiseki-printer` normally): test it in process.

The simulator (`crates/kiseki-sim`) runs `kiseki-fw-core` with a
deliberately drifting clock (default 75 ppm): on a thread in real time, or
as virtual-time events (`spawn_virtual`).

## Time in tests

Tests run in **virtual time** unless they are about real threads or real
links (see `docs/host-architecture.md`, "Time"). A test creates its own
world on the test thread, `let clock = kiseki_time::World::new(seed);`
(each test its own; tests run in parallel), and builds everything from it:

* machine tests: `SimOptions { clock: Some(World::new(1)), .. }`
  (`tests/common::sim_opts` does it), optional `delay`, `delay_up`
  (asymmetric), `jitter` (seeded by `seed`), `record_steps`;
* host tests: `kiseki_link::vlink::link_pair(&clock, mtu, seed)` or
  `vlink::can_pair` under `CanLink::with_clock`, devices with
  `kiseki_sim::spawn_virtual`;
* waiting in the test: an explicit clock, `clock.sleep`, `clock.now()`,
  `clock.elapsed(t)` (machine tests use `m.clock()`); extra threads with
  `clock.spawn(..)` (`clock.spawn_daemon(..)` for a periodic housekeeping
  loop) or, inside `std::thread::scope`, `clock.spawn_scoped(s, name, ..)`
  joined before the scope ends. There are no ambient
  `kiseki_time::{now, sleep, elapsed}`: they fell back to real time on a
  stray thread;
* a custom link wrapper must forward `BlockingLink::clock` (`Hub::attach`
  refuses a link on another clock with `HostError::ClockMismatch`).

Bounds become exact: derive them from the injected drift, delay and jitter
(host processing takes zero virtual time), never from scheduling margins;
no serial execution, no retries for scheduler noise.

A virtual world fails fast instead of hanging (details:
`docs/host-architecture.md`, "Time"): deadlock (every non-daemon
participant blocked without a deadline: at once when nothing is scheduled,
else after the stall limit, default 60 s virtual) panics every participant
with "virtual world deadlocked: ..." listing each thread, its wait kind,
source location and deadline; a panicking scheduled callback poisons the
world ("virtual world poisoned: a scheduled callback panicked: ...");
a participant holding the run token for 30 s of real time (real sleep, real
I/O, `std` mutex deadlock) trips the watchdog ("virtual world watchdog:
participant `x` held the run token ..."); `World::set_time_budget` caps
virtual time. Tests that exercise these run the failing world on a helper
thread with a real-time timeout (`kiseki-time` `fails_within`), so a
regression fails instead of hanging the suite.

**LIMITATION: zero host processing time.** In virtual time the host is
infinitely fast: "host too slow to feed a stream", "start lead too short
because of real processing" and relay latency that depends on OS
scheduling cannot happen in any virtual test. Only the real-time tests
below exercise them; a per-hop host processing cost for the virtual model
is bean ksk-7q0o (not implemented).

Deliberately real time (real threads, ptys, real clocks), and what each
covers:

| test | covers |
|---|---|
| `kiseki-host` `tests/serial_pty.rs` | identify, clock fit and a dynamic call over a real pty with the stream framing |
| `kiseki-host` `tests/triggered_links.rs` (4 not ignored: `pty_sensor_link_dies_mid_move` and `pty_clock_sample_timestamps_are_tighter_than_caller_side` in `cargo test-quick`; `pty_to_pty_clean_trigger` and `pty_stalled_motor_link_does_not_delay_the_healthy_one` in the serial step, `cargo test-realtime`) | clean trigger over ptys, stalled and dying links, timestamp placement right after the read |
| same file, `#[ignore]`d: `pty_relay_latency_distribution`, `pty_lost_first_stop_is_resent`, `pty_sensor_silent_stops_via_keepalive`, `pty_already_triggered_after_a_move`, `pty_error_path_stops_the_healthy_device_promptly` | real-time variants of logic covered in virtual time |
| `kiseki-machine` `realtime.rs::real_time_home_and_move_over_ptys` (serial step) | whole machine, homing and a move, devices on ptys |
| `kiseki-machine` `realtime.rs::fault_from_an_earlier_session_is_reported_and_cleared_at_connect` (serial step) | fault latched across sessions over ptys |
| `kiseki-flash` `tests/pty.rs` (the `realtime` test group; about 8 s for the binary, no test over 10 s) | `flash` end to end with a fake `probe-rs` and simulated boards on ptys: the identity check, refusals, the identity lock held against another process while the probe writes, a timeout killing the tool's process group |
| `kiseki-flash` `src/tests*.rs`, `src/picoboot/` (default group, virtual time; about 3 s) | the three methods against fakes: `tests.rs` probe-rs, `tests_katapult.rs` Katapult (simulated Katapult, odd block sizes), `tests_rp2040.rs` the RP2040 ROM (a fake board that re-enumerates as the simulated ROM on the same fake port path; refusals; the identity-unchecked matrix of terminal x `--yes`; faults and interrupts at each stage; `--uf2-dir` including a drive that vanishes after the last byte), `picoboot/` (command vectors against datasheet tables 175-187, the client against `SimRom`: NOR semantics, alignment refusals, timeout and INTERFACE_RESET, sparse-image property), the sysfs scans against fake trees; nothing opens a real USB device |
| `kiseki-uf2` `src/lib.rs` | ELF segments, RP2040-E14 fill and check (RP2040 family only), the UF2 structure check |
| `kiseki-flash` `tests/katapult_pty.rs`, `tests/katapult_interrupt.rs` (the `realtime` test group; about 6 s together, no test over 10 s) | the `katapult` method end to end over ptys with a private sysfs, by-id and `/dev` tree: a simulated board re-enumerating as a simulated Katapult on its USB port path and coming back with the new build hash, a Katapult on another path refused, an energised board never reset, a board already in Katapult by `--port`, a held node, Ctrl-C between blocks |

The real-time machine tests live in their own binary (`tests/realtime.rs`),
run in the serial step, so no heavy virtual test competes with them for the CPU,
and retry an operation the clock policy refused ("try again") at most three
times, as a real caller would; the limit (350 us by default) is unchanged.
| relay unit tests in `kiseki-host/src/relay.rs` (`a_blocked_link_does_not_delay_the_stop_to_another` in the serial step), link unit tests | real reader/writer threads, real link timing |

`pty_relay_latency_distribution` is the **only** measurement of the real
relay latency distribution (OS scheduling, pty I/O). It is `#[ignore]`d;
run it with

```sh
cargo test --release -p kiseki-host --test triggered_links \
    pty_relay_latency_distribution -- --ignored --nocapture
```

Real-time tests mark themselves with `#![allow(clippy::disallowed_methods)]`.

Virtual-time speed-up, measured once (2026-11-27, release profile:
opt-level "s", LTO; the standalone `ks --sim --sim-start 150,150,10` of the time, default
100 us link delay and 50 us jitter):

| printer | idle (the removed standalone `machine "sleep 61"`, 60 s virtual; measured 2026-11-27 with that path) | 1000-move zig-zag G-code (~1750 s machine time) |
|---|---|---|
| ender3-skr-mini-test-fixture (1 device) | ~350x (0.17 s wall) | 168x (10.5 s wall) |
| corexy-4z-ebb36 (2 devices) | ~118x (0.51 s wall) | 81x (21.6 s wall) |

`data/test-data/test-print.gcode` (23 k moves, continuous with lookahead):

| printer | machine time | wall | speed-up | `--stop-at-corners` |
|---|---|---|---|---|
| ender3-skr-mini-test-fixture | 250 s | 2.0 s | 123x | 516 s machine time |
| corexy-4z-ebb36 (E on the toolhead) | 231 s | 3.4 s | 68x | 439 s |

(Stopping at every move with the old ~100 ms start lead per move would add
about 2300 s.)

A dev (unoptimised) build is slower (a reviewer saw ~70x there). Where the
time goes and ideas: bean ksk-4ynw.

The virtual `--sim` CLI gives every link a 100 us delay and up to 50 us
jitter each way (seeded by `--sim-seed`). With ideal links the printed clock
uncertainty was 0.0 us, which is not representative of any real link; the
small default makes the printed numbers look like a USB link at no cost in
virtual time. Tests choose their own links and are not affected.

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
in `scripts/check-fw.sh`) is not yet strict: `kiseki-fw-support` still
warns. Device crates (`kiseki-motion-eval`, `kiseki-fw-core`,
`kiseki-link::can`) additionally warn on `indexing_slicing` and
`arithmetic_side_effects`: no panics on any input; errors are typed replies
or faults. Device crates are no_std, no alloc. Firmware release profile:
opt-level 2 (speed, user decision 2026-11-28), fat LTO, 1 codegen unit;
the dev profile stays `"s"`.

## CLI messages

What the programs print is read by a person at a terminal, so it is short
(K-733):

- One fact per line, no reasoning chains and no parenthetical asides. The
  line says what happened, not why the tool decided it.
- A blank line between phases; never repeat what an earlier line already
  said (the device path, the id, the image).
- A banner of one line per program (`Kiseki Printer 0.1`), then what it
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
  nextest runs every test with it, through `scripts/nextest-no-color.sh`),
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

## How work is done

- Tracking: Lific, project `K`, through the Lific MCP tools only (never
  the `lific` CLI: the database is on another server). Open with
  `get_briefing(project='K', since='last')`. Every piece of real work has
  an issue, which holds the history of why code looks as it does.
- Version control: `jj` only, never `git`. Commit after each finished large
  task; commit only your own paths when others work in the same working copy
  (`jj commit <paths> -m ...`).
- Larger changes: one agent builds, a separate agent independently verifies
  (re-runs checks, re-derives numbers, reviews against the docs).
- Code is the truth; when docs and code disagree, fix the doc or open an issue.
- Clean-room: never read or port Klipper, Kalico, Marlin or grbl code.
- No personal names or emails in files.
- Build structure and capability first; put optimisation ideas in issues.

## Hardware on hand

- Ender 3 with BTT SKR Mini E3 V3.0 (STM32G0B1), first target, over USB.
- Sovol SV06 Ace (GD32F425 toolboard + Linux-GPIO mainboard), later.
- Debug probe, logic analyser, spare USB and CAN boards.
- Board files in `configs/boards/`: `btt-skr-mini-e3-v3.0`, `btt-ebb36-v1.2`, and
  the Octopus V1.1 family (`btt-octopus-v1.1` and its `-f407`, `-f429`,
  `-f446`, `-h723` variants); only the first has run (see the hwtest issues).

Nothing in `fw/` is verified until it has run on the board. Every hardware
test is an hwtest issue (`hwtest NNN: ...`, with commands and expected
results; user decision 2026-12-02; `docs/hardware-test-queue.md` has the
common setup and the rules): create one whenever firmware gains something
that needs hardware to check, naming the implementation issue, and record
the measured numbers in it when it runs.

Host tests for firmware logic: `fw/kiseki-fw-support` (step timing, board ->
resource tables) runs on the host with
`(cd fw && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)`.

## Bootloader and flashing

Decided 2026-11-25; the firmware side is implemented (`kiseki/bootloader/enter`, the 1200-baud rule; `fw/README.md`), the hardware flashing tests 16-19 are not ticked (bean blt-0fv4): assume the Katapult
bootloader for now, so a printer can be switched between Klipper and Kiseki
firmware quickly. It affects only flashing. Firmware gets a low-level
reboot-into-bootloader path: on USB, opening the CDC port at 1200 baud; on
CAN, a magic frame caught early, below the Kiseki protocol; plus a normal
protocol endpoint. Flashing then uses Katapult's own flashtool. Kiseki never
speaks Klipper's or Katapult's protocol. The bootloader may be replaced with
our own later. Current flashing steps (probe-rs, SD card): `fw/README.md`.

`cargo fw flash --config <printer.kdl> --device NAME --flash-method probe-rs`
(`crates/kiseki-flash`, flash slice 1, simulator only) builds and flashes
with the board-state checks and the build-hash check; its tests use a
private lock directory, a fake by-id directory and a fake `probe-rs` on a
test `PATH` (`crates/kiseki-flash/tests/pty.rs`, in the `realtime` test
group), never a real board or probe; `crates/kiseki-flash/tests/dead_host.rs`
retries a refused flash against a dead host's board in virtual time and
checks every request it sends is a read.

## Developing for a printer host that cannot build

The Trident's host is a Raspberry Pi CM5 (aarch64, Debian 12, glibc 2.36,
4 GiB RAM, a 16 GB eMMC). Nothing is built on it (user decision
2026-12-05): the host programs are cross-built here with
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
switches): cross-builds `ks-printer`, `ks`, `ks-device`
and `ks-fw` (release), builds the firmware image
of every device of the config (`cargo fw build --config PRINTER.kdl --device NAME
--out`; the device names come from the config loader, through `cargo
fw plan`'s list of devices, so includes and `remove` count), builds the
web app (`web/dist`; the daemon serves it from files, found next to its
binary, so it is copied) and copies all of it with `configs/` to
`HOST:~/kiseki/<id>/`. The config must be under `configs/` (only that is
copied); a relative path is taken from the directory the script is run in.

```
~/kiseki/<id>/bin/            the five host programs
~/kiseki/<id>/fw/             <printer>-<device>.elf per device
~/kiseki/<id>/configs/        configs/ of the tree (boards, printers, sim), plus host-written files
~/kiseki/<id>/web/dist/       the web app
~/kiseki/<id>/DEPLOY          id, build time, config, commit
~/kiseki/<id>/CONFIGS.sha256  checksums of the configs/ files this deploy shipped
~/kiseki/<id>/COMPLETE        written last: only a directory with it is a deploy
~/kiseki/current -> <id>      switched atomically after the copy
```

`<id>` is `<jj change>-<commit>` of the working copy (of its parent when the
working copy is empty), with `-dirty` when the working copy has changes,
and `.2`, `.3`, ... when a directory of that name exists already (a
redeploy of the same tree with other switches, or after a rebuild). A
deploy never writes into an existing deploy, `current` least of all: rsync
copies into a fresh `~/kiseki/.stage-*` (`--link-dest` against `current`),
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

**Files written on the host.** A deploy replaces `configs/` wholesale. A
file under `current/configs/` that the tree does not have (written on the
host: the eddy probe's `<printer>.eddy-probe.kdl` calibration, written next
to the config by default) is carried into the new deploy, and the deploy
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
ssh bigfoot 'cd ~/kiseki/current && ./bin/ks-printer check --config configs/printers/trident-manta-ebb36.kdl'
ssh -t bigfoot 'cd ~/kiseki/current && ./bin/ks tui'
```

First deploy measured (2026-12-05, gigabit, warm caches): 38 s build here,
22 MB copied in about a second. Sizes: `ks-printer` 4.1 MB,
`ks-device` 3.5 MB, `ks-fw` 1.7 MB, `ks` 1.5 MB
(and the `kiseki-monitor` binary, 1.3 MB, since removed), the two Trident ELFs 4.8 MB and 3.9 MB (with
debug info; the flash image is much smaller). The binaries need glibc 2.30
at most (`aarch64-linux-gnu-objdump -T bin/ks-printer | grep -o
'GLIBC_[0-9.]*' | sort -uV | tail -1`).

**Release package** (`scripts/build-release-package.sh TARGET
[--no-vendor] [--id ID] [--bin-dir DIR]`, `--help`; K-722): the same
cross-build for any target
(`aarch64-unknown-linux-gnu.2.31`), packed with `configs/`, `web/dist/` and
the firmware source into `target/release-package/kiseki-<id>-<TARGET>.tar.gz`
(`<id>` as a deploy's). The host crates under `crates/` are the path
packages of `cargo metadata` in `fw/` (no hand-kept list), the root
`Cargo.toml` comes along for their inherited fields, and only files jj
tracks are copied (no `fw/target`, no calibration files). `cargo vendor`
runs in the staged `fw/` and its source replacement goes into the staged
package root's `.cargo/config.toml` with `directory = "fw/vendor"` (K-785:
`fw/` stays as in the checkout, so the firmware source id of the saved
images' keys is the same vendored or not; checked 2026-12-15 on an
x86_64 package built with `--bin-dir`: one id in the checkout, the
vendored and the unvendored package, and the vendored one built the EBB36
image with `CARGO_NET_OFFLINE=true` and an empty `CARGO_HOME`). The packaged `ks-fw` builds against the
package (`fw/README.md`, "Which tree") and saves every image it builds in
the package's `builds/<YYYYMMDD>-<id>/` (from RELEASE), which `ks-fw flash` and `ks-fw debug-run` then use
instead of building (`fw/README.md`, "Saved builds"; not in the tarball,
made on first use). Measured 2026-12-13: 45 MB
vendored, 8.8 MB with `--no-vendor`; a host `ks-fw` copied into an
unpacked vendored package built `deadender.kdl` `main` and `eddy` with
`CARGO_NET_OFFLINE=true` and an empty `CARGO_HOME`.

**Release workflow** (`.github/workflows/release.yml`, K-771): a pushed
tag `v*` builds the package for `x86_64-unknown-linux-gnu.2.31`,
`aarch64-unknown-linux-gnu.2.31` and `aarch64-apple-darwin`, named by the
tag (`--id`), and attaches them to the tag's GitHub release (created if
missing; re-running replaces the files). A run by hand
(workflow_dispatch) keeps the packages as run artifacts, named by the
commit. CI checks out with git, so the script uses git when there is no
jj working copy (the files git tracks, the commit). The Linux programs
are cross-built in the script with cargo-zigbuild; the macOS ones are
built natively on a macOS runner and packaged on Linux with `--bin-dir`.
On macOS, `ks-fw flash` refuses CAN (SocketCAN) and RP2040 PICOBOOT,
which are Linux only. Windows is not built: the host programs do not
build there yet (K-772).

Flashing from the printer host: the deployed `ks-fw` is `cargo
fw` without cargo; `ks-fw flash --elf FILE` writes a prebuilt image
(docs/user/05-flashing.md).

**Run one binary on the host** (`.cargo/config.toml` sets
`scripts/remote-run.sh` as the runner of `aarch64-unknown-linux-gnu`): it
copies the binary to `HOST:~/kiseki/run/bin/` and runs it over ssh in
`~/kiseki/current`, so relative config paths resolve against the last
deploy. That deploy may be of another tree: the binary is this tree's, the
configs, `fw/` and web app are the deploy's (a changed config format then
fails to load; the firmware build hash still guards bring-up). Without a
deploy it says so and runs in `~/kiseki`. `KISEKI_REMOTE_HOST` names the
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
nexte.st, 0.9.123 or newer, copied to `~/kiseki/` for example; it runs
without cargo).
Turn debug info off: with it the whole workspace archives to 2.2 GB, without
it to 236 MB (`-p` keeps it smaller still):

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_STRIP=debuginfo \
  cargo nextest archive --workspace --target aarch64-unknown-linux-gnu \
    --archive-file target/kiseki-tests-aarch64.tar.zst
rsync target/kiseki-tests-aarch64.tar.zst bigfoot:kiseki/
# on the host, from a directory holding the source tree's files the tests read:
~/kiseki/cargo-nextest nextest run --archive-file ~/kiseki/kiseki-tests-aarch64.tar.zst \
    --workspace-remap ~/kiseki/src -E 'package(kiseki-motion-eval)'
```

Tests that read files of the source tree (configs, fixtures) need those
files under the remapped workspace (rsync the tree without `target/`;
nextest reads `.config/nextest.toml` from there). The serial step
(`--profile realtime`) there also needs `scripts/` in that tree and
`flock` on the host, which then holds the lock itself;
tests built with absolute `CARGO_MANIFEST_DIR` paths see this machine's
paths and fail there. Only the archive build has been checked here; no test
has been run on the CM5.

## Open follow-ups (beans, a snapshot)

| bean | topic |
|---|---|
| blt-ekw6 | SKR Mini E3 V3.0 firmware on Embassy (scaffold blt-s6xx in progress; USB + Identify blt-afx2; clock sync blt-wqu8; motion tick in timer IRQ blt-dram; stepper blt-2twi; pin toggles on logic analyser blt-8ygf; motor enable concept blt-p0ew; TMC2209 UART blt-7gto; sensorless homing blt-mupm; host-loss release blt-pqc3 (sim done, hardware tests 40-42), per-motor hold blt-vpu7; TMC tuning blt-svab; compare-channel toggles blt-ek1u) |
| blt-njl3 | CAN on real hardware (blt-1x5e, blt-jwrg; F042/F072 size proof blt-6qce; CAN stop broadcast blt-q5qq) |
| blt-fy93 | triggered stops: STM32 side blt-omot; relay over real links blt-c2gb (code complete, hardware check pending); long triggered moves blt-em7r; threshold condition blt-bt37 |
| blt-0fv4 | reboot into bootloader for Katapult flashing |
| blt-32c6 | measure device sizes on thumbv6m |
| blt-epcd | chip database (pin AFs, ADC, RAM size) |
| blt-kfxp | remove duplicate heapless / atomic-polyfill from postcard-rpc |
| ksk-11g0 | thermal subsystem: hardware tests ksk-ps5w (#51-#60); PS-ON binding ksk-jlm3; MAX31865/PT100 ksk-kddy; thermocouples ksk-5mk2; chamber/temperature sensors ksk-ttnj; model controller roadmap ksk-w77m; fan tach ksk-04vg; hardware fan PWM ksk-l3nj |
| blt-qxvy | host machine layer (config, bring-up, planner, homing, G-code, sim printer); follow-ups: continuous motion across moves blt-uofd, lookahead blt-03eq, shaping/PA blt-8pad, header/raw-pin trigger inputs blt-hrs4, input query blt-0wj2, faster lost-device detection blt-ii22, USB lookup by serial blt-ftxm, phase-boundary rounding blt-9vvg, per-board current limit blt-spey |

This table is a snapshot from the beans tracker; the current state is in
Lific (the page "Bean to Lific mapping" maps each bean to its issue).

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
the service unit. Tests and the simulator never request it.
