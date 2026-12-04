---
# ksk-s4w3
title: 'Binaries slice 6: remove the standalone kiseki-cli --config path'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-04T01:16:35Z
parent: ksk-jlr9
blocked_by:
    - ksk-mtl4
    - ksk-ljpg
---

docs/binaries-proposal.md slice 6. GATED: only after the daemon hwtests (epic ksk-esyi, hwtests 196 to 201) pass on hardware (user decision 2026-12-03), unless keeping it becomes harder than removing it.


**Gate narrowed (user decision 2026-12-03):** hwtests 196 to 201 are all completed (session 2026-12-03); the user asked to start this slice without waiting for the rest of epic ksk-esyi. Hwtests 224 and 228 are written against the standalone `machine` session and are rewritten for the daemon in this slice.

## Progress (code and docs part, workspace rm-standalone)

- [x] `machine_cmd.rs` deleted with its dispatch, the `socketcan` feature and the dependencies only it used; `kiseki-cli --config ...` refused (exit 64) with a hint to the `kiseki-printer` one-shots and the daemon + `kiseki-cli console` (test `client_bin` `the_removed_standalone_path_is_refused_with_a_hint`).
- [x] Capability table in `docs/binaries-proposal.md` section 24; four gaps with no replacement listed there for the user (eddy poll timing, status/temps diagnostics, thermal warnings never surfaced by the daemon, simulated CAN bus total).
- [x] Tests: `eddy_session.rs` removed (covered by `kiseki-printer/tests/eddy.rs` `xy_motion_is_refused_during_a_session`); `interactive_liveness.rs` removed, replaced by `kiseki-printer/tests/idle_liveness.rs`; `ownership.rs` standalone cases moved onto `kiseki-printer exec` one-shots (`a_running_oneshot_owns_its_printer_until_it_ends` replaces the interactive-session test; the reset-identity case is covered by the daemon's re-enumeration test).
- [x] Messages and comments naming the standalone commands point at current ones (machine-layer eddy messages, config calibration messages, flash ownership refusal, fwbuild help, printer/monitor/link comments, example configs and G-code headers).
- [x] Live docs updated (AGENTS.md, README.md, config, protocol, eddy-probe, monitor, hardware-test-queue common setup, host-architecture, development, dev chapters 02/09/10, fw/README, bench agent files); decisions rows (DECIDED slice 6 start, PROPOSED refusal).
- [ ] Open hwtest procedures rewritten to `kiseki-printer`/`kiseki-cli` (other workspace).
- [ ] Review.

## Gap round (2026-12-03, simulator only)

- [x] A: `kiseki-printer` feature `socketcan`; user guide pages 1 and 5; hwtest beans 050 (ksk-9xbc), 032 (ksk-w2qu), the EBB36 CAN epic (ksk-r7oy).
- [x] B: `eddy.status` `polls`/`polls_error` (`EddyPolls`), poll line and far advice in `output` (shown by `kiseki-cli eddy status`); web types and fixture; hwtests 195 (ksk-09w7) and 093 (ksk-qu1c) point at it; test `status_reports_poll_timing_and_far_advice`.
- [x] Fix round (2026-12-03): the `socketcan` feature removed from every crate; SocketCAN always built on Linux (PROPOSED row); vcan tests `#[ignore]`d; review findings 1-9 (docs, beans, `kiseki-cli --help`, test `shutdown_host_lost`).
- [x] C: thermal warnings drained by the publisher into `warn` events `thermal: ...` (once per change, log too); test `thermal_warnings_become_warn_events_once_per_change`; hwtest 180 (ksk-o6np) note.
- [x] B and C PROPOSED in `docs/decisions.md`; section 24 gap-round table; `docs/user/09-daemon.md`, API tables; `docs/dev/12-status.md` slice 6 row.
- [x] Beans for the rest: ksk-dtbw (status/temps diagnostics), ksk-v9hw (sim CAN bus total), ksk-km1o (mesh readout), ksk-pylt (heater hold summary), ksk-gnj9 (microsteps).


## Summary of Changes

Landed 2026-12-03. The standalone `kiseki-cli --config FILE config|machine|gcode|print` path is deleted (`machine_cmd.rs`, 1626 lines, and its tests); `kiseki-cli --config` is refused with exit 64 and a hint. Its tests moved to `kiseki-printer` (eddy X/Y refusal, idle keep-alive, ownership by one-shots, no HostLost after a clean stop). Restored in the daemon: eddy poll timing and the far advice in `eddy status`, thermal warnings as `warn` events. SocketCAN is always built on Linux (the `socketcan` cargo feature is gone; vcan tests are ignored tests). 72 open hwtest procedures rewritten for `kiseki-printer`, `kiseki-cli` and `kiseki-device` (not run since); hwtest 068 scrapped as superseded by 251. Live docs, `AGENTS.md` and agent definitions updated; capability table in `docs/binaries-proposal.md` section 24. Not built, filed as beans: ksk-dtbw, ksk-v9hw, ksk-km1o, ksk-pylt, ksk-gnj9. One review, one fix round (the fix round, including the SocketCAN gating change, was not reviewed again); landing gate passed except the known EBB36 eddy image size failure (ksk-k1u0). Nothing of this slice has run on hardware.
