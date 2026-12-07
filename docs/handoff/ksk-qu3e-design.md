# Handoff: ksk-qu3e design (eddy travel guard)

Proposal: `docs/eddy-travel-guard-proposal.md` (PROPOSED, 2026-12-06).
Workspace `../kiseki-ws-eddy-travel-guard`, bookmark `eddy-travel-guard`.
Commit: see the bookmark (`jj log -r eddy-travel-guard`).

## Findings in one paragraph

No firmware, wire or evaluator change: `trigger::run` and fw-core's
`EddyProbe` arming do not care which motors are in the group, so X/Y on the
Manta with the coil on the EBB36 (or the Ender's Eddy USB) is the same
relayed case as eddy Z homing. Host-only work: a vector `plan_triggered`
with exact targets. The threshold does not bound the travel speed (0.02 mm
of height lost at 200 mm/s on a 1 % slope); the coil offset does
(`slope x |offset|`; Ender: slopes up to 1.6 % covered at the default g
0.75), and the immediate stop at 200 mm/s may lose steps (estimate), hence
the keep-homed speed (decision 1).

## Decisions needed from the user (verbatim)

1. **After a guard stop at speed (no decelerating stop exists).**
   (a) full `probing speed`; X/Y stay homed only when the stop speed is at
   most a keep-homed speed (50 mm/s until hwtest 2 measures it), else X/Y
   are unhomed; (b) cap guarded travel at that speed so a stop always keeps
   X/Y; (c) always keep X/Y homed; (d) a decelerating stop in firmware (wire
   change, `SCHEMA_HASH`, later bean). **Recommend (a):** no cost when
   nothing stops, and a stop means hand levelling anyway. *Does not block:*
   built as a constant, changed cheaply.
2. **Name and place of the setting.** (a) `probing { guard-height }`;
   (b) `eddy-probe { travel-clearance }`; (c) `probing { min-clearance }`.
   **Recommend (a):** a calibrated height beside `scan-height`, the other
   eddy probing height. *Does not block slice 1* (no knob); blocks slice 2.
3. **Default guard height.** (a) `min(1.0, (scan-height - D) / 2)` per
   procedure; (b) a fixed 1.0 mm, refusing configs where it does not fit
   below `scan-height - D - 0.25`; (c) a fraction of the calibration range.
   **Recommend (a):** every config that loads today keeps loading and no
   accepted bed trips it. *Does not block:* a constant.
4. **On by default, and can it be turned off?** (a) on, `"off"` allowed;
   (b) always on; (c) opt-in. **Recommend (a):** protection by default, a
   way out for beds with magnets or screws that read as close. *Does not
   block slice 1* (always on there).
5. **An erroring or stale coil stream during guarded travel.** (a) machine
   fault, as in homing (the device latches it); (b) a refusal (needs the
   host to clear a latched device fault itself). **Recommend (a):** existing
   behaviour, no new fault-clearing path. *Does not block.*
6. **Which travels are guarded.** (a) all low travels: measure_bed's X/Y
   (slice 1), the Z descent, Z tilt's re-home travel, eddy homing's move to
   `xy-position` (slice 2); (b) only measure_bed's X/Y. **Recommend (a):**
   same helper, each one a place a badly-out bed meets the nozzle. *Does
   not block slice 1.*
7. **Switch probe.** (a) not now, draft bean; (b) slice 4, opt-in;
   (c) slice 4, on by default. **Recommend (a):** a nozzle switch only sees
   contact, and false triggers at 200 mm/s are unmeasured. *Does not
   block.*
8. **Travel clearance rule with the guard on.** (a) drop it for the eddy
   path (slice 3), close ksk-yieg's eddy half; (b) keep it as a second line
   of defence. **Recommend (a):** the guard covers what it protected, and
   lower scan heights read better. *Does not block slices 1-2.*

None blocks slice 1: it is built on recommendations 1, 3, 5 and 6 as
constants and fixed behaviour that later slices or a one-line change
adjust.

## Slice plan

| slice | bean | what |
|---|---|---|
| 1 | ksk-3mdo | guarded X/Y travel in measure_bed (kiseki-machine only), derived g, stop handling, GuardStop record, sim min_nozzle_gap, tests; one session |
| 2 | ksk-hmok | `probing { guard-height }` (kiseki-config), guard on the Z descent, Z tilt re-home travel, eddy homing's xy move |
| 3 | ksk-ipvt | drop the racking travel clearance for the eddy path with the guard on; narrow ksk-yieg |
| (4) | ksk-rzdb (draft) | switch probe guard, not recommended now |

Parent feature: ksk-qu3e (in-progress). ksk-dscn builds on slice 1.

## Not verified

- Every latency and step-loss figure is from the docs' estimates or first
  principles; the CAN relay latency with an eddy coil and the abrupt-stop
  step loss are unmeasured (hwtests listed in the proposal).
- Per-travel time overhead (0.15-0.25 s) is an estimate; slice 1 measures
  it in virtual time.
- Motor holding torques were not taken from a datasheet (none in
  `~/proj/kiseki-docs/`).
