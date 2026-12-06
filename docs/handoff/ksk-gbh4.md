# Handoff: ksk-gbh4, firmware retraction (G10/G11)

Branch `fw-retract`, workspace `../kiseki-ws-fw-retract`, on `main` at
2de70c27. Inherited from the cancelled agent: nothing (an empty working
copy on `main`).

## What is built

Host only (kiseki-config, kiseki-gcode). No wire, evaluator or firmware
change.

- **Config** (`crates/kiseki-config/src/parse.rs` `retraction()`, `lib.rs`
  `RetractionConfig`, `RawRetraction`, the speed check where `ExtruderConfig`
  is assembled): a `retraction { ... }` block inside `extruder`, giving
  `ExtruderConfig::retraction: Option<RetractionConfig>`.
- **G-code** (`crates/kiseki-gcode/src/lib.rs`): `Command::Retract` and
  `Command::Unretract` from bare `G10` and `G11`. `G10`/`G11` were also
  added to `kiseki_config::macros::BUILTIN_COMMANDS`, the list the parser
  uses for known commands. `Interpreter` gains `retracted: bool`,
  `hop: f64`, `logical(q, i)` (the logical position without the G92
  offset, the applied G-code offset and the hop) and
  `clear_retraction()`.
  - `retract()`: one extrude-only `queue_move` of `-length` at `speed`,
    then, with a hop, a Z-only `queue_move` of `+z-hop` at the Z axis
    `max-velocity`.
  - `unretract()`: Z down by the hop first, then `+length +
    unretract-extra-length` at `unretract-speed`.
  - Both use the ordinary `Machine::queue_move` path, so the
    cold-extrusion guard, the extrude-only limits, lookahead and the
    pressure-advance rule apply unchanged. M220/M221 do not scale them.
- **Hop as an offset**: absolute G1 Z adds `hop`. Relative Z follows the
  queued pose, which already includes it. M114, `printer.position.z` and
  G92 Z subtract it.
- **Job** (`job.rs`): layer detection subtracts the hop. The job end
  clears the state before the interpreter goes back to the daemon console.
  The console-refusal text names G10/G11.

## Deviations from the brief

None in scope. `docs/dev/09-host.md` had no G-code command list, so I
added one sentence saying that the retraction state is modal state kept
in the `Interpreter`.

## Choices for the user

1. **Syntax**: a nested block, `extruder { retraction { length 0.8; speed 35;
   unretract-speed 30; unretract-extra-length 0; z-hop 0.4; } }`, rather
   than flat `retract-*` children.
2. **Required and defaults**: `length` and `speed` are required. The
   defaults are `unretract-speed` = `speed`, `unretract-extra-length` 0
   and `z-hop` 0 (no hop).
3. **Ranges**: `length` above 0 up to 50 mm. Both speeds above 0 and at
   most `max-extrude-only-velocity`; going over it is a config error
   naming both values. `unretract-extra-length` 0 to 10 mm, `z-hop` 0 to
   10 mm. The three limits are constants marked PROPOSED
   (`RETRACT_LENGTH_MAX`, `RETRACT_EXTRA_MAX`, `Z_HOP_MAX`).
4. **Hop speed**: the Z axis `max-velocity`. There is no `z-hop-speed`
   setting.
5. **Unconfigured**: `G10`/`G11` are refused (`MachineError::Refused`, the
   job stops) with "firmware retraction is not configured: add
   `retraction { length <mm>; speed <mm/s>; }` to `extruder` ..., or turn
   firmware retraction off in the slicer". With no extruder at all the
   message is "no extruder in the printer config". The check runs before
   the idempotence check, so even a no-op G11 is refused.
6. **G10/G11 with any parameter** (`G10 P1 L2`, `G10 S1`, `G11 S1`): a parse
   error under every unknown-command policy, so they never retract.
