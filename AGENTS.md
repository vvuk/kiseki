**IMPORTANT**: work is tracked in Lific, project `K` (see "Issue tracking: Lific" at the end). Open a session with `get_briefing(project='K', since='last')`.

This repository uses `jj`, never `git`. Refer to revisions by change ID, not
commit ID (a rebase, squash or describe changes the commit ID, never the
change ID). Commit after every finished large task; squash later fixes into
it.

Track actual work (current or future) in Lific. Exploration and discussion
need no issue; their result may become one.

**Keep this file short.** It holds what every agent needs on every task:
what the project is, where things are, the rules, the workflow, the checks.
No status (that is `docs/dev/12-status.md`), no feature detail (its doc), no
history (its Lific issue). Touch the maps only when a crate or doc is added,
removed or changes purpose.

## What Kiseki is

A new 3D-printer firmware + host control stack in Rust, with Klipper/Kalico
as the feature baseline. A host daemon on a small Linux machine does G-code,
kinematics and planning; microcontroller devices (Embassy firmware) execute
per-motor polynomial segments, pin schedules and sensors over a
transport-abstract protocol (USB, CAN).

Everything runs end to end on the simulator in deterministic virtual time.
On hardware, the Ender 3 (SKR Mini E3 V3.0 + Eddy USB) and the Sovol Zero
(H750 main board, F103 toolhead on CAN) print; the EBB36, Manta M8P and
Octopus H723 have never run. What runs where: `docs/dev/12-status.md` and
`docs/user/11-hardware-status.md`. Hardware target order: SKR Ender 3, Voron
Trident (Manta M8P V2.0 + EBB36), Sovol Zero; the Octopus H723 stays a
supported board without a printer.

A hardware claim counts as tested only when its hwtest issue says it ran.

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
| `crates/kiseki-cli` | `ks`: client of a running daemon (`console`, `tui`, `monitor`, `model`) |
| `crates/kiseki-device` | `ks-device`: device-level debug and bench tool |
| `crates/kiseki-moonraker` | `ks-moonraker`: a Moonraker-compatible API in front of the daemon, for the Klipper web front ends |
| `crates/kiseki-httpd` | small synchronous HTTP/WebSocket server |
| `crates/kiseki-telemetry`, `crates/kiseki-monitor` | telemetry stream format; monitor library (history, feed, recordings) |
| `crates/kiseki-fwbuild` | `ks-fw` (`cargo fw build\|flash\|plan\|debug-run\|...`): build options from a printer config or board, cargo in `fw/` |
| `crates/kiseki-flash` | the `ks-fw flash` step: probe-rs, Katapult over USB and CAN, RP2040 PICOBOOT |
| `crates/kiseki-uf2` | UF2 files for the RP2040 ROM bootloader |
| `crates/kiseki-term` | terminal output of the programs: styles, `Message`, the `Term` trait (`anstyle`, `anstream`) |
| `fw/` | separate firmware workspace: `kiseki-fw-stm32` (G0B1, H723, H750, F103), `kiseki-fw-rp` (RP2040), `kiseki-fw-support` (host-testable pieces); `fw/test-configs/` one image per file |
| `web/` | web front end (Svelte 5, TypeScript, Vite, uPlot) |
| `configs/boards/` | real board files `<id>.board.kdl` |
| `configs/printers/` | representative printer configs (pinned by tests, run under `--sim`) |
| `configs/machines/` | the owner's printers (`bigfoot` Trident, `deadender` Ender 3, `crankyfrank` Sovol Zero): hardware tests run with these, calibrations go here |
| `configs/sim/` | simulator-only boards and the printers that need them |
| `data/test-data/` | test G-code used by tests, docs and hardware tests |
| `docs/` | design and decisions; `docs/dev/` developer guide, `docs/user/` user guide |
| `scripts/` | check scripts, landing gate, deploy, remote runner, USB capture, agent sync |
| `.claude/agents/` | agent role definitions |

## Docs index

Start with `docs/decisions.md` (what is decided, the `unsafe` register,
open questions) and `docs/dev/README.md` (how the internals work; chapter
12 is the status of everything).

| doc | subject |
|---|---|
| `docs/overview.md` | goals, host/firmware split, timing domains, glossary |
| `docs/development.md` | checks in detail, slow tests, test layout, time in tests, lints, cross-build, deploy |
| `docs/user/` | user guide: building, flashing, config, programs, G-code, safety, hardware status |
| `docs/protocol.md` | wire protocol as implemented |
| `docs/motion.md` | segment format, fixed point, limits, error bounds, step output |
| `docs/host-architecture.md` | machine layer: states, faults, clock, queue, shaping, homing, Z tilt, bed mesh |
| `docs/thermal.md` | heaters, fans, sensors, LEDs, the safety argument |
| `docs/triggered-stops.md` | homing and probing stops, keepalive, host relay |
| `docs/eddy-probe.md`, `docs/rp2040.md` | eddy probe (LDC1612); the RP2040 port and Eddy USB |
| `docs/tmc2209.md`, `docs/tmc5160.md` | stepper drivers (UART, socket lines; SPI) |
| `docs/board-definition.md`, `docs/config.md` | board file and printer config formats |
| `docs/monitor.md` | telemetry tap, monitor feed, `ks monitor`, replay |
| `docs/katapult-interface.md`, `docs/gs-usb-interface.md` | external interface facts with sources |
| `docs/hardware-test-queue.md` | board notes, common setup, how hwtest issues work |
| `fw/README.md` | firmware: build tool, images, size budgets, flashing, per-feature notes |
| `docs/extensions-and-api.md`, `docs/prior-art.md` | extension and API design; Prunt and printhor compared |

