**IMPORTANT**: before you do anything else, run the `beans prime` command and heed its output.

This repository uses `jj` for version control. Use `jj` commands, do not use `git` commands.

Commit after every finished large task. You can always squash changes into that commit if
additional work is needed.

You do not need to use `beans` to track exploratory work or exploratory discussions. Only use beans to track
actual work, either current or future. The result of an exploration may be to create a bean to track that future
work, but the exploration itself does not need to be tracked.

**Keep this file short.** It holds what every agent needs on every task:
what the project is, where things are, the rules, the workflow, the checks.
It is not a status log or a changelog: status goes in
`docs/dev/12-status.md`, the detail of a feature in its doc, the history of
a piece of work in its bean. Touch the maps below only when a crate or a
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

Nothing has run on hardware unless its hwtest bean says so.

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
| `crates/kiseki-config` | printer config loader, validated against board files; derives firmware options |
| `crates/kiseki-thermal` | sensor curves, controllers, model fit, runaway monitor, simulated plant |
| `crates/kiseki-machine` | machine layer: bring-up, supervision and faults, kinematics, print-time queue, lookahead, shaping, segment generation, homing, Z tilt, bed mesh; `sim` feature: simulated printer |
| `crates/kiseki-gcode` | G-code layer over the machine; print job runner |
| `crates/kiseki-api` | wire types of the daemon API (no I/O) |
| `crates/kiseki-printer` | `kiseki-printer`: the host daemon and its one-shot modes (`check`, `run`, `exec`) |
| `crates/kiseki-cli` | `kiseki-cli`: client of a running daemon; `console` and `tui` |
| `crates/kiseki-device` | `kiseki-device`: device-level debug tool |
| `crates/kiseki-httpd` | small synchronous HTTP/WebSocket front shared by the daemon and the monitor |
| `crates/kiseki-telemetry`, `crates/kiseki-monitor` | telemetry tap stream format; `kiseki-monitor` (TUI, record/replay, web feed) |
| `crates/kiseki-fwbuild` | `cargo build-fw`: resolves build options from a printer config or board and runs cargo in `fw/` |
| `crates/kiseki-flash` | the `--flash` step: probe-rs, Katapult over USB and CAN, RP2040 PICOBOOT |
| `crates/kiseki-uf2` | UF2 files for the RP2040 ROM bootloader |
| `fw/` | separate Cargo workspace for firmware: `kiseki-fw-stm32` (G0B1, H723, F103; chip code in `src/chip/`), `kiseki-fw-rp` (RP2040), `kiseki-fw-support` (host-testable pieces); `fw/check-boards/` build-check fixture boards (no real board: the F103 USB link, the LIS2DW12 accelerometer) |
| `web/` | web front end (Svelte 5, TypeScript, Vite, uPlot): monitor, control and calibration pages |
| `configs/boards/` | real board definition files `<id>.board.kdl` |
| `configs/printers/` | representative printer configs for real hardware, pinned by tests (they also run under `--sim`), and the test G-code files |
| `configs/machines/` | the owner's printers, `bigfoot` (Trident) and `deadender` (Ender 3): include a `configs/printers/` config and replace per-machine nodes; hardware tests run with these, calibrations go here |
| `configs/sim/` | simulator-only board files and the example printers that need them |
| `docs/` | design and decisions; `docs/dev/` developer guide, `docs/user/` user guide |
| `.beans/` | work tracking; completed beans carry change summaries |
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
| `docs/monitor.md` | telemetry tap and `kiseki-monitor` |
| `docs/katapult-interface.md` | Katapult interface facts and their sources |
| `docs/hardware-test-queue.md` | board notes, common setup, how hwtest beans work |
| `fw/README.md` | firmware: build tool, images, size budgets, flashing |
| `docs/*-proposal.md` | accepted designs with "as built" sections: daemon, binaries, firmware build, flash, board mode, step timing, firmware contexts, eddy calibration, G-code offset, motion shaping |
| `docs/resonance-measurement-proposal.md` | measuring axis resonances for input shaping: ringing tower and ruler formula, accelerometer (ADXL345 over SPI) sweep and analysis: accepted; slices 1a, 1b, 2, 3, 4 and 6 are built on the simulator (the ringing tower macros and host support; the analysis library, tested on synthetic data; the accelerometer wire, host client and simulated ADXL345; the excitation, measurement run and `resonance.*` methods; the web section on `#/calibration`); slice 5, the STM32G0 firmware that reads the ADXL345 (EBB36), is built and never run on hardware; the hardware tests are outstanding |
| `docs/bed-probing-proposal.md` | one "bed height at a point" measurement for both probe kinds (probe-at, bed mesh, Z tilt, later QGL) and Z tilt with the eddy probe: both slices built on the simulator, not run on hardware |
| `docs/eddy-travel-guard-proposal.md` | the eddy coil watched during probing travel: a triggered X/Y move stops before the bed gets too close (relayed stop, stopping distance, position kept, config, slices): proposal, decisions open; slices 1 to 3 built on the simulator on its recommendations (guarded X/Y travel of every eddy bed measurement, its Z descent and eddy Z homing's move to `xy-position`; `probing { guard-height; guard-slope }`, default 2.5 %; Z tilt's racking clearance dropped where the guard covers the racking, its correction move bounded by its own rule) |
| `docs/ztilt-coarse-level-proposal.md` | Z tilt coarse steps when the bed needs more than `max-correction` within the run's limits (`max-total-correction`, `max-skew`), both probe kinds: scaled steps, parking over the pivots' centre, a prediction check per step, re-homing before the normal rounds; why beds beyond the eddy reading range are beyond those limits on every repo config (design decided 2026-12-07; slice 1 built on the simulator, both probe kinds; not run on hardware) |
| `docs/api-object-model-proposal.md` | the remote API's object model: objects per configured thing, discovery and schema, subscriptions with deltas, one model for pages, extensions, macros and generic clients (design accepted 2026-12-06; OM0 (macro names), OM1 (the object model, `objects.*` reads and topic, schema), OM1b (macros read the model) and OM2 (web pages, `kiseki-cli`, `kiseki-cli model`) built on the simulator, the `state` topic retired; revisits daemon decision 3) |
| `docs/daemon-front-door-proposal.md` | daemon slice 4 apart from the object model: intranet threat model, API tokens, the monitor's stream through the daemon's port, control page gaps (design accepted 2026-12-06; API tokens, the monitor proxy and the control page gaps built on the simulator and in-process servers) |
| `docs/usb-traffic-proposal.md` | the Trident's FE1.1S hub resets during stall moves (ksk-g0ot): what our code puts on each USB endpoint per phase, ranked hypotheses, the usbmon/ftrace measurement on the host (`scripts/usb-capture.sh`, `scripts/usbmon-summary.py`), ranked traffic changes: proposal, decisions open, not built |
| `docs/can-bridge-proposal.md`, `docs/gs-usb-interface.md` | a USB mainboard (Manta M8P, Sovol Zero H750) as the host's CAN interface: a gs_usb interface next to CDC-ACM, bridge images as 1d50:606f, the OS sets the bit rate, own FDCAN driver, sessions and faults, config, flashing, slices (design decided 2026-12-08); the kernel gs_usb interface facts with sources: slices 1 (the gs_usb protocol core) and 3 (host and config) built and tested on the host and the simulator, slice 2 (the H723 bridge firmware) and its H750 port built, not run on hardware |
| `docs/driver-table-proposal.md` | every stepper driver known at build time: a per-motor table from board file + printer config (`socket-modules` build option), one driver task for any mix of UART, line and SPI drivers, every register-bus driver gated from boot, motors no stepper uses inert, `comm-pin-idle` for module-less socket pins, `kiseki/driver/attach` removed (design accepted 2026-12-08; not built) |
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
  open a bean.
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
- Build structure and capability first; record optimisation ideas as beans.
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
  onto the latest `main` with no conflicted commit, and the landing gate
  passes on the rebased result; only then is `main` advanced. Afterwards
  `jj workspace forget <n>` and remove the directory.
