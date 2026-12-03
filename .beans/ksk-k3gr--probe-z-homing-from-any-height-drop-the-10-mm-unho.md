---
# ksk-k3gr
title: 'Probe Z homing from any height: drop the 10 mm unhomed approach bound'
status: in-progress
type: feature
priority: high
created_at: 2026-12-03T04:43:46Z
updated_at: 2026-12-02T12:00:00Z
---

User decision 2026-12-02 (hardware session ksk-5ocr): 'the 10mm limit is not good, we need to remove that. The toolhead will routinely be higher than that -- at the end of a print it'll be at whatever height the print ended at. We need to be able to reliably home from 200+mm.'

Today (ksk-qp36, docs/eddy-probe.md 'Approach bounds', PROPOSED): with Z unhomed the probe approach stops after home-max-approach (default 10 mm) and faults 'did not see the bed within the unhomed approach bound'. The bench config now sets home-max-approach 250 as a stopgap.

- [x] Default bound with Z unhomed = the Z axis travel (position-max minus position-min, plus a margin), not 10 mm; decide whether home-max-approach stays as an optional tighter setting or goes
- [x] The far part of the approach: 1 mm stop-and-go steps over 200 mm is slow and noisy (the user also asked why Z homing moves in steps). Design a continuous approach while the probe reads above its range, with the trigger armed, and the checked steps only once the reading is in range; say what protection remains against a probe that never sees the bed (none by distance; the in-range progress and plausibility checks stay) and record that as the accepted trade-off
- [x] After a fault or a refusal mid-approach, homing again must just work from where Z stopped (no 'raise Z first' rule)
- [x] docs/eddy-probe.md 'Approach bounds', decisions rows (the 10 mm bound was PROPOSED; this is DECIDED by the user), hardware tests 194, 216 rewritten
- [ ] Hardware test: home from 200 mm on the Ender 3 (queued as hardware test 248, not run; 249 and 250 also open)

Not while the ksk-94fx fix round is open (same file, crates/kiseki-machine/src/eddy_probe.rs).

## Summary of Changes

- Unhomed probe approach bound = Z travel + 2 x retract; `home-max-approach` now optional (unset by default). `SIM_MAX_APPROACH` widening removed.
- Far part of the approach: one continuous triggered move at homing speed, trigger at the range entry height (1 mm below the calibration top), then today's checked steps (PROPOSED: entry height, not trigger height, keeps the in-range checks).
- Rehoming after a fault needs no raise; homed floor kept; far move used in the homed case too.
- Probe Z homing in place (user decisions 2026-12-02): `xy-position` optional; without it no X/Y move, X/Y homed and coil inside the X/Y limits required; `calibration-xy` required then; hardware-test configs home in place.
- Tests: 200 mm homing on one device and on the Eddy USB (42.3 s / 42.5 s simulated), trigger never comes, coil lifted during far move, probe device lost mid move, far then in range, start in range, in-place homing; shaping digests re-recorded.
- Docs: eddy-probe.md (far move, accepted trade-off, coil position), config.md, user guide, dev guide, host-architecture, decisions (DECIDED + PROPOSED rows), hardware tests 194/216/97 rewritten, 248-250 added, AGENTS.md status.
- Also folded in: ksk-94fx delta review nits (separate commit).
- Fix round (review ksk-k3gr): the wrong-Z-direction-from-a-far-start clause moved out of the user's DECIDED row into its own PROPOSED row (question to the user); in-place homing at the X/Y home corner documented (plain `home`/G28 refuses Z there; the refusal names a `G1` move; test `home_z_in_place_at_the_home_corner_refuses_until_moved`; automatic move: ksk-omuz); a far move's at-rest `StopUnconfirmed` goes on to the stationary reading and the steps (`far_move_entered`); host-stall distances written down; a frozen-reading case from a far start; bench config's `home-max-approach 250` dropped. Hardware tests 248 to 250 still open, so this bean stays in progress.

## Added 2026-12-02 (user, at the printer)

'Homing Z should never move X Y, we don't need the probe to be directly over the toolhead point.' Eddy-probe Z homing homes in place: xy-position optional for it (coordinator's reading, to confirm with the user: a config that writes xy-position still moves there). Sent to the implementer as an addition to this bean.

- [ ] Probe Z homing in place (no X/Y move without xy-position; X/Y need not be homed)

Correction (user, same day): xy-position is optional; without it Z homes where the toolhead is, provided the coil (toolhead plus offset) is within the X/Y limits; outside them it is an error, nothing is moved into bounds (that comes later: ksk-omuz). X and Y must be homed for the check.

Open nit from the delta review (review2, nit 1): a far move that reaches the range exactly at the end of the bound faults with 'did not see the bed' (misleading, safe).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 194 (ksk-r41k, todo)
- hwtest 216 (ksk-j85s, completed)
- hwtest 248 (ksk-bpbl, todo)
- hwtest 249 (ksk-iu3z, todo)
- hwtest 250 (ksk-stxl, todo)