Design proposals (`docs/*-proposal.md`) each hold the design, its
decisions and "as built" sections; their status is in
`docs/dev/12-status.md`:

| proposal | subject |
|---|---|
| `explicit-actions` | typed actions (fan, heater, Z offset, speed and flow) apart from the G-code stream |
| `daemon`, `daemon-front-door`, `binaries`, `monitor-in-daemon` | the daemon, API tokens and threat model, the programs, the monitor feed in the daemon |
| `api-object-model` | the remote API's object model, subscriptions, schema |
| `firmware-build`, `fw-test-configs`, `board-mode-config` | building images, test configs, board mode |
| `firmware-contexts`, `driver-table` | firmware execution contexts; every stepper driver known at build time |
| `step-timing`, `g0-precise-ring`, `h7-precise-ring`, `h7-dma-step-output` | precisely timed steps; G0 sparse event ring; the ring on the H7 (built, partly bench-run); H7 DMA playback |
| `motor-groups` | coupled motors (multi-Z, AWD) of one role share one step schedule on precise-ring (not built) |
| `motion-shaping`, `kinematics-trait`, `gcode-offset` | input shaping and pressure advance; kinematics as a trait; live G-code offset (babystepping) |
| `bed-probing`, `eddy-travel-guard`, `ztilt-coarse-level`, `eddy-calibration-daemon` | bed measurements, guarded eddy travel, Z tilt coarse steps, eddy calibration |
| `resonance-measurement` | ringing tower and accelerometer resonance measurement |
| `can-bridge`, `usb-traffic` | a USB mainboard as the CAN interface; the Trident hub resets |
| `std-heater-macros`, `exclude-object` | builtin heater commands; cancelling one object of a print |
| `moonraker-shim` | `ks-moonraker`: Moonraker's API in front of the daemon (built, never run against a real front end) |
| `extensions` | Python extensions and extended macros (not built) |
| `plugin-interface`, `plugin-proposal-phase-correction` | plugins: manifest, extension process, motion stage libraries (not built); phase correction evaluated as one |
| `iteration-speed` | faster build and test cycle with several agents |
| `remote-fw-build` | firmware built on a desktop for a printer that cannot build Rust: request and images zips, import, daemon upload |

## Working rules

- **Clean-room.** Never read, consult or port Klipper, Kalico, Moonraker,
  Fluidd, Mainsail, OctoPrint, Marlin, grbl or RepRapFirmware code, docs or
  web front ends, locally or on the web. Prunt core (`~/proj/prunt`, MIT)
  may be read; its `prunt_board_*_software` repos (GPL) may not. Three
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
- **Reference PDFs** (datasheets, reference manuals) live outside the repo
  in `~/proj/kiseki-docs/`. Look there before downloading; save new ones
  as `<part>_<kind>_<revision>.pdf`; cite document, revision and page.
  Never commit them; no GPL sources or configs go there. Bench results
  (raw outputs, captures, bench ELFs, `RESULTS-*.md`) go in
  `~/proj/kiseki-docs/bench-results/`.
- **Build directories.** Each agent builds in its own jj workspace's
  `target/`; leave `CARGO_TARGET_DIR` unset. The only cache outside the
  repo is `~/.cache/kiseki-miri`. Never keep results or notes under
  `~/.cache`.
- Licence MPL-2.0. No personal names or emails in files.
- **The code is the truth.** If a doc disagrees with code, fix the doc or
  open an issue.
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
- Build structure and capability first; record optimisation ideas as issues.
- Host code takes time and blocking from `kiseki-time` (clippy enforces);
  end-to-end tests run in virtual time.
- Safety reaction times up to about 1 s are fine; do not add complexity to
  shave them.

## Workflow

**Branches and landing**

- Every piece of work happens in its own jj workspace on its own bookmark,
  never in the main checkout:
  `jj workspace add --name <n> -r main ../kiseki-ws-<n>`; keep the bookmark
  on the latest commit (`jj bookmark set <n> -r @-`). Never move `main`
  from a work branch except by the landing gate.
- Landing: the work is finished and reviewed, rebased onto the latest
  `main` with no conflicted commit, and `scripts/landing-gate.sh ... land`
  passes in the branch's workspace (it advances `main`). One gate runs at a
  time; if another holds the lock, follow its message. Afterwards
  `jj workspace forget <n>` and remove the directory.
- A cross-cutting change to shared foundations (test infrastructure, a
  rename, the protocol framework, the time abstraction) lands before other
  work starts. Avoid two in-flight branches on the same crates. One
  feature per branch, landed soon.
