**IMPORTANT**: work is tracked in Lific, project `K` (see "Issue tracking: Lific" at the end). Open a session with `get_briefing(project='K', since='last')`.

This repository uses `jj` for version control. Use `jj` commands, do not use `git` commands.
Refer to revisions by change ID, not commit ID: a rebase, squash or describe
gives a commit a new commit ID, but its change ID stays the same.

Commit after every finished large task. You can always squash changes into that commit if
additional work is needed.

You do not need a Lific issue for exploratory work or exploratory discussions. Only track
actual work, either current or future. The result of an exploration may be an issue for that future
work, but the exploration itself does not need to be tracked.

**Keep this file short.** It holds what every agent needs on every task:
what the project is, where things are, the rules, the workflow, the checks.
It is not a status log or a changelog: status goes in
`docs/dev/12-status.md`, the detail of a feature in its doc, the history of
a piece of work in its Lific issue. Touch the maps below only when a crate or a
doc is added, removed or changes purpose.

## What Kiseki is

A new 3D-printer firmware + host control stack in Rust, with Klipper/Kalico
as the feature baseline. A host daemon on a small Linux machine does G-code,
kinematics and planning; microcontroller devices (Embassy firmware) execute
per-motor polynomial segments, pin schedules and sensors over a
transport-abstract protocol (USB, CAN).

Where it stands, in short (the full account, with the hwtest numbers, is
`docs/dev/12-status.md`):

- **Simulator:** a whole printer runs end to end in deterministic virtual
  time: bring-up from a config, homing (switch, sensorless, eddy probe),
  continuous motion with lookahead, input shaping and pressure advance,
  heated print jobs, Z tilt, bed mesh, the daemon with its clients and web
  pages, firmware build and flash against simulated bootloaders.
- **Hardware:** an Ender 3 with the SKR Mini E3 V3.0 (STM32G0B1, USB) and a
  BTT Eddy USB (RP2040): motion, homing, heating, extruding, eddy-probe Z
  homing through the daemon, flashing by Katapult and the RP2040 ROM.
  It has printed simple G-code files (a square, a cube) without issues;
  nothing more has been printed. The EBB36 (CAN) and Octopus H723 images build
  and have never run.
- Hardware target order: SKR Ender 3, then Voron Trident (Manta M8P V2.0 +
  EBB36; the Octopus H723 stays a supported board without a printer),
  then Sovol Zero.
- Not built: extensions, the object model, API tokens.

Nothing has run on hardware unless its hwtest issue says so.

## Repo map

