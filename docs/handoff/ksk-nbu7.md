# ksk-nbu7 handoff

## Fix round

- 1 (refused force-move unhomed axes): `homing.rs` `force_move` plans first and unhomes immediately before `execute`; a refusal that never started leaves the axes homed, a fault or abort mid-move still unhomes. Test: `force_move_any_distance_unhomes_the_moved_axes` (1e300 refused, X stays homed, no steps).
- 2 (G92 offsets): the interpreter resets the offset of every moved axis that is unhomed after the call, on success and failure alike (a never-started refusal keeps both). Test: `force_move_moves_unhomed_and_unhomes` (refused FORCE_MOVE keeps the offset; after a real one the offset is gone). The mid-move abort path is covered by construction (it uses the machine's homed flags), not by a separate abort test.
- 3 (`calibrate { max-descent }`): specific "was removed ... delete this line" error. Test: `calibrate_max_descent_has_a_specific_removal_error`.
- 4 (web clicks carry no session id): accepted, matches the user decision; nothing changed.
- 5: documented in `docs/user/07-supported-gcode.md` (allowed in a print file, refused as a console line during a print). No separate daemon test added; the generic allow-list test covers it.
- 6: 25 mm/s (PROPOSED) stated in hardware tests 95, 239 and 243.

Checks: `cargo test-quick` 1438 passed, 19 skipped; doc-tests clean; clippy clean; fmt clean. No new PROPOSED choices.
