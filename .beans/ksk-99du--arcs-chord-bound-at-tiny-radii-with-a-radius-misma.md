---
# ksk-99du
title: 'Arcs: chord bound at tiny radii with a radius mismatch, and the full-turn rule for an I/J end at the start''s angle'
status: todo
type: task
priority: low
created_at: 2026-12-06T18:43:10Z
updated_at: 2026-12-06T18:55:06Z
parent: ksk-ppoi
---

Two nits left by the delta review of ksk-arnf (G2/G3 arcs), neither a hazard (every chord end is checked against the axis limits before anything is queued).

1. For I/J arcs under about 0.1 mm radius whose end is off the circle (start and end radii differ within the 0.05 mm tolerance, so the radius is blended along the arc), a chord can sit up to 0.012 mm from the true path; the stated bound is 0.01 mm. At ordinary radii the bound holds (worst 0.0099999941 mm).
2. An I/J end at exactly the start's angle but slightly off the radius is drawn as a full spiral turn, while an end 1e-12 mm ahead is a one-chord move. Decide the rule (user-visible) and state it in docs/user/07-supported-gcode.md.

- [ ] bound at tiny radii with a blended radius: fix or document
- [ ] full-turn rule for an end at the start's angle: decide, document, test

Note (2026-12-06): docs/user/07-supported-gcode.md "Arcs" now states both behaviours as they are (up to about 0.012 mm under 0.1 mm radius with an end off the circle; a full spiral turn for an end exactly in the start's direction). What remains here is whether to change them.