- A cross-cutting change to shared foundations (test infrastructure, a
  rename, the protocol framework, the time abstraction) lands on `main`
  before other work starts. Avoid two in-flight branches that touch the
  same crates.
- Keep branches small: one feature per branch, landed soon.

**Checks and tests**

- Two levels. An agent validating its own work runs the **everyday
  checks**: `cargo test-quick`, doc-tests, clippy, fmt, and the firmware
  and web blocks when the change touches what they build. The **landing
  gate** runs once, on the rebased result, just before `main` is advanced:
  `cargo test-gate`, then the serial step `cargo test-realtime` on its own,
  on top of the everyday checks, and both Miri lines when the branch
  touches what they cover (the list is with the Miri lines under "Checks").
  Miri is never part of an agent's own validation.
- Slow tests (listed in `.config/nextest.toml` and `docs/development.md`
  "Slow tests", each with its area) run outside the gate only when a task
  touches their area; that task runs them itself before review. A new test
  that takes 10 s or more in the full parallel run goes on the list.
- The serial step holds the load-sensitive real-time tests; outside the
  gate it runs only for a task touching their area (same table).
- Run each check once. Iterate on one crate or test first. No repeated-run
  or "under load" passes unless chasing a specific timing bug.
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
- Every hardware-dependent claim gets an hwtest bean (`hwtest NNN: ...`,
  next free number, under the area's hwtest epic, naming the implementation
  bean; `docs/hardware-test-queue.md`). A feature bean is complete when
  only its hwtests remain.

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

