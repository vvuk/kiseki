---
# ksk-d8ux
title: Save calibration results back to the printer config
status: todo
type: feature
created_at: 2026-12-06T17:35:05Z
updated_at: 2026-12-06T17:35:05Z
---

Feature-parity gap found 2026-12-06 (no bean existed). Calibration results (heater model or controller fit, probe Z offset, eddy calibration, input shaper settings, Z endstop position, later bed mesh profiles: ksk-j7ql) must be kept across restarts without the user copying numbers into the config by hand.

Open design question for the user: rewrite the KDL config in place, or keep a separate machine-written overlay file next to it that the loader merges (docs/config.md lists config overlays as design only). The eddy calibration already stores its result somewhere: start from what it does and make one mechanism.

- [ ] design and user decision: in-place edit or overlay file; what happens on a config reload; how a saved value that no longer matches the config is treated
- [ ] one save path used by every calibration
- [ ] API, kiseki-cli, web
- [ ] docs/config.md, user guide