| path | contents |
|---|---|
| `crates/kiseki-proto` | no_std wire types = the schema; endpoints, topics, `SCHEMA_HASH`, codec |
| `crates/kiseki-motion-eval` | no_std integer segment evaluator shared by host and device (bit-exact) |
| `crates/kiseki-link` | `Link` trait, CAN and stream framing, in-memory links (real and virtual time), SocketCAN, serial; device ownership locks |
| `crates/kiseki-fw-core` | no_std, no alloc, HAL-independent device logic: motion, housekeeping and link cores joined by `shared` |
| `crates/kiseki-time` | `Clock` (real or virtual) and the deterministic virtual-time scheduler all host waits go through |
| `crates/kiseki-sim` | fw-core as a simulated device (drifting clock, simulated TMC2209, burst or timed steps) |
| `crates/kiseki-host` | host client: clock model, credit streamer, bit-exact mirror, TMC2209 configuration |
| `crates/kiseki-kdl` | strict-KDL machinery shared by board files and printer configs |
| `crates/kiseki-board` | board definition files, board hash, firmware build options and the chip -> build target table |
| `crates/kiseki-config` | printer config loader, validated against board files; derives firmware options; the kinematics (`KinematicsModel` trait, `Kinematics` enum) |
| `crates/kiseki-thermal` | sensor curves, controllers, model fit, runaway monitor, simulated plant |
| `crates/kiseki-machine` | machine layer: bring-up, supervision and faults, kinematics, print-time queue, lookahead, shaping, segment generation, homing, Z tilt, bed mesh; `sim` feature: simulated printer |
| `crates/kiseki-gcode` | G-code layer over the machine; print job runner |
| `crates/kiseki-api` | wire types of the daemon API (no I/O) |
| `crates/kiseki-printer` | `kiseki-printer`: the host daemon and its one-shot modes (`check`, `run`, `exec`) |
| `crates/kiseki-cli` | `kiseki-cli`: client of a running daemon; `console` and `tui` |
| `crates/kiseki-device` | `kiseki-device`: device-level debug tool |
| `crates/kiseki-httpd` | small synchronous HTTP/WebSocket front shared by the daemon and the monitor |
| `crates/kiseki-telemetry`, `crates/kiseki-monitor` | telemetry stream format; the monitor's library (history, feed, recordings; no binary: the TUI is `kiseki-cli monitor`, replay is `kiseki-printer replay`) |
| `crates/kiseki-fwbuild` | `cargo build-fw`: resolves build options from a printer config or board and runs cargo in `fw/` |
| `crates/kiseki-flash` | the `--flash` step: probe-rs, Katapult over USB and CAN, RP2040 PICOBOOT |
| `crates/kiseki-uf2` | UF2 files for the RP2040 ROM bootloader |
| `fw/` | separate Cargo workspace for firmware: `kiseki-fw-stm32` (G0B1, H723, F103; chip code in `src/chip/`), `kiseki-fw-rp` (RP2040), `kiseki-fw-support` (host-testable pieces); `fw/test-configs/` the firmware test configs (one image per file, built by `scripts/check-fw.sh`) and, in `boards/`, the build-check fixture boards (no real board: the F103 USB link, the LIS2DW12 accelerometer) |
| `web/` | web front end (Svelte 5, TypeScript, Vite, uPlot): monitor, control and calibration pages |
| `configs/boards/` | real board definition files `<id>.board.kdl` |
| `configs/printers/` | representative printer configs for real hardware, pinned by tests (they also run under `--sim`), and the test G-code files |
| `configs/machines/` | the owner's printers, `bigfoot` (Trident) and `deadender` (Ender 3): include a `configs/printers/` config and replace per-machine nodes; hardware tests run with these, calibrations go here |
| `configs/sim/` | simulator-only board files and the example printers that need them |
| `docs/` | design and decisions; `docs/dev/` developer guide, `docs/user/` user guide |
| `scripts/` | the check scripts (`check-*.sh`) and the landing gate (`landing-gate.sh`); deploy, remote runner, USB capture, agent sync |
| `.claude/agents/` | agent role definitions |

## Docs index

Start with `docs/decisions.md` (what is decided and what is open) and
`docs/dev/README.md` (how the internals work).