7. **G1 Z while hopped**: the hop stays until G11. An absolute `G1 Z2` goes
   to 2 + hop; a relative Z adds to the hopped height. G11 then lowers by
   the hop, and the logical Z (M114) never shows it.
8. **A hop with Z unhomed**: G10 is refused (`NotHomed Z`) before anything
   is queued.
9. **A hop above the Z limit**: the retract stays queued, the hop is
   refused (an error, the job stops), and the state is "retracted, no
   hop".
10. **Refusals**: a refused retract (cold) leaves the state unretracted. A
    refused unretract leaves it retracted; if the hop was already lowered,
    it is gone.
11. **Where the state is cleared**:
    - `G92 E` keeps it (slicers reset E while retracted).
    - `G28` with Z, `Z_TILT_ADJUST`, `BED_MESH_CALIBRATE` and
      `FORCE_MOVE Z` forget the hop only; G11 then only unretracts.
    - `M18`/`M84` and `M999` forget both.
    - Every job starts with a fresh interpreter (unretracted), and its end
      (done, cancelled or failed) forgets both. The filament and Z stay
      where the job left them.
    - A daemon reconnect or config reload makes a new interpreter, which
      also forgets both.
12. **Shipped config**: `configs/printers/ender3-skr-mini-test-fixture.kdl`
    now has a real `retraction { length 5; speed 35; }` block (bowden
    values, no hop) with the optional settings commented. It only acts
    when a file sends G10/G11.
13. **No M207/M208**: the values are fixed by the config (deferred as
    ksk-3mjx).

## Tests

- `kiseki-config` `tests/config.rs` `firmware_retraction`: no block, the
  defaults, every field, and 15 bad cases: missing length or speed, 0,
  above 50, negative, speed 0, both speeds over the extrude-only limit,
  negative extra, hop above 10, an unknown child, a duplicate, a string
  value, an argument on the block, and a misspelt block name.
- `kiseki-gcode` unit test `parses_firmware_retraction`: G10, G11, G011, a
  line number and checksum, and five parameter forms rejected.
- `kiseki-gcode` `tests/retraction.rs` (simulator, virtual time):
  - `absolute_e_with_hop_and_idempotence`: E and Z after G10, G10, G11,
    G11; the simulated E motor steps and the toolhead Z agree; M114
    unchanged; absolute E continues correctly; the extra length is
    applied.
  - `relative_e_without_hop`: M83, and G10/G11 under G91.
  - `z_moves_and_g92_while_hopped`: absolute and relative Z while hopped,
    G92 Z/E while hopped, G11 afterwards.
  - `hop_with_the_gcode_offset`: SET_GCODE_OFFSET Z plus the hop.
  - `homing_and_release_clear_the_state`: G28 Z forgets the hop, G28 X
    keeps it, M84 forgets both.
  - `hop_is_limit_checked_and_needs_z_homed`.
  - `cold_retract_is_refused`: the real thermal guard, nothing moves.
  - `unconfigured_retraction_is_refused`.
  - `shipped_fixture_config_has_retraction`.
  - `job_with_g10_g11_matches_explicit_retractions`: a two-layer job with
    the hop and a layer change while hopped ends with the same filament
    (4.5 mm) as its twin with explicit G1 E retractions, reports 2
    layers, and its end clears the state.

## Check results (this branch)

- `cargo test-quick`: 1800 run, 1799 passed, 1 failed:
  `kiseki-host::triggered_links pty_to_pty_clean_trigger`. That crate does
  not depend on kiseki-config or kiseki-gcode, and the test passed when
  re-run alone. It looks like a pty timing flake under the parallel load;
  not investigated further.
- `cargo test --workspace --doc`: all ok.
- `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`:
  clean.
- `cargo build-fw ... --print` resolve lines: boards, configs and flash
  plans all OK.
- Slow tests of the touched areas (`--profile gate`):
  `mutated_configs_never_panic`, `trident_home_z_tilt_mesh_and_a_heated_print`,
  `range_wait_deadline_runs_through_pause_and_expires_while_paused`, and
  every `kiseki-gcode::safety` test: 13 of 13 passed.
