---
# ksk-3mjx
title: 'M207/M208: change firmware retraction values at run time'
status: todo
type: feature
created_at: 2026-12-06T17:50:54Z
updated_at: 2026-12-06T17:50:54Z
parent: ksk-ppoi
---

Deferred from ksk-gbh4. G10/G11 use the extruder's `retraction` settings from the printer config only. Slicers and users sometimes tune retraction at run time (M207 S F Z, M208 S F, or a SET_RETRACTION-style extended command). Would need: parse, range checks as in the config (speeds capped at max-extrude-only-velocity), session-held values reset on config reload, what happens when changed while retracted (unretract by the length actually retracted), console allow-list during a job. Not needed for printing with fixed values.