| doc | answers |
|---|---|
| `docs/decisions.md` | the decisions that constrain future work, the `unsafe` register, open questions |
| `docs/overview.md` | goals, host/firmware split, timing domains, glossary |
| `docs/dev/` | developer guide, 12 chapters; `12-status.md` is the status of everything |
| `docs/user/` | user guide: building, flashing, config, the programs, G-code, safety, hardware status |
| `docs/development.md` | checks in detail, slow tests, test layout, time in tests, lints, cross-build and deploy to a printer host (`scripts/deploy.sh`) |
| `docs/protocol.md` | wire protocol as implemented |
| `docs/motion.md` | segment format, fixed point, limits, error bounds, segment fit |
| `docs/host-architecture.md` | machine layer: states, faults, clock service, queue, shaping, homing, Z tilt, bed mesh |
| `docs/thermal.md` | heaters, fans, sensors, LEDs: device/host split and the safety argument |
| `docs/std-heater-macros-proposal.md` | three builtin heater commands: named targets, passive sensor or heater range wait, and immediate all-off (built on the simulator) |
| `docs/exclude-object-proposal.md` | cancel one labelled object of a running print: accepted markers, dropped stretch and rejoin, API/CLI/web (all three slices built on the simulator: the G-code layer, API and `kiseki-cli`, the web plate view) |
| `docs/triggered-stops.md` | homing and probing stops, keepalive, host relay |
| `docs/eddy-probe.md`, `docs/rp2040.md`, `docs/tmc2209.md` | the eddy probe (LDC1612), the RP2040 port and Eddy USB, TMC2209 support, each with datasheet references |
| `docs/tmc5160.md` | TMC5160 over SPI: soldered or socket modules, hardware or bit-banged (`gpio`) SPI bus, the 40-bit datagram job, current rule and setup (built on the simulator and in the H723 images, not run on hardware) |
| `docs/board-definition.md`, `docs/config.md` | board file and printer config formats |
| `docs/monitor.md` | telemetry tap, the daemon's monitor feed, `kiseki-cli monitor`, `kiseki-printer replay` |
| `docs/katapult-interface.md` | Katapult interface facts and their sources |
| `docs/hardware-test-queue.md` | board notes, common setup, how hwtest issues work |
| `fw/README.md` | firmware: build tool, images, size budgets, flashing |
| `docs/*-proposal.md` | accepted designs with "as built" sections: daemon, binaries, firmware build, flash, board mode, step timing, firmware contexts, eddy calibration, G-code offset, motion shaping |
| `docs/resonance-measurement-proposal.md` | measuring axis resonances for input shaping: ringing tower and ruler formula, accelerometer (ADXL345 over SPI) sweep and analysis: accepted; slices 1a, 1b, 2, 3, 4 and 6 are built on the simulator (the ringing tower macros and host support; the analysis library, tested on synthetic data; the accelerometer wire, host client and simulated ADXL345; the excitation, measurement run and `resonance.*` methods; the web section on `#/calibration`); slice 5, the STM32G0 firmware that reads the ADXL345 (EBB36), is built and never run on hardware; the hardware tests are outstanding |
| `docs/bed-probing-proposal.md` | one "bed height at a point" measurement for both probe kinds (probe-at, bed mesh, Z tilt, later QGL) and Z tilt with the eddy probe: both slices built on the simulator, not run on hardware |
| `docs/eddy-travel-guard-proposal.md` | the eddy coil watched during probing travel: a triggered X/Y move stops before the bed gets too close (relayed stop, stopping distance, position kept, config, slices): proposal, decisions open; slices 1 to 3 built on the simulator on its recommendations (guarded X/Y travel of every eddy bed measurement, its Z descent and eddy Z homing's move to `xy-position`; `probing { guard-height; guard-slope }`, default 2.5 %; Z tilt's racking clearance dropped where the guard covers the racking, its correction move bounded by its own rule) |
| `docs/ztilt-coarse-level-proposal.md` | Z tilt coarse steps when the bed needs more than `max-correction` within the run's limits (`max-total-correction`, `max-skew`), both probe kinds: scaled steps, parking over the pivots' centre, a prediction check per step, re-homing before the normal rounds; why beds beyond the eddy reading range are beyond those limits on every repo config (design decided 2026-12-07; slice 1 built on the simulator, both probe kinds; not run on hardware) |
| `docs/api-object-model-proposal.md` | the remote API's object model: objects per configured thing, discovery and schema, subscriptions with deltas, one model for pages, extensions, macros and generic clients (design accepted 2026-12-06; OM0 (macro names), OM1 (the object model, `objects.*` reads and topic, schema), OM1b (macros read the model) and OM2 (web pages, `kiseki-cli`, `kiseki-cli model`) built on the simulator, the `state` topic retired; revisits daemon decision 3) |
| `docs/daemon-front-door-proposal.md` | daemon slice 4 apart from the object model: intranet threat model, API tokens, the monitor's stream through the daemon's port, control page gaps (design accepted 2026-12-06; API tokens and the control page gaps built on the simulator and in-process servers; the monitor proxy built, then removed by K-668) |
| `docs/monitor-in-daemon-proposal.md` | the monitor's feed (history, `/monitor/ws`, `/monitor/history`) in the daemon process, `kiseki-monitor` binary retired: in-process sink, contained feed panics, byte-budget history, flags, TUI and record in `kiseki-cli`, replay in `kiseki-printer`, slices (decided 2026-12-11; slices 1 to 3 built on the simulator: the library, the sink, the daemon serving the feed with contained panics, `kiseki-cli monitor`, `kiseki-printer replay`, the binary and the raw socket removed) |
| `docs/usb-traffic-proposal.md` | the Trident's FE1.1S hub resets during stall moves (ksk-g0ot): what our code puts on each USB endpoint per phase, ranked hypotheses, the usbmon/ftrace measurement on the host (`scripts/usb-capture.sh`, `scripts/usbmon-summary.py`), ranked traffic changes: proposal, decisions open, not built |
| `docs/can-bridge-proposal.md`, `docs/gs-usb-interface.md` | a USB mainboard (Manta M8P, Sovol Zero H750) as the host's CAN interface: a gs_usb interface next to CDC-ACM, bridge images as 1d50:606f, the OS sets the bit rate, own FDCAN driver, sessions and faults, config, flashing, slices (design decided 2026-12-08); the kernel gs_usb interface facts with sources: slices 1 (the gs_usb protocol core) and 3 (host and config) built and tested on the host and the simulator, slice 2 (the H723 bridge firmware) and its H750 port built, not run on hardware |
| `docs/driver-table-proposal.md` | every stepper driver known at build time: a per-motor table from board file + printer config (`socket-modules` build option), one driver task for any mix of UART, line and SPI drivers, every register-bus driver gated from boot, motors no stepper uses inert, `comm-pin-idle` for module-less socket pins, `kiseki/driver/attach` removed (design accepted 2026-12-08; all slices built on the simulator and in the images, not run on hardware) |
| `docs/fw-test-configs-proposal.md` | every firmware image through `cargo build-fw`: test config files (`fw/test-configs/`, a `test-build` header plus config nodes) replace the `KISEKI_*` variables and per-chip aliases; `check-fw.sh` loops over them; `--run`, rust-analyzer view, fixture boards moved (decided 2026-12-08; not built) |
| `docs/iteration-speed-proposal.md` | faster build and test cycle with several agents on one machine: measured baseline (debug info is 87 % of the test executables, 145 test binaries, sccache 0 cross-workspace hits), line-tables-only debug info, one test binary per large crate, niced everyday checks, opt-in affected-only tests (accepted 2026-12-09, K-585; all four slices built: `debug = "line-tables-only"`, one `integration` test binary each in kiseki-machine, kiseki-gcode and kiseki-printer, niced everyday checks, `scripts/check-host.sh affected`) |
| `docs/kinematics-trait-proposal.md` | kinematics as a trait (K-383): inventory of every matrix use, the trait surface, static dispatch (user direction 2026-12-09: no kinematics on devices, host `dyn` allowed but avoided), bit-identical linear path proved by golden digests, what delta and polar would need (fitted segments, varying limits, motor-space homing, non-box workspace), slices (design accepted 2026-12-09; slices 0 to 5 built on the simulator, K-383's seam complete: golden digests, the type and trait in `kiseki_config::kinematics`, every machine caller, homing and config validation on the trait, and a test-only non-linear variant running every failure path, with decisions (a) to (d) of 2026-12-09 (a triggered stop without a position faults); still refused until built: kinematics needing fitted segments and motor-space homing; reach checks during homing PROPOSED, K-613) |
| `docs/h7-dma-step-output-proposal.md` | precisely timed steps on the STM32H7 (H723, H750; Sovol Zero first) by timer-paced DMA playback (`step-output "precise-dma"`): TIM5 pacer, TIM8 dead-man gate, per-port BSRR rings filled by the motion tick, stops and exact counts, what it buys on the Zero, slices; the option values renamed by mechanism (`burst`, `precise-interrupt`, `precise-dma`) (design accepted 2026-12-11 with all eight recommendations; built for the H723 and H750, bench-tested on the Sovol Zero's H750 only, whose config uses it; how it works: `docs/dev/06a-dma-step-output.md`) |
| `docs/extensions-proposal.md` | extensions (Python host process, `printer` object, lockstep virtual time) and extended G-code macros: proposal, not built |
| `docs/extensions-and-api.md`, `docs/prior-art.md` | extension and API design (not built); Prunt and printhor compared |

## Working rules

- **Clean-room.** Never read or port Klipper, Kalico, Marlin or grbl code,
  docs or web front ends. Three user-granted exceptions:
  1. Katapult's docs, and minimal source, for its external interface facts
     only (`docs/katapult-interface.md`); no code.
  2. The user's own eddy-ng at `~/proj/k/ng/eddy-ng` may be read in full
     for how a working eddy probe behaves. Write all code fresh; port
     nothing line by line from `eddy-ng/sensor_ldc1612_ng.c`,
     `probe_eddy_ng/ldc1612_ng.py` or `probe_eddy_ng/probe_eddy_ng.py`
     (other authors' copyright: behaviour only, no comments or structure).
     Nothing else under `~/proj/k` may be read.
  3. Printer configuration files for those firmwares may be read for facts
     about a printer (pins, rotation distances, currents). Ask the user for
     the file, never fetch one; copy no structure or comments; never commit
     it.
- **Reference PDFs** (datasheets, reference manuals) live outside the repo
  in `~/proj/kiseki-docs/`. Look there before downloading; save new ones
  there as `<part>_<kind>_<revision>.pdf`; cite document, revision and page
  in the docs. Never commit them; no GPL sources or configs go there.
  Bench results (raw outputs, captures, bench ELFs, `RESULTS-*.md`) go in
  `~/proj/kiseki-docs/bench-results/`.
- **Build directories.** Every agent builds in its own jj workspace's
  `target/` (removed with the workspace); leave `CARGO_TARGET_DIR` unset.
  The one cache outside the repo is `~/.cache/kiseki-miri` (the Miri line
  below). Never keep results or notes under `~/.cache`.
- Licence MPL-2.0. No personal names or emails in files.
- **The code is the truth.** If a doc disagrees with code, fix the doc or
  open an issue.
- **Decisions.** `docs/decisions.md` holds only what constrains future
  work: user decisions on direction, safety or architecture, standing
  rules, the `unsafe` register, open questions. Add a user decision of that
  kind with its date. Do not add implementation details, syntax, defaults
  or your own choices: describe those in the feature's doc, and list the
  choices a user would notice in your report so the coordinator can ask.
- **Device crates** are no_std, no alloc, no panics on any input. `unsafe`
  is allowed where necessary, never as a convenience: small, with a
  `SAFETY:` comment, allowed on that item only (crates stay
  `deny(unsafe_code)`), and listed in the `unsafe` register.
- **Wire and evaluator.** A wire or evaluator change changes `SCHEMA_HASH`;
  host and device evaluators must stay bit-exact. Do not bump
  `PROTOCOL_VERSION` until a test version is tagged.
- Build structure and capability first; record optimisation ideas as issues.
- Host code takes time and blocking from `kiseki-time` (clippy enforces);
  end-to-end tests run in virtual time.
- Safety reaction times up to about 1 s are fine; do not add complexity to
  shave them.

## Workflow

**Branches and integration**

- Every piece of work happens in its own jj workspace on its own bookmark,
  never in the main checkout:
  `jj workspace add --name <n> -r main ../kiseki-ws-<n>`, work and commit
  there, keep the bookmark on the latest commit
  (`jj bookmark set <n> -r @-`). Never move `main` from a work branch.
- Landing is gated: the work is finished and reviewed, its chain is rebased
  onto the latest `main` with no conflicted commit, and
  `scripts/landing-gate.sh ... land` passes in the branch's workspace: it
  runs the gate and advances `main` itself. Only one gate runs at a time;
  if another holds the lock it says so and runs nothing: follow its
  message (wait, check whether `main` moved, rebase if it did, retry).
  Afterwards `jj workspace forget <n>` and remove the directory.
- A cross-cutting change to shared foundations (test infrastructure, a
  rename, the protocol framework, the time abstraction) lands on `main`
  before other work starts. Avoid two in-flight branches that touch the
  same crates.
- Keep branches small: one feature per branch, landed soon.
- **Commit messages** are short and clean, git style:
  - a title line of at most 72 characters: `area: what changed`, with
    the Lific issue id at the end, e.g.
    `fw: CAN bridge on the STM32H750 (K-123)`; older commits carry
    bean ids (`ksk-xxxx`), mapped on the Lific page "Bean to Lific mapping";
  - a blank line, then a body wrapped at 72 columns: a few sentences
    or a short bullet list saying what changed and why, and what is not
    done or not run on hardware;
  - no file-by-file inventory, no check results or durations (those go
    in the handoff note), no long chains of `;`-joined clauses in the
    title.

  Write it with `jj commit -m "<title>" -m "<body>"` (each `-m` is a
  paragraph) or `jj describe` in an editor. When a fix round or a squash
  changes what a commit does, update its message (`jj describe -r <c>`).

**Checks and tests**

- Two levels. An agent validating its own work runs the **everyday
  checks**: `scripts/check-host.sh` and `scripts/check-fw-config.sh`, plus
  `scripts/check-fw.sh` and `scripts/check-web.sh` when the change touches
  what they build. The **landing gate** runs once, on the rebased result,
  just before `main` is advanced: `scripts/landing-gate.sh` (`cargo
  test-gate`, then the serial step `cargo test-realtime` on its own, on
  top of the everyday checks; words add `fw`, `web`, `miri`). Miri is
  never part of an agent's own validation. `skip-miri` lands without Miri
  where the branch touches its paths: only when the user said so.
- The firmware checks have two sets: normal (`scripts/check-fw.sh`, one
  image per chip family and feature) and full (`scripts/check-fw.sh full`,
  every variation; on demand or daily CI, not in everyday work or a
  normal gate unless the change is to build options or board selection).
- Slow tests (listed in `.config/nextest.toml` and `docs/development.md`
  "Slow tests", each with its area) run outside the gate only when a task
  touches their area; that task runs them itself before review. A new test
  that takes 10 s or more in the full parallel run goes on the list.
- The serial step holds the load-sensitive real-time tests; outside the
  gate it runs only for a task touching their area (same table).
- **Report the durations.** Every check script prints how long each large
  step (each test suite, each image over 10 s) and the whole run took;
  the landing gate prints each part's. Put those numbers in every report
  and handoff, and the coordinator passes them on to the user, so the
  cost of the checks can be tracked.
- Run each check once. Iterate on one crate or test first. No repeated-run
  or "under load" passes unless chasing a specific timing bug.
- Iterate in the workspace feature set: `cargo test-quick -E
  'package(x)'` (or `scripts/check-host.sh affected`), never `-p x`
  (a second build of the dependencies; `docs/development.md` "Checks").
- Long runs go under `timeout 600`; a timeout is a failure to diagnose,
  never retried. Every wait loop in a threaded test has an iteration cap.
- Leave no background processes behind.

**Reviews**

- Independent review before landing. One review and one fix round is the
  norm; a further delta review only for safety-critical code (anything that
  can keep a heater or motor energised).
- A fix round squashes its changes into the commits they correct; it adds
  no commits of its own.
- Reviewers are read-only, try to break the claims, and write numbered
  findings to a file. The message back to the coordinator is a short
  summary (verdict, counts, check results, file path).
- Every hardware-dependent claim gets an hwtest issue (`hwtest NNN: ...`,
  next free number, label `hwtest`, module `hardware-test`, a step in the
  printer's "Hardware tests: ..." plan, naming the implementation issue;
  `docs/hardware-test-queue.md`). A feature issue is done when only its
  hwtests remain.

**Coordinating agents**

- Roles are defined in `.claude/agents/`: `implementer`, `reviewer`,
  `fixer`, `integrator`, `scout`, `designer`, `bench` (the only one that
  touches the board). Name the model on every dispatch (`sonnet` or
  `opus`); sub-agents never run on the coordinator's model unless the user
  asks.
- Approved code changes go to an implementer or fixer plus a reviewer; the
  coordinator does not write them inline.
- Give each agent a narrow brief: the two or three docs that matter and the
  code it will touch.
- Start a fresh agent for a new round once a builder's context is large
  (about 200k tokens), with a short handoff note and the review file.
- Cheaper model for mechanical work (rebases, ports, simple fix rounds);
  the strongest for design and safety-critical building and review.

## Checks

The check commands live in `scripts/` (each step under `timeout 600`,
stopping at the first failure; details in `docs/development.md`). Tests
run under `cargo-nextest` (`cargo install cargo-nextest --locked`, 0.9.123
or newer; `.config/nextest.toml`).

| script | what | when |
|---|---|---|
| `scripts/check-host.sh` | `cargo test-quick`, doc-tests, clippy (also: no direct clock/sleep/blocking in host code), fmt, the device crates' no_std cross-build | everyday (niced, like the other everyday scripts; `affected`: opt-in for iterating, the tests of the changed crates and their dependents) |
| `scripts/check-fw-config.sh` | `cargo build-fw ... --print` for every board, config device and build option, and the flash plans (dry runs; builds nothing) | everyday; add a line when a board, config, device or option is added |
| `scripts/check-fw.sh [--out DIR] [NAME...]` | firmware, normal set: fmt, fw-support tests, then every test config in `fw/test-configs/` (one image per file through `cargo build-fw`: the images of the repo's printers and per chip family the most complete feature images; the tick-code guard and clippy where the file's `test-build` header asks); `--out DIR` keeps the images, `NAME` builds only those | when the change touches what `fw/` builds |
| `scripts/check-fw.sh full` | also `fw/test-configs/full/` (other boards of a family, a feature on another bus, features off, the bench image) and the F1 USB/CAN refusals | rarely: on demand, daily CI, or a change to build options or board selection |
| `scripts/check-web.sh` | web front end (Node 22) | when `web/`, the telemetry format or `kiseki-api` changed |
| `scripts/check-miri.sh` | both Miri lines (nightly, `rustup +nightly component add miri`) | landing gate only, when the branch touches `fw/kiseki-fw-support`, `kiseki-fw-core`, `kiseki-proto`, `kiseki-motion-eval` or `kiseki-link` |
| `scripts/landing-gate.sh [fw\|fw-full] [web] [miri\|skip-miri] [land]` | `check-fw-config.sh`, `check-host.sh gate` (`cargo test-gate`), then `cargo test-realtime` alone, then the named sets; `land` advances `main` on success | landing; one at a time per machine |

`scripts/landing-gate.sh --help` has the details: it refuses to start when
the branch is not on the current `main`, has a conflicted commit, or
touches Miri's paths without `miri` or `skip-miri` (the latter only on the
user's word; the summary then says Miri was skipped); it exits 75 without
running anything when another gate holds the lock. Each script ends with
its durations (steps of 10 s or more, and the total), the gate with each
part's: report them.

New board or build option: a `--print` line in `check-fw-config.sh`; its
most complete image a test config in `fw/test-configs/`, further variations
in the full set. A new module with or supporting `unsafe`: add it to the
Miri filter in `check-miri.sh`.

HTML site of the guides (only to read them or after changing
`docs/tools/`): `docs/build-html.sh` writes `docs/_site/` (ignored).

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