- Not run (per the brief): Miri, `cargo test-gate`, the firmware and web
  blocks (nothing they build changed).

## Untested

- Nothing on hardware: hwtest 276 (`ksk-cd27`) covers G10/G11 with a hop
  on the Ender 3 and a slicer print with firmware retraction.
- The hop combined with a bed mesh has no test of its own; the hop is an
  ordinary Z target, and the mesh applies to it as to any move.
- G10/G11 from the daemon console outside a job go through the same
  interpreter, but no daemon-level test was added for them.

## What remains

- ksk-3mjx: M207/M208 (run-time values), deferred.
- ksk-2qzx: the Z-limit-while-hopped error text is misleading at the lower
  Z limit and with a G92 or G-code offset (the refusal is right), from the
  delta review.
- hwtest 276.

## Commits

See `jj log -r 'main..fw-retract'`: one code commit and one docs/beans
commit.

## Fix round (review findings 1 to 7)

Squashed into the two commits (code and tests into `xqqwzlno`, docs, bean
and this note into `tuyrosku`); no rebase (still on `main` 2de70c27).

1. **Major, dropped G10 still counted: fixed.** Reproduced first: the
   reviewer's experiment, adapted, failed (M114 Z 0.5991 after the stop,
   G11 lowered Z from 1.0 to 0.6). The general form: the interpreter's
   retraction state describes what it *queued*, and any drop of queued
   motion (fault, abort during a dwell, `stop_motion`, cold-extrusion stop)
   can make it run ahead of what ran, and the error may go to another
   caller (a front end's own `wait_idle`, `Interpreter::run`'s
   wait after an error). Fix: `Machine::motion_drops()` (new, in
   kiseki-machine: the queue's existing `fault_gen`, bumped by every fault,
   even with nothing queued, and every clean queue stop, including an
   abort that only cuts short a dwell with nothing queued behind it) and
   `Interpreter::execute` compares it before and after every command
   (`forget_dropped_retraction`; field `Interpreter::motion_drops`). When
   it moved, retraction and hop are forgotten. This covers a drop between
   the retract and the hop, during a G11, and before the next command
   whoever got the error. Pause drains (drops nothing); cancel and fail
   end the job, which already clears. Cost: a drop after a G10 that did
   run also forgets it, so does an abort of a bare dwell or a fault with
   an empty queue after a G10 that ran (one missed unretraction, safe side).
   Regression tests: `retraction.rs`
   `dropped_g10_is_forgotten_reported_to_the_interpreter`,
   `dropped_g10_is_forgotten_reported_elsewhere` (both fail without the
   fix), `dropped_g11_never_lowers_later` (the safe direction, coverage);
   daemon level: `kiseki-printer` `control.rs`
   `abort_of_a_dwell_forgets_a_dropped_g10` (`machine.abort` ending a
   batch's `G4 S600` with a `G10` behind it; fails without the fix: "G11
   lowered Z from 5 to 4.6").
2. **Minor, `warn`/`ignore=` no longer skip G10/G11: kept, documented.**
   `docs/config.md` (G-code behaviour and Firmware retraction) and the
   user guide pages 5 and 7 (a "Behaviour change" paragraph; the `ignore=`
   row says `ignore=G10` has no effect). The error already named both ways
   out; it now also says "`--unknown` and `ignore=` do not skip G10/G11".
   Test: `unconfigured_retraction_stops_a_job_under_every_policy` (`warn`
   and `ignore=G10,G11`, the job fails at line 3 with both options).
3. **Minor, Z limit error while hopped: fixed.** The refusal stays; it is
   now `MachineError::Refused` naming the G-code Z, the hop and the machine
   Z: "Z 5.8 plus the 0.4 mm z-hop of G10 is machine Z 6.200, outside the
   axis limits 0..6 (the hop stays until G11)" (relative or offset-only
   moves: "the move ends at machine Z ... with the 0.4 mm z-hop of G10").
   Only when hopped; other limit errors are unchanged. Test:
   `z_limit_while_hopped_names_the_hop` (absolute and relative, nothing
   queued, state kept, the same Z fine after G11).
