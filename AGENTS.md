# Kiseki: instructions for agents

- Work is tracked in Lific, project `K` (see "Issue tracking: Lific" at the
  end). Open a session with `get_briefing(project='K', since='last')`.
- This repository uses `jj`, never `git`. Refer to revisions by change ID,
  never commit ID (a rebase, squash or describe changes the commit ID).
- **Implement or fix means land it.** When asked to implement or fix
  something, the task ends with the work on `main`. Once it is finished,
  reviewed, rebased onto the latest `main` and its checks pass, and no
  major question is open, run the landing gate with `land` (`docs-land`
  for a documentation-only branch). Do not stop to ask "should I land
  it?": the answer is always yes. Stop and ask only for a real open
  question (a design or safety choice, an unexpected wire,
  evaluator or firmware change, a failure you cannot fix, landing without
  Miri).

This file holds only what every agent needs on every task. No status
(`docs/dev/12-status.md`), no feature detail (its doc), no history (its
Lific issue). Touch the maps only when a crate or doc is added, removed or
changes purpose.

## What Kiseki is

A 3D-printer firmware and host control stack in Rust, with Klipper/Kalico
as the feature baseline. A host daemon on a small Linux machine does
G-code, kinematics and planning; microcontroller devices (Embassy firmware)
execute per-motor polynomial segments, pin schedules and sensors over a
transport-abstract protocol (USB, CAN). Everything runs end to end on the
simulator in deterministic virtual time.

What runs on which hardware: `docs/user/14-hardware-status.md` and
`docs/dev/12-status.md`. A hardware claim counts as tested only when its
hwtest issue says it ran. Hardware target order: Ender 3 (SKR Mini E3
V3.0), Voron Trident (Manta M8P V2.0 + EBB36), Sovol Zero; the Octopus
H723 stays a supported board without a printer.

## Repo map

| path | contents |
|---|---|
| `crates/kiseki-proto` | no_std wire types = the schema; endpoints, topics, `SCHEMA_HASH`, codec |
| `crates/kiseki-motion-eval` | no_std integer segment evaluator shared by host and device (bit-exact) |
| `crates/kiseki-link` | `Link` trait, CAN and stream framing, in-memory, SocketCAN and serial links, device locks |
| `crates/kiseki-fw-core` | no_std, no alloc, HAL-independent device logic (motion, housekeeping, link cores) |
| `crates/kiseki-time` | `Clock` (real or virtual) and the virtual-time scheduler all host waits go through |
| `crates/kiseki-sim` | fw-core as a simulated device (drifting clock, simulated drivers, step outputs) |
| `crates/kiseki-host` | host client: clock model, credit streamer, bit-exact mirror, driver setup |
| `crates/kiseki-kdl` | strict-KDL machinery shared by board files and printer configs |
| `crates/kiseki-board` | board files, board hash, firmware build options, chip -> build target table |
| `crates/kiseki-config` | printer config loader and validation, derived firmware options, kinematics |
| `crates/kiseki-thermal` | sensor curves, controllers, model fit, runaway monitor, simulated plant |
| `crates/kiseki-machine` | machine layer: bring-up, faults, queue, lookahead, shaping, homing, probing; `sim` feature |
| `crates/kiseki-gcode` | G-code layer over the machine; print job runner |
| `crates/kiseki-api` | wire types of the daemon API (no I/O) |
| `crates/kiseki-printer` | `ks-printer`: the daemon (`serve`) and its one-shot modes (`check`, `run`, `exec`, `token`, `replay`) |
| `crates/kiseki-ext` | client library for a plugin's extension in Rust (built outside this repo; small dependency tree) |
| `crates/kiseki-stage` | a plugin's motion stage: trait, C ABI, export macro (built outside this repo; no dependencies); feature `load`: the daemon's loader |
| `crates/kiseki-cli` | `ks`: client of a running daemon (`console`, `tui`, `monitor`, `model`); its lib `kiseki_cli` (client, console runner, editor) is shared with `ks-tui` |
| `crates/kiseki-tui` | `ks-tui`: the full-screen terminal front end (`ks tui` starts it), with the emergency stop on Ctrl-\ pressed twice |
| `crates/kiseki-gui` | `ks-gui`: the touchscreen front end (Slint, software renderer, framebuffer); its binary is GPL-3.0, so nothing may depend on it |
| `crates/kiseki-device` | `ks-device`: device-level debug and bench tool |
| `crates/kiseki-moonraker` | `ks-moonraker`: a Moonraker-compatible API in front of the daemon |
| `crates/kiseki-httpd` | small synchronous HTTP/WebSocket server |
| `crates/kiseki-telemetry`, `crates/kiseki-monitor` | telemetry stream format; monitor library (history, feed, recordings) |
| `crates/kiseki-fwbuild` | `ks-fw` (`cargo fw build\|flash\|plan\|...`): build options from a printer config or board, cargo in `fw/` |
| `crates/kiseki-flash` | the `ks-fw flash` step: probe-rs, Katapult over USB and CAN, RP2040 PICOBOOT |
| `crates/kiseki-uf2` | UF2 files for the RP2040 ROM bootloader |
| `crates/kiseki-term` | terminal output of the programs: styles, `Message`, the `Term` trait |
| `fw/` | separate firmware workspace: `kiseki-fw-stm32` (G0B1, H723, H743, H750, F103), `kiseki-fw-rp` (RP2040), `kiseki-fw-support` (host-testable pieces), `rp-pio-can` (CAN controller for the RP2040 by PIO, a standalone crate); `fw/test-configs/` one image per file |
| `web/` | web front end (Svelte 5, TypeScript, Vite, uPlot) |
| `configs/boards/` | real board files `<id>.board.kdl` |
| `configs/printers/` | representative printer configs (pinned by tests, run under `--sim`) |
| `configs/machines/` | the owner's printers (`bigfoot` Trident, `deadender` Ender 3, `crankyfrank` Sovol Zero): hardware tests run with these, their tuning goes here (saved data is git-ignored) |
| `configs/sim/` | simulator-only boards and the printers that need them |
| `examples/plugins/` | example plugins that users copy (`lag-compensation`); in the root workspace, not in a release |
| `data/test-data/` | test G-code used by tests, docs and hardware tests |
| `docs/` | design and decisions; `docs/dev/` developer guide, `docs/user/` user guide, `docs/proposals/` designs not yet fully built |
| `scripts/` | check scripts, landing gate, deploy, remote runner, USB capture, agent sync |
| `.claude/agents/` | agent role definitions |

