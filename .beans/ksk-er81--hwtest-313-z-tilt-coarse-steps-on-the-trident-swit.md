---
# ksk-er81
title: 'hwtest 313: Z tilt coarse steps on the Trident (switch): a bed needing about 1.3 x max-correction levelled (ksk-kejx)'
status: todo
type: task
priority: normal
created_at: 2026-12-07T22:47:26Z
updated_at: 2026-12-08T00:21:37Z
parent: ksk-jnvq
blocked_by:
    - ksk-l673
    - ksk-kf9v
---

Hardware test 313 (docs/ztilt-coarse-level-proposal.md section 11, test 1).

Implementation: ksk-kejx

- [ ] **Closes:** Z tilt coarse steps on real hardware with the switch probe: a bed needing more than `max-correction` (2) at a screw, within `max-total-correction` 4 and `max-skew` 4, levelled by coarse steps, the prediction check, the hand-over re-homing and the normal rounds.
- **Equipment:** the Trident (Manta M8P + EBB36, switch probe at the nozzle), `configs/printers/trident-manta-ebb36.kdl` with hwtests 142 and 143 passed (motor directions right, the probe repeatable within `sample-tolerance`).
- **Setup:** motors released (M84). Turn the REAR screw by hand so that the bed at the rear stands about 2.6 to 2.7 mm higher than level relative to the front (a lead screw with 8 mm lead: about a third of a turn); the plane then needs about +2.6 at `z-rear` and about -1.3 at each front screw (at most two thirds of `max-skew` at one screw with three pivots). Daemon on the config; `kiseki-cli console`.
- **Do:** `M17`, `G28`, `Z_TILT_ADJUST`. Record every console line. Then `PROBE_AT` (or `kiseki-cli probe-at`) at the three points and a paper test at each.
- **Expected:** `z-tilt: coarse step 1 (... % of the need, more than max-correction)` with z-rear +2.0000 mm; `coarse step 1 check: ... within` a residual under 0.05 mm (limit 0.5 + 2 x 0.02 = 0.54); `within max-correction after 1 coarse step(s); Z homed again`; then normal rounds to the tolerance; `done after 1 coarse step(s) and N round(s)`. The three probe-at heights agree within the tolerance; the paper test feels the same at the three points. The nozzle never touches the bed during the coarse move (it parks over the pivots' centre at the lift height, 5 mm).
- Record the residual of the check (it measures the pivot coordinates' error: about 12 % of the step at a far point with pivots 25 mm off) and the virtual-time estimate against the real duration (simulator: about 18 s per coarse step with its pass).