4. **Minor, PROPOSED: fixed in the docs.** `docs/config.md` "Firmware
   retraction" marks the syntax, ranges, defaults, hop speed and the
   unconfigured refusal PROPOSED; page 5 says the limits and defaults are
   proposed.
5. **Note, console and job do not share the state: documented** in
   `docs/config.md` (and the tip: `G11` on the console before a job). No
   code change.
6. **Note, hop forgotten on refusals that never moved Z: no change** (fail
   safe, as the reviewer says); the comments at `Command::Home` and
   `Command::ForceMove` now say so instead of "Z gets a new frame".
7. **Note, mesh fade: no change** (matches the docs).

Docs: `docs/config.md`, `docs/dev/09-host.md` (the drop check),
`docs/user/05-printer-configuration.md`, `docs/user/07-supported-gcode.md`;
bean summary updated.

Choice for the user (new): forgetting the state on every drop, including
a drop that came after a G10 that ran, trades a possible missed
unretraction for never lowering Z wrongly. Also the Z-limit-while-hopped
error is now `Refused` instead of `OutOfLimits` (same refusal semantics,
different variant and text).

Note while testing: after a clean queue stop the queued pose is read back
from the motors (within half a microstep: Z 0.99913 for 1.0 on the Ender
fixture), so M114 right after a stop differs from the commanded Z by up to
a microstep. Pre-existing and by design (`set_idle` comment); the tests
use a 0.0025 mm tolerance there.

Checks (once each, on the final state before squashing the note):
- `cargo test-quick`: 1806 run, 1806 passed, 26 skipped (run twice: the
  first run's summary line was lost to a wrong grep, the run itself was
  green; `pty_to_pty_clean_trigger` passed).
- `cargo test --workspace --doc`: all ok.
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean.
- Slow tests, config and G-code areas (`--profile gate`, the `kiseki-gcode`
  `safety`, `job` and `mesh` binaries whole, and `mutated_configs_never_panic`):
  40 run, 40 passed.
- Not run: Miri, `cargo test-gate`, firmware and web blocks (nothing they
  build changed).

## Rebase over arcs

The chain was rebased onto `main` cf92b658 (G2/G3 arcs, ksk-arnf), and the
arcs were made hop-aware. Code and tests are squashed into the code
commit; docs, the bean and this note into the docs commit. No new commits,
and no conflicted commit remains.