## Docs

Start with `docs/decisions.md` (what is decided, the `unsafe` register,
open questions) and `docs/dev/README.md` (how the internals work; chapter
12 is the status of everything).

| doc | subject |
|---|---|
| `docs/overview.md` | goals, host/firmware split, timing domains, glossary |
| `docs/development.md` | checks in detail, slow tests, lints, CLI messages, cross-build, deploy |
| `docs/writing.md` | house style for every document; the status chapters' four words |
| `docs/user/` | user guide: building, flashing, config, programs, G-code, safety, hardware status |
| `docs/protocol.md` | wire protocol as implemented |
| `docs/motion.md` | segment format, fixed point, limits, error bounds, step output |
| `docs/host-architecture.md` | machine layer: states, faults, clock, queue, shaping, homing, Z tilt, bed mesh |
| `docs/thermal.md` | heaters, fans, sensors, LEDs, the safety argument |
| `docs/triggered-stops.md` | homing and probing stops, keepalive, host relay |
| `docs/eddy-probe.md`, `docs/rp2040.md` | eddy probe (LDC1612); the RP2040 port and Eddy USB |
| `docs/load-cell.md` | load cell (HX711): device trigger, tare, contact fit |
| `docs/tmc2209.md`, `docs/tmc5160.md` | stepper drivers (UART, socket lines; SPI) |
| `docs/board-definition.md`, `docs/config.md` | board file and printer config formats |
| `docs/monitor.md` | telemetry tap, monitor feed, `ks monitor`, replay |
| `docs/katapult-interface.md`, `docs/klipper-interface.md`, `docs/gs-usb-interface.md` | external interface facts with sources |
| `docs/hardware-test-queue.md` | board notes, common setup, how hwtest issues work |
| `fw/README.md` | firmware: build tool, images, size budgets, flashing, per-feature notes |
| `docs/prior-art.md` | Prunt and printhor compared |

Designs not yet fully built are in `docs/proposals/<feature>-proposal.md`
(design, decisions, "as built"); their status is in
`docs/dev/12-status.md`. A proposal is deleted once every slice is built
(hwtests still pending do not count).

