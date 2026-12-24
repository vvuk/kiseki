# Kiseki: instructions for agents

- Work is tracked in Lific, project `K` ("Issue tracking: Lific" at the
  end). Open a session with `get_briefing(project='K', since='last')`
  (not `explore` or `scout`: they work from their brief alone).
- This repository uses `jj`, never `git`. Refer to revisions by change ID,
  never commit ID (a rebase, squash or describe changes the commit ID).
- **Implement or fix means land it.** The task ends with the work on
  `main`: finished, reviewed, rebased onto the latest `main`, checks
  passing, then the landing gate with `land` (`docs-land` for a
  documentation-only branch). Never ask "should I land it?": the answer is
  yes. Stop and ask only for a real open question (a design or safety
  choice, an unexpected wire, evaluator or firmware change, a failure you
  cannot fix, landing without Miri).

This file holds only what every agent needs on every task: no status, no
feature detail (its doc), no history (its Lific issue).

## What Kiseki is

A 3D-printer firmware and host control stack in Rust, with Klipper/Kalico
as the feature baseline. A host daemon on a small Linux machine does
G-code, kinematics and planning; microcontroller devices (Embassy firmware)
execute per-motor polynomial segments, pin schedules and sensors over a
transport-abstract protocol (USB, CAN). Everything runs end to end on the
simulator in deterministic virtual time.

Hardware status: `docs/user/14e-hardware-status.md`, `docs/dev/12-status.md`.
A hardware claim counts as tested only when its hwtest issue says it ran.
Hardware target order: Ender 3 (SKR Mini E3 V3.0), Voron Trident (Manta M8P
V2.0 + EBB36), Sovol Zero; the Octopus H723 stays a supported board without
a printer.

## Repo map

The full map, with where to start reading for a given question, is
`docs/dev/02-repository-map.md`; update it when a crate is added, removed
or changes purpose, and this summary only if it becomes wrong. Crates are
`crates/kiseki-<name>`:

- **Device and wire** (no_std): `proto` (wire types = the schema),
  `motion-eval` (segment evaluator), `link` (framing and links), `fw-core`
  (device logic without HAL).