Tests run under `cargo-nextest` (`cargo install cargo-nextest --locked`, 0.9.123 or newer;
`.config/nextest.toml`). Details: `docs/development.md`.

Host workspace:

```sh
cargo test-quick                         # everyday: every test except the slow ones
cargo test-gate                          # landing gate: every test but the serial step's
cargo test-realtime                      # serial step, on its own: gate (after test-gate) or its area
cargo test --workspace --doc             # doc-tests (nextest does not run them)
cargo clippy --workspace --all-targets   # also: no direct clock/sleep/blocking in host code
cargo fmt --check
cargo build --release --target thumbv6m-none-eabi --target thumbv7m-none-eabi \
    -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core
```

The firmware build tool, resolve only (builds nothing). Add a line when a
board, config or device is added:

```sh
cargo build-fw configs/boards/btt-skr-mini-e3-v3.0.board.kdl --board --print >/dev/null \
  && cargo build-fw btt-ebb36-v1.2 --board --print >/dev/null \
  && cargo build-fw btt-octopus-v1.1-h723 --board --print >/dev/null \
  && cargo build-fw btt-manta-m8p-v2.0 --board --print >/dev/null \
  && cargo build-fw btt-eddy-usb --board --print >/dev/null \
  && cargo build-fw sovol-zero-main --board --print >/dev/null \
  && cargo build-fw sovol-zero-toolhead --board --config-node 'firmware { status-pin "PC13"; unused-motors "E"; }' --print >/dev/null
cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main --print >/dev/null \
  && cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main --print >/dev/null \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --print >/dev/null \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device eddy --print >/dev/null \
  && cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --print >/dev/null
# the SPI bus option: only from an `spi-bus` declaration (none in the repo's real configs)
! cargo build-fw btt-manta-m8p-v2.0 --board --print | grep -q 'spi-bus' \
  && cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'spi-bus "drivers" from="main:MOT-SPI"' --print \
     | grep -q 'spi-bus "MOT-SPI"'
# the owner's machines (configs/machines/): they resolve, nothing more
cargo build-fw configs/machines/deadender.kdl --device main --print >/dev/null \
  && cargo build-fw configs/machines/deadender.kdl --device eddy --print >/dev/null \
  && cargo build-fw configs/machines/bigfoot.kdl --device main --print >/dev/null \
  && cargo build-fw configs/machines/bigfoot.kdl --device tool --print >/dev/null
# the driver table's socket modules: from the steppers, or board mode's firmware node
cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main --print \
  | grep -q 'socket-modules "M1=tmc2209,M2=tmc2209,M3=tmc2209,M4=tmc2209,M5=tmc2209"' \
  && cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'spi-bus "d" from="main:MOT-SPI"' \
     --config-node 'firmware { socket-modules "M5=tmc2209@1" "M2=tmc5160"; }' --print \
     | grep -q 'socket-modules "M2=tmc5160,M5=tmc2209@1"'
# the CAN bridge option (no repo config declares a bridge)
cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'bridge "can" interface="can0"' --print \
  | grep -q 'can-bridge "can"' \
  && cargo build-fw sovol-zero-main --board --config-node 'bridge "can" interface="can0"' --print \
  | grep -q 'can-bridge "can"'
# the accelerometer option: only with the node, not from its declared bus (no real config declares one yet)
cargo build-fw btt-ebb36-v1.2 --board --config-node 'spi-bus "accel" from="main:SPI2"' \
    --config-node 'accelerometer "a" from="main:ADXL345" bus="accel"' --print \
  | grep -q 'accelerometer "ADXL345"' \
  && ! cargo build-fw btt-ebb36-v1.2 --board --config-node 'spi-bus "accel" from="main:SPI2"' --print \
     | grep -q 'accelerometer "'
# the LIS2DW12 accelerometer (ksk-bthe; build-check fixture board, no real board): the chip
# from the board resource's kind
cargo build-fw fw/check-boards/stm32g0b1-lis2dw-check.board.kdl --board --config-node 'spi-bus "accel" from="main:SPI2"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"' --print | grep -q 'accelerometer "LIS2DW"'
# the F1's hardware SPI bus (ksk-nadl): the toolhead's SPI2, opened when declared
cargo build-fw sovol-zero-toolhead --board --config-node 'firmware { status-pin "PC13"; unused-motors "E"; }' \
    --config-node 'spi-bus "accel" from="main:SPI2"' --print | grep -q 'spi-bus "SPI2"'
# the F1 USB link (ksk-pirk; build-check fixture board, no real board): Katapult over USB,
# and USB with a CAN bridge refused (they share the F103's packet SRAM)
cargo build-fw fw/check-boards/stm32f103-usb-check.board.kdl --board --config-node 'link "usb" id="f1"' \
    --config-node 'firmware { status-pin "PC13"; }' --flash --print | grep -q 'method        katapult (bootloader katapult, USB link)' \
  && cargo build-fw fw/check-boards/stm32f103-usb-check.board.kdl --board --config-node 'link "usb"' \
    --config-node 'bridge "can" interface="can0"' --config-node 'firmware { status-pin "PC13"; }' --print 2>&1 \
  | grep -q 'share one 512-byte packet SRAM'
# the I2C bus: only from an `i2c-bus` declaration (board mode declares the board probe's)
! cargo build-fw configs/boards/btt-skr-mini-e3-v3.0.board.kdl --board --print | grep -q 'i2c-bus' \
  && cargo build-fw btt-eddy-usb --board --print | grep -q 'i2c-bus "LDC-I2C"'
# the flash plan (dry run: touches no board, runs no probe-rs)
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --flash-method probe-rs --print >/dev/null \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --print | grep -q 'method        katapult' \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device eddy --flash --print | grep -q 'method        rp2040-rom' \
  && cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --print | grep -q 'method        rp2040-rom' \
  && cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main --flash --print | grep -q 'method        katapult' \
  && cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --flash --print | grep -q 'method        katapult over CAN'
# one real image through the tool, the tightest (EBB36 CAN, 72 % of its flash; its budget is 95 % since 2026-12-06)
cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool
```