**Conflicts, resolved keeping both sides:**
- `crates/kiseki-gcode/src/lib.rs`: arcs moved G1's move-building into
  `Interpreter::linear`. G1 now calls `linear` (main's side). The hop and
  the `name_the_hop` mapping moved into `linear`. `name_the_hop`,
  `retraction`, `retract` and `unretract` sit after `arc_step`.
- `docs/dev/12-status.md`: both rows.
- `docs/user/07-supported-gcode.md`: the G10/G11 row is in the table. The
  "not supported" sentence is now just "No inches, no plane selection ..."
  (it lists neither arcs nor retraction). The retraction prose became a
  "### Firmware retraction" subsection after "### Arcs". The harmless-list
  sentence names neither arcs nor retraction. The OrcaSlicer paragraph
  covers both.

**Arc code** (`crates/kiseki-gcode/src/lib.rs`):
- `linear` (2090): absolute Z adds `self.hop` (2115). This is the only
  place the hop is added, for G1 and for every chord. Its queue refusal
  goes through `name_the_hop(err, xyz[2], absolute)` (2147).
  `name_the_hop` (2335) now takes `absolute`, because chords are always
  absolute.
- `arc_begin` (2166):
  - It makes the motion-drop check first (2178).
  - The start is `self.logical(&q, i)` (2194), without the hop. Before,
    the start was taken from the queued pose, hop included, which
    double-hopped a helix once `linear` added the hop.
  - The per-chord limit check includes the hop on Z (2240-2241).
  - While hopped with a Z word, the end Z is checked first (2216). The
    refusal then names the commanded Z and the hop rather than an
    intermediate chord.
- `arc_step` (2306): the drop check runs before and after each chord
  (2313, 2315).
- With no hop active, `main`'s arcs are unchanged: the hop terms add or
  subtract 0.0, and the extra end check runs only while hopped. The arc
  tests pass unchanged.

**Drop check and arcs in a job.** In a job a drop normally fails the job:
the next chord or wait gets the error, and the job's end forgets the
state. A stop is reported only once, though. If another caller takes the
error (a front end's own wait), the runner would go on stepping chords
computed with a stale hop. So `arc_begin` and `arc_step` make the drop
check themselves, as `execute` does. Two crate-internal tests drive them
as the runner does, with the drop taken by a direct `wait_idle`. Both
fail without the new checks.

**Tests added:**
- `crates/kiseki-gcode/tests/retraction.rs`:
  - `arcs_while_hopped_from_the_console`: G2 and G3, each without Z, with
    absolute Z and with relative Z. The simulated toolhead Z is sampled
    mid-arc (over 20 samples away from both ends per arc) against the
    hopped helix, and checked at the end. M114 shows the logical Z. G11
    lowers by exactly 0.4.
  - `arcs_in_a_job_while_hopped_match_explicit_retractions`: travel arcs
    while hopped (no Z, absolute, relative, descending) and an extruding
    arc between G10/G11. On every status callback during an arc the
    queued Z is on the hopped helix. Filament (6.5 mm) and final Z (1.5)
    equal the twin with explicit G1 E retractions.
  - `hopped_arc_over_the_z_limit_is_refused_before_anything_is_queued`:
    absolute and relative. Pose, move count, F, E and state are
    unchanged, and the error names the hop. Without Z, and after G11, the
    same arc runs.
  - `abort_during_an_arc_after_g10_then_g11_does_nothing`: an abort 3 s
    into a 12 s hopped helix faults the machine. After a direct
    `recover`, G11 moves nothing.
- `crates/kiseki-gcode/src/arc_hop_tests.rs`:
  `a_drop_before_a_runner_arc_forgets_the_hop` and
  `a_drop_between_runner_chords_forgets_the_hop`.
- Reproduced first: with the old start formula and the old limit check
  (the hop only in `linear`), the console and job tests fail on a
  double-hopped helix. One sample: Z 2.2575 at a point where 2.1601 was
  wanted. The limit test fails with a refusal at an intermediate chord
  (machine Z 6.008), after chords were already queued.

**Docs:**
- `docs/config.md` "Firmware retraction": arcs while hopped, and the
  arcs' own drop check.
- `docs/dev/09-host.md`: the hop is added in one place, and the arc calls
  make the drop check.
- User guide page 7: arcs while hopped.

**hwtest number:** `main` has no hwtest 276, so it was not renumbered. Two
in-flight branches also use 276: `trident-bugs` (ksk-stgy) and
`clock-minrtt` (ksk-5bzs). Whichever lands second renumbers.

**Checks** (once each, on the final content):
- `cargo test-quick`: 1828 run, 1828 passed, 26 skipped.
- `cargo test --workspace --doc`: ok.
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean, after one `cargo fmt` of the new test file.
- Slow tests and the touched binaries, `--profile gate -p kiseki-gcode
  --features sim`, the `safety`, `job`, `mesh`, `arcs` and `retraction`
  binaries whole: 65 run, 65 passed.
- `cargo build-fw ... --print` resolve lines (boards, configs, flash
  plans): all OK.
- Not run, per the brief: Miri, `cargo test-gate`, the firmware and web
  blocks.
