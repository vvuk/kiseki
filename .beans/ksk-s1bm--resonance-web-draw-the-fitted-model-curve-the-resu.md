---
# ksk-s1bm
title: 'Resonance web: draw the fitted model curve (the result''s plot does not carry it)'
status: todo
type: task
created_at: 2026-12-07T19:47:05Z
updated_at: 2026-12-07T19:47:05Z
parent: ksk-2xzs
---

The resonance section on #/calibration (slice 6, ksk-qgcu) draws the measured |H|, the coherence and |H|·R per candidate, and marks the fitted modes' frequencies. It does not draw the fitted model's curve: resonance.measure's plot does not carry it (proposal 3.6 lists |H|, coherence and |H| R per candidate), and the page does not compute analysis output itself.

If wanted: add the fitted model's |H(f)| on the plot's frequency grid to ResonancePlot in kiseki-api (an API change: fixture, web types), then one more series in web/src/lib/calibration/resonance-plot.ts.

- [ ] decide whether the curve is wanted
- [ ] API field and daemon conversion
- [ ] web series and test
