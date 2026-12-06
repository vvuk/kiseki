---
# ksk-uuxq
title: 'hwtest 287: Ringing tower, RINGING_RESULT and shaper tower on the Ender 3 (ksk-di85)'
status: todo
type: task
created_at: 2026-12-06T23:44:45Z
updated_at: 2026-12-06T23:44:45Z
parent: ksk-0juz
---

Implementation: ksk-di85 (resonance slice 1b; docs/resonance-measurement-proposal.md 2.1, 2.2, 2.4 and "As built: slice 1b"; docs/user/12-macros.md "Ringing tower").

**Closes:** that the ringing tower, RINGING_RESULT and the shaper tower give a usable frequency and shaper on the Ender 3: the band speed check passes (or aborts as designed), the frequencies of several bands agree, the shaper tower picks a band, and the shapers after the job (finished and cancelled) are those before it. Supersedes the first step of hwtest 177 (ksk-mdbh).

**Equipment:** Ender 3 (SKR Mini E3 V3.0, Eddy USB), PLA loaded, `configs/printers/ender3-skr-mini-eddy.kdl`, kiseki-printer daemon and kiseki-cli, calipers with a depth or blade jaw (or a ruler with 0.5 mm marks and a loupe), a phone camera.

**Setup:** G28 done, Z offset good for a first layer. The committed config has max-velocity 50 and max-accel 500: the tower warns that it barely rings. Run once as committed (step 1), then, if the ripples are unreadable, raise kinematics max-accel to 2000 and max-velocity to 100 in a local copy of the config (the user's choice, never committed) and repeat. Hand on the power switch.

**Do:**

1. `kiseki-cli print --run RINGING_TOWER` (defaults: 30 to 50 mm/s in 5 bands, 40 mm side). Note the band table and the warning in the job output. During band 2 type `M220 S90` on the console once: the job must abort at the next wall with the band message; then run the tower again without it.
2. On each wall, in the middle layers of each band (not the 2 notch layers), from the first crest past the notch, measure the length D of N whole ripples (as many whole ripples as can be seen clearly, even 2 or 3; record how many were countable on each band, ending before the last notch distance of the wall). On the walls parallel to X that is Y: measure the BACK wall and the FRONT wall separately and record both (the front follows a Z move and should ring less); parallel to Y is X.
3. Run the RINGING_RESULT line the tower printed (with its V_MIN, V_MAX and BANDS filled in; they are required) for at least three bands, Y and X; record each frequency. Check once that a line without V_MIN is refused.
4. If raised limits were used: same again with `V_MAX=100` (and the result with the same V_MAX).
5. `kiseki-cli print --run SHAPER_TOWER FREQ_X=<X> FREQ_Y=<Y>`; read the cleanest band per wall from the table. Cancel a second shaper tower in its band 3 and check `SET_INPUT_SHAPER` (report) after both: the shapers of before.
6. Compare with the value obtained by hand in hwtest 177 if it has one.

**Expected:** every band of a finished tower ran (no abort); the M220 abort names band and speed; frequencies from different bands within 5 % of each other per axis; the shaper tower shows a band visibly cleaner than its neighbours; shapers after the jobs as before them. Record the numbers, the photos and the band table under bench-results.