## Reading code

Everything you print stays in your context, and some source files are over
100 KB.

- Know which revision you read: the main checkout is often behind `main`.
  Read a branch as it is, in its workspace; read `main` in a fresh
  workspace or with `jj file show -r main <path>`. Never rebase or update a
  checkout only to read.
- Locate with `grep` first, then read only the function you need (about
  150 lines at a time).
- Do not chain several file dumps in one shell call, and do not print a
  whole source file of more than 300 lines. A review still reads all the
  code its claims depend on, in slices.
- Coordinator only: for a question that spans more than three files, send
  an `explore` or `scout` sub-agent; ask for conclusions with `file:line`,
  not code. Sub-agents read for themselves.

## Working rules

- **Clean-room.** Never read, consult or port Klipper, Kalico, Moonraker,
  Fluidd, Mainsail, OctoPrint, Marlin, grbl or RepRapFirmware code, docs or
  web front ends, locally or on the web. Prunt core (`~/proj/prunt`, MIT)
  may be read; its `prunt_board_*_software` repos (GPL) may not. Four
  user-granted exceptions:
  1. Katapult's docs, and minimal source, for its external interface facts
     only (`docs/katapult-interface.md`); no code.
  2. The user's own eddy-ng at `~/proj/k/ng/eddy-ng` may be read in full
     for how a working eddy probe behaves. Write all code fresh; port
     nothing line by line from `eddy-ng/sensor_ldc1612_ng.c`,
     `probe_eddy_ng/ldc1612_ng.py` or `probe_eddy_ng/probe_eddy_ng.py`
     (other authors' copyright: behaviour only, no comments or structure).
     Nothing else under `~/proj/k` may be read.
  3. Printer configuration files for those firmwares may be read for facts
     about a printer (pins, rotation distances, currents). Ask the user (a
     sub-agent: its brief) for the file, never fetch one; copy no structure
     or comments; never commit it.
  4. Klipper's source, for the serial interface facts needed to identify a
     Klipper board and reboot it into its bootloader: read only by a
     separate fact-extraction agent, which writes the facts in its own
     words; no code. Kiseki agents use only the recorded facts
     (`docs/klipper-interface.md`), never Klipper itself (user,
     2026-12-19).
- **Reference PDFs** (datasheets, reference manuals) live outside the repo
  in `~/proj/kiseki-docs/`. Look there before downloading; save new ones
  as `<part>_<kind>_<revision>.pdf`; cite document, revision and page.
  Never commit them; no GPL sources or configs go there. Bench results
  (raw outputs, captures, bench ELFs, `RESULTS-*.md`) go in
  `~/proj/kiseki-docs/bench-results/`.
- **Build directories.** Each agent builds in its own jj workspace's
  `target/`; leave `CARGO_TARGET_DIR` unset. The only cache outside the
  repo is `~/.cache/kiseki-miri`; never keep results or notes under
  `~/.cache`. No compiler cache (sccache) between workspaces: measured
  and rejected (`docs/development.md` "Test speed").
- Licence MPL-2.0, but `fw/rp-pio-can` is MIT OR Apache-2.0 and depends
  on no Kiseki crate. No personal names or emails in files.
- **The code is the truth.** If a doc disagrees with code, fix the doc or
  open an issue.
- **Docs describe the system as it is**, in the style of
  `docs/writing.md`: no issue numbers, slice names, dates or test
  evidence in a manual (history is the issue's job). In the status
  chapters a feature has one row; change the row, never append an
  account of the work.
- **Decisions.** `docs/decisions.md` holds only what constrains future
  work: user decisions on direction, safety or architecture (with their
  date), standing rules, the `unsafe` register, open questions. Your own
  choices and implementation details go in the feature's doc; list the
  ones a user would notice in your report.
- **Device crates** are no_std, no alloc, no panics on any input. `unsafe`
  only where necessary, never as a convenience: small, with a `SAFETY:`
  comment, allowed on that item only (crates stay `deny(unsafe_code)`),
  listed in the `unsafe` register, and its module in the Miri filter of
  `scripts/check-miri.sh`.
- **Wire and evaluator.** A wire or evaluator change changes `SCHEMA_HASH`;
  host and device evaluators stay bit-exact. Do not bump
  `PROTOCOL_VERSION` until a test version is tagged.
- Host code takes time and blocking from `kiseki-time` (clippy enforces);
  end-to-end tests run in virtual time.
- Build structure and capability first; record optimisation ideas as
  issues. Safety reaction times up to about 1 s are fine; do not add
  complexity to shave them.

## Workflow

**Branches and landing**

- Every piece of work happens in its own jj workspace on its own bookmark,
  never in the main checkout:
  `jj workspace add --name <n> -r main ../kiseki-ws-<n>`; keep the bookmark
  on the latest commit (`jj bookmark set <n> -r @-`). Commit after every
  finished large task; squash later fixes into it.
- The path to `main`: build, independent review, one fix round, rebase onto
  the latest `main` (no conflicted commit), then
  `scripts/landing-gate.sh ... land` in the branch's workspace. A branch
  that changes only documentation (regular `*.md` files, `*.txt` outside
  `crates/`, `fw/`, `web/`, `data/`, `.config/`) lands with
  `scripts/landing-gate.sh docs-land` instead. The gate alone advances
  `main`. One gate run (landing or not) runs at a time; a run waits for the
  lock by itself.
- Once a branch has landed, clean up at once: delete its bookmark
  (`jj bookmark delete <n>`, and any other bookmark on commits now in
  `main`), `jj workspace forget <n>` and remove the directory. Leave no
  landed bookmark or workspace behind.
- One feature per branch, landed soon. A cross-cutting change to shared
  foundations (test infrastructure, a rename, the protocol framework, the
  time abstraction) lands before other work starts; avoid two in-flight
  branches on the same crates.
- **Commit messages**, git style: a title of at most 72 characters,
  `area: what changed (K-123)`; a blank line; a body wrapped at 72 columns
  saying what changed and why, and what is not done or not run on
  hardware. No file inventory, no check results, no `;`-joined titles.
  `jj commit -m "<title>" -m "<body>"`; when a squash changes what a commit
  does, `jj describe -r <c>`.
- **Breaking changes.** A commit that breaks something a user has (a
  printer config, a board file, saved data, CLI commands, flags or output
  people script against, the daemon or Moonraker API, a reflash forced
  by a host/device mismatch) carries one body line per break, at column
  0, in the form `breaking: <what changed>; <what to do>`, on one line
  even past 72 columns.

**Checks**

Every check run goes through `scripts/landing-gate.sh` (`--help`), landing
or not: every validation and every workspace-wide or multi-crate test or
build. Its lock is what balances the load on the machine: one heavy run at
a time, a waiting `land` or `docs-land` first (exit 75, only when the wait
runs out, means try later). Only narrow iteration stays outside: what
runs is one crate, one test, the slow tests of the task's area or one
firmware image (`cargo test-quick -E 'package(x)'`,
`cargo nextest run -E 'test(=...)'`, `cargo fw build`), plus the build
such a run needs (`cargo nextest run --workspace --no-run`: every test
binary, which any filtered run compiles anyway), and the serial step
`cargo test-realtime` (below). Never wrap the gate in `timeout` or a
retry loop: the wait can take 90 minutes, and each step inside has its own
`timeout 600`. Its parts are the check scripts below; it runs `fw-config`
and `host` unless told `no-fw-config` or `no-host`, and the others when
named.

| gate word | script | what | when |
|---|---|---|---|
| `fw-config` (default) | `check-fw-config.sh` | `cargo fw plan ...` for every board, device and option, flash dry runs | always; add a line for a new board, config, device or option |
| `host` (default) | `check-host.sh` | fmt, clippy, the device crates' no_std build, `cargo test-quick`, doc-tests; with `land`: `cargo test-gate`, then `cargo test-realtime` alone, both on the tests selected by change (below) | always (`affected`: the selection without `land`) |
| `fw` | `check-fw.sh` | fmt, every image in `fw/test-configs/`, fw-support tests | when the change touches what `fw/` builds |
| `fw-full` | `check-fw.sh full` | also `fw/test-configs/full/` and the F1 refusals | a change to build options or board selection |
| `web` | `check-web.sh` | web front end (Node 22) | when `web/`, the telemetry format or `kiseki-api` changed |
| `miri` | `check-miri.sh` | both Miri lines (nightly) | with `land` only, for `fw/kiseki-fw-support`, `kiseki-fw-core`, `kiseki-proto`, `kiseki-motion-eval`, `kiseki-link` |
| `land` | | the landing gate: refuses `no-host`, `no-fw-config`; needs the current `main`; advances `main` | once, on the rebased result |
| `full` | | every host test, no selection: `cargo test-gate` and the whole serial step | with `land` when the selection would miss what the change affects (a test reading a file the filter maps to another crate, a change of behaviour a crate's dependents do not show); without, the nightly run on `main` |
| `docs-land` | | the lock, preflight and postflight of `land`; refuses any changed path that is not documentation (exit 3); no checks; advances `main` | alone, instead of `land`, for a branch that changes only regular `*.md` files, or `*.txt` outside `crates/`, `fw/`, `web/`, `data/`, `.config/` |

- Your own validation is a gate run without `land`, with `fw` and `web`
  when the change touches what they build (`no-host no-fw-config` for
  documentation only; the gate suggests it). Never run the check scripts
  directly, Miri, `cargo test-gate` or `fw-full` for your own validation;
  `skip-miri` only on the user's word.
- **A bench build has no gate run.** A change made to try something on the
  bench before it is a landing candidate (diagnostics, counters, log
  lines, an experiment; the brief calls it a bench build) needs only what
  the bench run needs: it compiles, the narrow tests of the crates it
  touched pass, and the images and host binaries the bench needs are
  built (`cargo fw build` for those images only). No gate run, no `fw` or
  `web` part. If the change stays, its gate run comes before review.
- `land` tests what a change can affect: the changed crates and their
  dependents, less the sweep tier's binaries (`.config/sweep-tier.txt`)
  none of whose inputs changed. A crate's `Cargo.toml`, and any path
  outside `crates/` that `docs-land` would refuse (`configs/`, `fw/`,
  `scripts/`, `docs/user/examples/`, `Cargo.lock`, ...), select every
  test. fmt, clippy and the no_std build always run in full; a nightly
  `full all` run on `main` is the backstop.
- Run `cargo fmt` (and in `fw/` when you changed it) before every gate
  run: the gate's first host step is `cargo fmt --check`.
- Iterate on one crate first: `cargo test-quick -E 'package(x)'`, rerun
  failing tests with `cargo nextest run -E 'test(=...)'`, then a gate run
  with `affected`; never `-p x` (it rebuilds the dependencies).
- Slow tests and the serial real-time tests (`.config/nextest.toml`,
  `docs/development.md` "Slow tests") run outside the gate only when the
  task touches their area, filtered to it
  (`cargo nextest run --profile gate -E '...'`), and `cargo test-realtime`
  (one test at a time under its own lock) in a call of its own. A new
  test of 10 s or more joins the slow list. Tests need `cargo-nextest`
  0.9.123 or newer.
- Run each check once; long runs outside the gate under `timeout 600`. A
  timeout is a failure to be diagnosed, not retried until it passes.
  Every wait loop in a threaded
  test has an iteration cap. Leave no background processes.
- Never generate artificial load (busy loops, stress runs, parallel identical
  runs) without the user's explicit permission, even to chase a timing
  bug: it can freeze the machine. A coordinator asks the user first and
  names the permission in the brief.
- A new board or build option gets a `cargo fw plan` line in
  `check-fw-config.sh` and its most complete image as a test config in
  `fw/test-configs/` (variations in `full/`).
- **Report the durations** every script prints (each large step and the
  total; the gate's per part) in every report and handoff.

**Reviews and hardware tests**

- Independent review before landing: one review and one fix round. A
  delta review only for safety-critical code (anything that can keep a
  heater or motor energised). A fix round squashes into the commits it
  corrects.
- Reviewers are read-only, try to break the claims, write numbered
  findings to a file, and report a short summary (verdict, counts, checks,
  file path).
- Every hardware-dependent claim gets an hwtest issue (`hwtest NNN: ...`,
  next free number, label `hwtest`, module `hardware-test`, a step in the
  printer's "Hardware tests: ..." plan, naming the implementation issue;
  `docs/hardware-test-queue.md`). A feature issue is done when only its
  hwtests remain; open hwtests do not hold up landing.

## Agents

Roles are in `.claude/agents/`.

**Coordinator** (the agent the user talks to)

- Delegate approved code changes to an implementer or fixer when the work
  splits into separable pieces, or when a lower-tier model can do it well
  (a Fable coordinator can often hand work to Opus, an Opus coordinator
  mechanical work to Sonnet); otherwise make the change yourself. Either
  way it gets an independent reviewer before landing ("Reviews and
  hardware tests"). Carry implement and fix work through review, fix
  round and landing without asking in between (the rule at the top); when
  the work was delegated, the last brief (integrator or fixer) says to
  land.
- Name the model on every dispatch: `sonnet` for mechanical work
  (rebases, ports, simple fixes), `opus` for design and safety-critical
  building and review; never inherited.
- Give each agent a narrow brief: the two or three docs that matter and
  the code it will touch. A brief for a bench build says "bench build" and
  names the images and binaries to hand over; do not ask for a gate run
  in it ("Checks"). Start a fresh agent once a builder's context
  passes about 200k tokens, with a short handoff note and the review file.
- Pass the check durations from reports on to the user.
- **Physical bench work that the user watches is never a sub-agent's.**
  Anything where the user must be at the machine (enabling a driver,
  moving a motor, fans, heaters, homing, the first bring-up of a printer)
  runs in a primary session that talks to the user directly. Do not
  dispatch it: tell the user to start a new session with the `bench`
  agent, and give them the brief to paste. A `bench` sub-agent is only for
  unattended work (builds, flashing, register reads, analyser captures,
  idle runs).
- **Bring-up validation goes one move at a time.** Before each move,
  heater or fan output, the agent says exactly what it will do (axis,
  direction in machine terms, distance, speed) and waits for the user's
  go-ahead; after it, the user says what they saw (which way it moved, how
  far, which fan spun) before the next one. A config check never relies on
  the user remembering a sequence afterwards.

**Sub-agents** (every role)

- Work only in your own workspace; never touch another agent's
  (`../kiseki-ws-*`). Never move `main` except by the landing gate's
  `land` or `docs-land` when your brief says so.
- Only the `bench` agent touches the physical board (no `probe-rs`, no
  flashing, no serial device), and as a sub-agent only for unattended
  work (see "Coordinator").
- Validate with a gate run ("Checks"), not with `cargo test-quick` or the
  check scripts; a bench build has none (narrow tests and the builds the
  bench needs only). It is one call, never under `timeout`, that may first wait
  for the lock and may be backgrounded; wait for its result.
- Run the narrow iteration outside the gate ("Checks": one crate, one
  test, one area's slow tests, one firmware image; anything wider is a
  gate run) in the foreground: one shell call, `timeout 600 <command>`,
  with the tool's own timeout at its maximum. The harness backgrounds any
  call over about 3 minutes and a background wait ends your turn early,
  so keep each call under about 150 s (compile first:
  `cargo nextest run --workspace --no-run`). Use the
  background otherwise only for a process something must talk to (a daemon
  under test), and stop it yourself.
- Reports: the full report goes in the file your brief names; the reply is
  a short summary (what the brief asks, exact check results with their
  durations, commit ids, the file path), saying plainly what was not done
  or not verified. Handoff and review notes go in
  `~/proj/kiseki-docs/handoff/` outside the repo, never under `docs/`.
  Send exactly one final message, as your last action,
  with nothing of yours still running.

<!-- lific:begin -->
## Issue tracking: Lific

This project tracks its work in Lific.

The project identifier is `K`. Modules are by area: firmware, motion, probing, link, thermal, host, web, build-flash, extensions, testing, docs, hardware-test. Labels: bug, feature, hwtest, design, draft, deferred, epic, blocked. Epics are plans (K-PLAN-n); the hardware tests are in one plan per printer or board. Beans (the previous tracker, `.beans/`, removed 2026-12-09) are mapped to issues on the page "Bean to Lific mapping", and each migrated issue names its bean id.

Always use the Lific MCP tools for issues, pages and plans. Never use the `lific` CLI: the Lific database is on another server, and the CLI on this machine has none. The MCP server cannot see your files, working directory or history, so put what it needs (paths, change ids, results) in the text you send it. If the MCP tools are not connected, stop and say so; do not fall back to the CLI.

Rules:
- When you finish an issue, set its status to `done`.
- File each issue in the right module, and keep it to one change.
- Use a plan for work that spans sessions.
- An issue assigned to a person (`for:` in lists) is theirs. Take only unassigned issues.
<!-- lific:end -->