- **Host stack:** `time` (clock, all waits), `kdl`, `board`, `config`,
  `thermal`, `host` (device client, clock model, streamer), `machine`
  (bring-up, faults, queue, shaping, homing, probing), `gcode`, `api`
  (daemon API types), `sim` (simulated device), `linux` (a device that is a
  process of the host, for sensors on the host's own SPI).
- **Programs:** `printer` (`ks-printer`, the daemon), `cli` (`ks`), `tui`,
  `gui` (GPL-3.0 binary: nothing may depend on it), `moonraker`, `device`
  (bench tool), `fwbuild` (`cargo fw`) with its library `flash`, `uf2`.
- **Plugins:** `ext` (extension client), `stage` (motion stage ABI and
  loader); users build against both outside this repo, so keep `ext`'s
  dependency tree small and `stage` free of dependencies (its `load`
  feature, the daemon's loader, has some).
- **Shared:** `httpd`, `telemetry`, `monitor`, `term` (terminal output).

Elsewhere:

- `fw/`: the separate firmware workspace (`kiseki-fw-stm32`,
  `kiseki-fw-rp`, `kiseki-fw-support` (device code testable on the host),
  and the standalone `rp-pio-can`, a CAN controller for the RP2040 by
  PIO); `fw/test-configs/` has one image per file.
- `web/`: the web front end (Svelte 5, TypeScript).
- `configs/`: `boards/`; `printers/` (representative, pinned by tests);
  `machines/` (the owner's printers: `bigfoot` Trident, `deadender`
  Ender 3, `crankyfrank` Sovol Zero; hardware tests run with these, their
  tuning goes here, saved data is git-ignored); `sim/`.
- `examples/plugins/`, `data/test-data/` (G-code), `scripts/`,
  `.claude/agents/` (agent roles).

## Docs

Read what the task touches. Start with `docs/decisions.md` (what is
decided, the `unsafe` register, open questions) and `docs/dev/README.md`
(how the internals work; chapter 12 is the status of everything).
`docs/user/` is the user guide; the reference documents are `docs/*.md`,
named by subject. Not obvious from the names:

- `docs/development.md`: checks in detail, slow tests, lints, CLI
  messages, cross-build, deploy.
- `docs/host-architecture.md`: also homing, Z tilt and bed mesh;
  `docs/triggered-stops.md`: homing and probing stops, keepalive.
- `docs/hardware-test-queue.md`: board notes, how hwtest issues work.
- `fw/README.md`: build options, images, size budgets, flashing.
- `docs/proposals/<feature>-proposal.md`: designs not yet fully built. A
  proposal is deleted once every slice is built (pending hwtests do not
  count).

## Reading code

Everything you print stays in your context, and some source files are over
100 KB.

- Know which revision you read: the main checkout is often behind `main`.
  Read a branch as it is, in its workspace; read `main` in a fresh
  workspace or with `jj file show -r main <path>`. Never rebase or update a
  checkout only to read.
- Locate with `grep` first, then read only the functions you need. Do not
  print a whole source file of more than 300 lines.
- Read at most about 20,000 characters in one step (all the tool calls you
  send together). Before reading more in a later step, say what question is
  still open. This limits each step, not the total: a review still reads
  all the code its claims depend on, a large file in slices.
- The coordinator sends `explore` first ("Agents"); sub-agents read for
  themselves.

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
  3. Printer configuration files for those firmwares, for facts about a
     printer (pins, rotation distances, currents). Ask the user (a
     sub-agent: its brief) for the file, never fetch one; copy no structure
     or comments; never commit it.
  4. Klipper's source, for the serial interface facts needed to identify a
     Klipper board and reboot it into its bootloader: read only by a
     separate fact-extraction agent, which writes the facts in its own
     words; no code. Kiseki agents use only the recorded facts
     (`docs/klipper-interface.md`), never Klipper itself.
- **Reference PDFs** (datasheets, manuals) live outside the repo in
  `~/proj/kiseki-docs/`. Look there before downloading; save new ones as
  `<part>_<kind>_<revision>.pdf`; cite document, revision and page. Never
  commit them; no GPL sources or configs go there. Bench results
  (raw outputs, captures, bench ELFs, `RESULTS-*.md`) go in
  `~/proj/kiseki-docs/bench-results/`.
- **Build directories.** Each workspace builds in its own `target/`, and
  the gate in its own workspace, `../kiseki-ws-gate` (do not work in it).
  Leave `CARGO_TARGET_DIR` unset; no compiler cache (measured and
  rejected). The only cache outside the repo is `~/.cache/kiseki-miri`;
  never keep results or notes under `~/.cache`.
- Licence MPL-2.0, but `fw/rp-pio-can` is MIT OR Apache-2.0 and depends
  on no Kiseki crate. No personal names or emails in files.
- **The code is the truth.** If a doc disagrees with code, fix the doc or
  open an issue.
- **Docs describe the system as it is**, in the style of
  `docs/writing.md`: no issue numbers, slice names, dates or test evidence
  in a manual. In the status chapters a feature has one row; change the
  row, never append an account of the work.
- **Release notes** follow `docs/writing.md` too. Read it before writing
  them; "No maturity disclaimers" applies.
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
  `jj workspace add --name <n> -r main ../kiseki-ws-<n>` (`gate` and
  `landing-gate` are taken); keep the bookmark on the latest commit
  (`jj bookmark set <n> -r @-`). Commit after every finished large task;
  squash later fixes into it.
- The path to `main`: build, independent review, one fix round, then
  `scripts/landing-gate.sh ... land` (or `docs-land`) in the branch's
  workspace. The gate rebases the branch onto the latest `main` itself
  (resolve a conflict it reports, then run it again), and it alone
  advances `main`.
- **After a fix round go straight to `land`**, with no validation run
  before it: a landing that fails leaves `main` alone and costs no more
  than the validation would. Run the tests of the fixes first, narrowly.
  Only when a delta review comes before landing does the fix round end with
  a validation run (`affected`).
- Once a branch has landed, clean up at once: delete its bookmark
  (`jj bookmark delete <n>`, and any other bookmark on commits now in
  `main`), `jj workspace forget <n>` and remove the directory.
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

Every validation, and every workspace-wide or multi-crate test or build,
goes through `scripts/landing-gate.sh [WORD...]`, whose lock keeps the
machine to one heavy run at a time. `--help` and `docs/development.md`
"The gate runner" have the details. It runs `fw-config` and `host` unless
told `no-fw-config` or `no-host`; add the other words when they apply:

| word | when |
|---|---|
| `fw` | the change touches what `fw/` builds |
| `fw-full` | a change to build options or board selection (instead of `fw`) |
| `web` | `web/`, the telemetry format or `kiseki-api` changed |
| `affected` | without `land`, for iterating: only the tests the change can affect |
| `land` | once, on the reviewed result; advances `main` |
| `miri` | with `land` only: `fw/kiseki-fw-support`, `kiseki-fw-core`, `kiseki-proto`, `kiseki-motion-eval`, `kiseki-link`, `kiseki-stage` or `scripts/check-miri.sh` changed. `skip-miri` only on the user's word |
| `full` | with `land`, when the selection by change would miss an effect (a test reading a file the filter maps to another crate, a behaviour change a crate's dependents do not show) |
| `docs-land` | alone, instead of `land`: only regular `*.md` files changed, or `*.txt` outside `crates/`, `fw/`, `web/`, `data/`, `.config/` |

- Your own validation is a gate run without `land` (`no-host no-fw-config`
  for documentation only). For it, never run the check scripts directly,
  Miri, `cargo test-gate` or `fw-full`.
- Never wrap the gate in `timeout` or a retry loop: it may wait 90 minutes
  for the lock, and each step has its own `timeout 600`. Exit 75 means the
  wait ran out: try later.
- The checks run in the gate's own workspace, on the commit the run began
  with. Yours is free meanwhile, but do not rewrite the commits being
  landed: the gate then refuses to land them.
- A change of comments only needs no `fw` or `miri`: the gate sees it and
  runs the static checks and the everyday tests.
- Every run is recorded in `~/.local/state/kiseki/gate-runs.jsonl`, with its
  whole output beside it (`docs/development.md` "The record"): read a
  failure there instead of running again.
- **Narrow iteration stays outside the gate:** one crate
  (`cargo test-quick -E 'package(x)'`), one test
  (`cargo nextest run -E 'test(=...)'`), one firmware image
  (`cargo fw build`), the slow tests of the task's area
  (`cargo nextest run --profile gate -E '...'`), `cargo test-realtime` in a
  call of its own when the task touches its area, and the build these need
  (`cargo nextest run --workspace --no-run`). Never `-p x`: it rebuilds the
  dependencies. Slow and serial tests: `docs/development.md` "Slow tests";
  a new test of 10 s or more joins that list.
- Run `cargo fmt` (and in `fw/` when you changed it) before every gate run.
- **A bench build has no gate run.** A change made to try something on the
  bench before it is a landing candidate (diagnostics, counters, an
  experiment; the brief calls it a bench build) needs only this: it
  compiles, the narrow tests of the crates it touched pass, and the images
  and host binaries the bench needs are built. If the change stays,
  its gate run comes before review.
- Run each check once; long runs outside the gate under `timeout 600`. A
  timeout is a failure to be diagnosed, not retried until it passes. Every
  wait loop in a threaded test has an iteration cap. Leave no background
  processes.
- Never generate artificial load (busy loops, stress runs, parallel identical
  runs) without the user's explicit permission, even to chase a timing
  bug: it can freeze the machine. A coordinator asks the user first and
  names the permission in the brief.
- A new board, config, device or build option gets a `cargo fw plan` line
  in `check-fw-config.sh`; a new board or build option also gets its most
  complete image as a test config in `fw/test-configs/` (variations in
  `full/`).
- **Report the durations** every script prints (each large step and the
  total; the gate's per part) in every report and handoff.

**Reviews and hardware tests**

- Independent review before landing: one review and one fix round. A
  delta review only for safety-critical code (anything that can keep a
  heater or motor energised). A fix round squashes into the commits it
  corrects.
- Reviewers are read-only, try to break the claims, and report a verdict
  with numbered findings: in the reply when there is no blocker or major
  and about five findings or fewer, otherwise in a file.
- Every hardware-dependent claim gets an hwtest issue (`hwtest NNN: ...`,
  next free number, label `hwtest`, module `hardware-test`, a step in the
  printer's "Hardware tests: ..." plan, naming the implementation issue;
  `docs/hardware-test-queue.md`). A feature issue is done when only its
  hwtests remain; open hwtests do not hold up landing.

## Agents

Roles are in `.claude/agents/`.

**Coordinator** (the agent the user talks to)

- Delegate approved code changes to an implementer or fixer when the work
  splits into separable pieces, or when a lower-tier model can do it well;
  otherwise make the change yourself. Either way an independent reviewer
  sees it before landing. Carry the work through review, fix round and
  landing without asking in between; when it was delegated, the last brief
  (integrator or fixer) says to land.
- Before reading source for a task in code you have not read this session,
  send one `explore` agent to find where it lives: the functions to change,
  their callers and their tests, as `file:line`, no code. Then read only
  those ranges yourself; if something is missing, `grep` for it or ask the
  same agent. Skip this when the issue or the user already names the
  functions. Send `scout` instead when the answer needs something run
  (a build, a check, a simulator job).
- Name the model on every dispatch, never inherited: `sonnet` for
  mechanical work (searches, rebases, ports, simple fixes), `opus` for
  design and safety-critical building and review.
- Give each agent a narrow brief: the two or three docs that matter and
  the code it will touch. A brief for a bench build says "bench build",
  names the images and binaries to hand over, and asks for no gate run.
  Start a fresh agent once a builder's context passes about 200k tokens,
  with a short handoff note and the review findings (the file, or pasted).
- Name a report file in a brief only when another agent will work from it
  (a build to be reviewed, a fix round, a handoff). A review brief gives a
  path for the case that the findings need a file; a bench brief always
  names its results file, the record of the measurement. Pass the path on
  without reading the file: decide from the reply. Read it only when you do
  that work yourself or the reply is not enough to decide. Findings that
  came in a reply go into the fixer's or delta reviewer's brief verbatim,
  with their evidence.
- Pass the check durations from reports on to the user.
- **Physical bench work that the user watches is never a sub-agent's.**
  Anything where the user must be at the machine (enabling a driver,
  moving a motor, fans, heaters, homing, the first bring-up of a printer)
  runs in a primary session that talks to the user directly: tell the user
  to start a new session with the `bench` agent, and give them the brief
  to paste. A `bench` sub-agent is only for unattended work (builds,
  flashing, register reads, analyser captures, idle runs).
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
  work.
- Validate with one gate run ("Checks"), unless it is a bench build. It
  may be backgrounded; wait for its result.
- Run narrow iteration in the foreground: one shell call,
  `timeout 600 <command>`, with the tool's own timeout at its maximum. The
  harness backgrounds any call over about 3 minutes and a background wait
  ends your turn early, so keep each call under about 150 s (compile
  first). Use the background otherwise only for a process something must
  talk to (a daemon under test), and stop it yourself.
- Reports: your reply is the report: what the brief asks, exact check
  results with their durations, commit ids, and plainly what was not done
  or not verified. Write a file only when the brief or your role file calls
  for one; a path given for a case (a review whose findings need a file) is
  used only in that case. The detail then goes in the file, and the reply
  keeps the result, the commit ids, the check results with their durations,
  what was not done or not verified, what needs a decision, and the path.
  Handoff and review notes go in
  `~/proj/kiseki-docs/handoff/` outside the repo, never under `docs/`.
  Send exactly one final message, as your last action, with nothing of
  yours still running.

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