- **Commit messages**, git style: a title of at most 72 characters,
  `area: what changed (K-123)`; a blank line; a body wrapped at 72 columns
  saying what changed and why, and what is not done or not run on
  hardware. No file inventory, no check results, no `;`-joined titles.
  `jj commit -m "<title>" -m "<body>"`; when a squash changes what a commit
  does, `jj describe -r <c>`. Older commits carry bean ids (`ksk-xxxx`),
  mapped on the Lific page "Bean to Lific mapping".

**Checks**

- Your own validation: the **everyday checks**, `scripts/check-host.sh` and
  `scripts/check-fw-config.sh`, plus `scripts/check-fw.sh` and
  `scripts/check-web.sh` when the change touches what they build. The
  **landing gate** runs once, on the rebased result. Never run Miri,
  `cargo test-gate` or `check-fw.sh full` for your own validation;
  `skip-miri` only on the user's word.
- Slow tests and the serial real-time tests (`.config/nextest.toml`,
  `docs/development.md` "Slow tests") run outside the gate only when the
  task touches their area (`cargo nextest run --profile gate -E '...'`;
  `cargo test-realtime` in a call of its own). A new test of 10 s or more
  joins the slow list.
- Iterate on one crate first: `cargo test-quick -E 'package(x)'` or
  `scripts/check-host.sh affected`, never `-p x` (it rebuilds the
  dependencies).
- Run each check once, under `timeout 600` for long runs; a timeout is a
  failure to diagnose, not to retry. No repeated or "under load" runs
  unless chasing a timing bug. Every wait loop in a threaded test has an
  iteration cap. Leave no background processes.
- **Report the durations** every script prints (each large step and the
  total; the gate's per part) in every report and handoff; the coordinator
  passes them on to the user.

| script | what | when |
|---|---|---|
| `scripts/check-host.sh` | `cargo test-quick`, doc-tests, clippy, fmt, the device crates' no_std build | everyday (`affected`: the changed crates and dependents) |
| `scripts/check-fw-config.sh` | `cargo fw plan ...` for every board, device and option, flash dry runs | everyday; add a line for a new board, config, device or option |
| `scripts/check-fw.sh [NAME...]` | fmt, fw-support tests, every image in `fw/test-configs/` | when the change touches what `fw/` builds |
| `scripts/check-fw.sh full` | also `fw/test-configs/full/` and the F1 refusals | on demand, daily CI, or a change to build options or board selection |
| `scripts/check-web.sh` | web front end (Node 22) | when `web/`, the telemetry format or `kiseki-api` changed |
| `scripts/check-miri.sh` | both Miri lines (nightly) | landing gate only, for `fw/kiseki-fw-support`, `kiseki-fw-core`, `kiseki-proto`, `kiseki-motion-eval`, `kiseki-link` |
| `scripts/landing-gate.sh [fw\|fw-full] [web] [miri\|skip-miri] [land]` | the everyday checks, `cargo test-gate`, `cargo test-realtime` alone, the named sets; `land` advances `main` | landing; `--help` for its refusals |

Tests run under `cargo-nextest` 0.9.123 or newer. A new board or build
option gets a `cargo fw plan` line in `check-fw-config.sh` and its most complete
image as a test config in `fw/test-configs/` (variations in `full/`). HTML
site of the guides: `docs/build-html.sh`.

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
  hwtests remain.

**Coordinating agents**

- Roles are in `.claude/agents/`; only `bench` touches the board. Name the
  model on every dispatch (`sonnet` for mechanical work: rebases, ports,
  simple fixes; `opus` for design and safety-critical building and
  review); never the coordinator's model unless the user asks.
- Approved code changes go to an implementer or fixer plus a reviewer; the
  coordinator does not write them inline.
- Give each agent a narrow brief: the two or three docs that matter and
  the code it will touch. Start a fresh agent once a builder's context
  passes about 200k tokens, with a short handoff note and the review file.

**Sub-agents** (every role in `.claude/agents/`)

- Work only in your own workspace; never touch another agent's
  (`../kiseki-ws-*`). Never move `main`, except by the landing gate's
  `land` when your brief says so.
- Only the `bench` agent touches the physical board (no `probe-rs`, no
  flashing, no serial device).
- Run builds, tests and checks in the foreground: one shell call,
  `timeout 600 <command>`, with the tool's own timeout at its maximum. No
  background runs, monitors or polling loops for them: a background wait
  ends your turn early. The harness backgrounds any call over about
  3 minutes, so keep each under about 150 s: compile first
  (`cargo nextest run --workspace --no-run`), then `cargo test-quick` in
  one call; firmware images one or a few per call. Several short calls
  still count as running the check once. The exception is
  `scripts/landing-gate.sh`: one call, which may be backgrounded; wait for
  its result. Use the background only for a process something must talk
  to (a daemon under test), and stop it yourself.
- Reports: the full report goes in the file your brief names; the reply is
  a short summary (what the brief asks, exact check results with their
  durations, commit ids, the file path), saying plainly what was not done
  or not verified. Send exactly one final message, as your last action,
  with nothing of yours still running.
- A sub-agent you start gets its model named (`sonnet` or `opus`), never
  inherited.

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