Firmware (when the change touches what `fw/` builds): every image (each
link fails above its flash budget), the tick code guard, one clippy per
chip family and profile, fmt, fw-support tests:

```sh
(cd fw && cargo fmt --check && cargo build --release && ./check-tick-code.sh \
  && KISEKI_I2C_BUS=EXP1.4,EXP1.5 cargo build --release \
  && KISEKI_I2C_BUS=EXP1.8,EXP1.6 cargo build --release \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_LINK=usb cargo build-small \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_I2C_BUS=I2C.3,I2C.4 cargo build-small \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_I2C_BUS=I2C.3,I2C.4 KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=ADXL345 cargo build-small \
  && DEFMT_LOG=off KISEKI_BOARD=fw/check-boards/stm32g0b1-lis2dw-check.board.kdl KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=LIS2DW cargo build-small \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_SPI_BUS=SPI1 cargo build-small \
  && ./check-tick-code.sh target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32 \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_UNUSED_MOTORS=E cargo build-small \
  && ./check-tick-code.sh target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32 \
  && KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 cargo build-h7 \
  && KISEKI_BOARD=btt-octopus-v1.1-h723 KISEKI_SPI_BUS=SPI1 cargo build-h7 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_SPI_BUS=MOT-SPI KISEKI_SOCKET_MODULES=M1=tmc2209,M2=tmc5160 cargo build-h7 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_SPI_BUS=SPI3 cargo build-h7 \
  && KISEKI_BOARD=sovol-zero-main cargo build-h750 \
  && KISEKI_BOARD=sovol-zero-main KISEKI_SPI_BUS=DRV-SPI cargo build-h750 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_CAN_BRIDGE=can cargo build-h7 \
  && KISEKI_BOARD=sovol-zero-main KISEKI_CAN_BRIDGE=can cargo build-h750 \
  && KISEKI_BOARD=sovol-zero-toolhead KISEKI_STATUS_PIN=PC13 KISEKI_UNUSED_MOTORS=E cargo build-f1 \
  && KISEKI_BOARD=sovol-zero-toolhead KISEKI_STATUS_PIN=PC13 KISEKI_UNUSED_MOTORS=E KISEKI_SPI_BUS=SPI2 cargo build-f1 \
  && KISEKI_BOARD=fw/check-boards/stm32f103-usb-check.board.kdl KISEKI_STATUS_PIN=PC13 cargo build-f1 \
  && (KISEKI_BOARD=fw/check-boards/stm32f103-usb-check.board.kdl KISEKI_STATUS_PIN=PC13 KISEKI_CAN_BRIDGE=can \
      cargo build-f1 2>&1 | grep -q 'share one 512-byte packet SRAM') \
  && (KISEKI_BOARD=fw/check-boards/stm32f103-usb-check.board.kdl KISEKI_STATUS_PIN=PC13 cargo rustc -p kiseki-fw-stm32 \
      --release --target thumbv7m-none-eabi --no-default-features --features stm32f103re -- --cfg link_can 2>&1 \
      | grep -q 'share one 512-byte packet SRAM') \
  && ./check-tick-code.sh target/thumbv7m-none-eabi/release/kiseki-fw-stm32 \
  && KISEKI_STEP_OUTPUT=timed KISEKI_STEP_MIRROR=PB5,PB8,PB9 cargo build --release --features bench-stream \
  && KISEKI_STEP_OUTPUT=timed cargo clippy --release \
  && KISEKI_STEP_OUTPUT=timed cargo build --release && ./check-tick-code.sh \
  && KISEKI_I2C_BUS=EXP1.4,EXP1.5 cargo clippy --release \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 cargo clippy-small \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=ADXL345 cargo clippy-small \
  && DEFMT_LOG=off KISEKI_BOARD=fw/check-boards/stm32g0b1-lis2dw-check.board.kdl KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=LIS2DW cargo clippy-small \
  && DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_SPI_BUS=SPI1 cargo clippy-small \
  && KISEKI_BOARD=btt-octopus-v1.1-h723 cargo clippy-h7 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 cargo clippy-h7 \
  && KISEKI_BOARD=btt-octopus-v1.1-h723 KISEKI_SPI_BUS=SPI1 cargo clippy-h7 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_SPI_BUS=MOT-SPI KISEKI_SOCKET_MODULES=M1=tmc2209,M2=tmc5160 cargo clippy-h7 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_SPI_BUS=SPI3 cargo clippy-h7 \
  && KISEKI_BOARD=sovol-zero-main cargo clippy-h750 \
  && KISEKI_BOARD=sovol-zero-main KISEKI_SPI_BUS=DRV-SPI cargo clippy-h750 \
  && KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_CAN_BRIDGE=can cargo clippy-h7 \
  && KISEKI_BOARD=sovol-zero-main KISEKI_CAN_BRIDGE=can cargo clippy-h750 \
  && KISEKI_BOARD=sovol-zero-toolhead KISEKI_STATUS_PIN=PC13 KISEKI_UNUSED_MOTORS=E cargo clippy-f1 \
  && KISEKI_BOARD=sovol-zero-toolhead KISEKI_STATUS_PIN=PC13 KISEKI_UNUSED_MOTORS=E KISEKI_SPI_BUS=SPI2 cargo clippy-f1 \
  && KISEKI_BOARD=fw/check-boards/stm32f103-usb-check.board.kdl KISEKI_STATUS_PIN=PC13 cargo clippy-f1 \
  && KISEKI_I2C_BUS=LDC-I2C cargo build-rp && (cd .. && cargo run -q -p kiseki-uf2 -- \
       fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp fw/target/kiseki-eddy-usb.uf2) \
  && KISEKI_I2C_BUS=LDC-I2C cargo clippy-rp && cargo clippy-rp \
  && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)
```

Miri (landing gate only; nightly toolchain, `rustup +nightly component add
miri`), for the host-testable modules that contain or directly support
`unsafe` code. Add each new such module to the filter. Run both lines only
when the branch's diff against `main` touches what they cover:
`fw/kiseki-fw-support`, `crates/kiseki-fw-core`, a crate those build on
(`kiseki-proto`, `kiseki-motion-eval`, `kiseki-link`), or the Miri lines
themselves; otherwise skip them and say so in the landing report:

```sh
(cd fw && CARGO_TARGET_DIR=$HOME/.cache/kiseki-miri timeout 600 cargo +nightly miri test \
    -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu -- log_ring spsc irq_cell mailbox)
timeout 600 cargo +nightly miri test -p kiseki-fw-core -- ctx_ tests_schedule
```

Web front end (Node 22; only when `web/`, the telemetry format or
`kiseki-api` changed):

```sh
(cd web && npm ci && npm run check && npm run lint && npm test && npm run build)
```

HTML site of the guides (only to read them or after changing
`docs/tools/`): `docs/build-html.sh` writes `docs/_site/` (ignored).
