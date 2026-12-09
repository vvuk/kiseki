# Handoff: faster iteration (design round)

Proposal: `docs/iteration-speed-proposal.md` (accepted 2026-12-09: every
recommendation taken, slices 1 to 4 built as one slice). Lific K-585 (the
build), K-586 (firmware warm rebuild, deferred draft). Docs only. Every prototype (merged test binary,
sccache, debug-info variants, jobserver FIFO, seeded workspace) was
measured locally and discarded; nothing configured.

## Headline measurements (2026-12-09, 16 CPUs, other agents running)

- Cold test-quick build: 118 s / 1060 CPU-s / 23 GB with full debug;
  75 s / 835 CPU-s / 11 GB with `line-tables-only`.
- Debug sections are 15.7 of the 17.95 GB of test executables (87 %);
  there are 145 integration-test binaries (machine 48, printer 30, gcode 19).
- An edit to kiseki-machine, then the workspace test build: 42 to 48 s
  with full debug, 7 to 9 s with line tables, at the same CPU (about
  30 CPU-s). The cost is rewriting about 18 GB of executables, not
  linking.
- One test binary for kiseki-machine (prototype): 220 to 90 CPU-s
  compile, 2.32 GB to 71 MB. Editing one test file costs about 3 s more.
  The run takes the same time.
- sccache 0.13: 0 of 157 hits from another target directory; 157 of 157
  on the same path, but only about 4 % wall (217 test and bin compiles
  are not cacheable). `CARGO_INCREMENTAL=0` makes an edit about 7 times
  dearer (11.3 s against 1.5 s).
- Other check-host steps: about 12 s warm in total. The test run: about
  155 s (machine 46, printer 37, gcode 24, rest 48).
- check-fw.sh normal set: 2 m 30 s cold, 69 s warm with nothing changed.

## Decisions needed from the user (verbatim from the proposal)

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

## Slice plan

All four in one branch, K-585.

| slice | what | size |
|---|---|---|
| 1 | `debug = "line-tables-only"` in dev/test; iterate with `cargo test-quick -E 'package(x)'`, not `-p` | S, about 30 lines |
| 2 | one test binary each for machine, gcode, printer; nextest filters and slow table rewritten; equal `nextest list` counts per profile | M, mechanical moves plus about 150 lines; lands alone |
| 3 | everyday check scripts under `nice -n 10`, the gate not | S |
| 4 | opt-in `check-host.sh affected` via nextest `rdeps()` | S to M |

## Side findings for the coordinator

- By the existing 10 s rule, two everyday tests belong on the slow list:
  `kiseki-cli::client_bin commands_batch_skip_dwell_console_and_exit_codes`
  (30 s) and `kiseki-fwbuild::testcfg every_test_config_is_its_same_as_command`
  (11.6 s).
- The main checkout's `target/` is 126 GB.
- The realtime test group (63 tests, one at a time) takes 50 s on its
  own.

## Checks

Docs only: no check scripts run, and no code changed. Every
build and test run above was a measurement: cold and incremental builds
in this workspace's `target/` subdirectories, and nextest runs of
kiseki-machine, gcode, printer, the rest of the workspace and the
realtime group, all passing. `scripts/check-fw.sh` normal set: all
passed, 2 m 30 s cold, 69 s warm. The measurement target directories
were deleted afterwards.
