---
# ksk-uzlr
title: Developer guide (docs/dev) and user guide (docs/user)
status: completed
type: task
created_at: 2026-11-30T07:46:32Z
updated_at: 2026-11-30T07:46:32Z
---

Two new document sets written against the code on main: docs/dev (internals guide, 12 chapters) and docs/user (using Kiseki today, 8 pages). Plain Markdown with Mermaid diagrams. Docs only.

- [x] docs/dev
- [x] docs/user
- [x] AGENTS.md docs index rows
- [x] list of contradictions between existing docs and code

- [x] HTML site generator (`docs/build-html.sh`, `docs/tools/`), added on the owner's request

## Summary of Changes

* `docs/dev/` (README + 12 chapters, about 2 700 lines, 20 Mermaid diagrams): overview, repository map, wire protocol, motion, firmware architecture, step output and drivers, thermal, triggered stops, host, simulator and tests, build system, where things stand. Written from the code on `main`; existing docs used as a guide to where things are.
* `docs/user/` (README + 8 pages, about 1 900 lines): getting started, building firmware (every `KISEKI_*` variable and feature), flashing and troubleshooting, `kiseki-cli` against a device, printer configuration, running a print on the simulator, supported G-code (from `parse_line`/`execute`), safety and limits. Every page states its hardware status at the top.
* `docs/build-html.sh` + `docs/tools/` (Node 22; markdown-it, highlight.js, Mermaid, three OFL fonts from @fontsource, all pinned with a lockfile): static site in `docs/_site/` (ignored via `docs/.gitignore`), offline from `file://`, light/dark, sidebar, page contents, pager, anchors, print stylesheet, phone layout, Mermaid themed from the page colours with host/device/wire and execution-context colours and click-to-enlarge.
* `AGENTS.md`: three docs-index rows and one line for the HTML build.

Verified by running (simulator or build only, nothing touched hardware): `kiseki-cli` identify, clock, halt, clear-fault, host-timeout, driver info/setup/status, motor enable/disable, stream and move (against `kiseki-sim --pty`), call, devices, devices --sim-bus, home-sim, board check, `--config ... config`, `--sim machine` (status, home, move, endstops, temps/heat/wait, probe, eddy-probe-calibrate, zjog, z-tilt, mesh calibrate), `--sim gcode` (square, heat, CoreXY example), `--sim print` incl. Ctrl-C cancel and `--telemetry` with `kiseki-monitor` (live and `--replay`), `--sim-bench bench stream`; every firmware image build in the check block plus bench-stream, the wrong-profile error, option builds (`KISEKI_STATUS_PIN`, `KISEKI_BOOTLOADER=sd-card@0x2000`, `KISEKI_SPARE_PINS`, `KISEKI_WATCHDOG=on`, `KISEKI_TICK_IN_RAM=off`, `KISEKI_HEAT_WITHOUT_WATCHDOG=1`, `KISEKI_DEVICE_ID`, `KISEKI_EDDY_PROBE`), `check-tick-code.sh`, objcopy, fw-support tests, the thumbv6m device-crate build, selected host tests and the fw-core Miri line. Not run: anything needing hardware (flashing, probe-rs, real serial or CAN), the full `cargo test --workspace`, clippy, fmt, the fw-support Miri line, the web build.

## Existing docs that contradict the code (not fixed, by instruction)

1. `fw/README.md` "Status": segment queue depth 32 per motor; code `motion::QUEUE_DEPTH` = 64.
2. `fw/README.md` "Status" and "Flash with Katapult": nothing has run on hardware / every Katapult command untested; hardware-test-queue entries 148-167 and bean ksk-sta8 record SKR Mini runs including a Katapult flash.
3. `fw/README.md` "Talk to the board": identify example shows `protocol_version: 11`, board hash `4ff523eacb76c37f` and 9 capability fields; code: version 12, board hash `2ae4bbb6a61d56e8` (device build hash `b969263cc63160f6` for USB), 13 fields.
4. `fw/README.md` "Layout": omits `logger.rs`, `ramtext.rs`, `sites.rs`, `socket_bus.rs`; "87 tests" (158 now); calls the fault handlers "the crate's only `unsafe`" (also logger, ramtext, chip priority setup). `docs/thermal.md` safety table repeats the "only unsafe" claim.
5. `README.md`: lookahead, heaters, extruders "not started"; lists `kiseki-cli stream` as a first command, which fails on the in-process simulator (driver not configured; each invocation starts a fresh device).
6. `docs/overview.md`: lookahead planner design only; implemented.
7. `docs/motion.md` "Merging": merge tolerance default 0 on USB; `kiseki_config::MERGE_TOLERANCE_OTHER` = 0.1 (the doc comment of `QueueOptions::merge_tolerance` also says 0).
8. `docs/host-architecture.md` "connect": reported hash must equal `Board::hash()`; the code compares with `Device::build_hash()` (board hash + link name).
9. `docs/triggered-stops.md` status: STM32 firmware side not implemented; the firmware reads inputs and runs fw-core's trigger code (untested on hardware, blt-omot in progress).
10. `docs/development.md`: "Bootloader and flashing ... not implemented" (endpoint and 1200-baud rule exist); "Board files in boards/: two" (seven).
11. `docs/protocol.md` "Faults": `FaultSource` and fault code lists lack the thermal, probe and lock-out additions.

## Handoff

Nothing left unfinished in the two sets. Possible follow-ups: `docs/user/03-flashing.md` has no command run on hardware (form from `fw/README.md`); the web UI build line in `docs/user/06` was not run; the HTML site was checked in headless Chromium only (light, dark, 400 px width), not in Firefox and not printed to paper/PDF; sequence diagrams do not colour their participants by host/device.
