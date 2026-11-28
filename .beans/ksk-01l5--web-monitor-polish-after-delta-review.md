---
# ksk-01l5
title: Web monitor polish after delta review
status: todo
type: task
created_at: 2026-11-28T19:03:31Z
updated_at: 2026-11-28T19:03:31Z
---

From REVIEW-monweb-delta (3 minors, 5 polish), ksk-5pdk:
- Host: toolhead speed sample jumps to ~1000 mm/s across a position reset (re-reference/home); skip speed across a position reset in the telemetry tap.
- Legend unit formatting: '11.0k ms' in the queue legend vs '11.0 s' in the tile.
- Queue-health y-scale dominated by end-of-print/heating spikes (cap is 2500 ms; real queue reaches 12 s when the planner drains).
- The two link-limit labels overlap each other and the data in the segments/s chart.
- Empty band under Queue health beside the taller Toolhead square; ~40% empty space under Events.
- Heater duty is a solid block at 10 minutes: use a per-bucket mean for duty (min/max is right for dips, wrong for PWM-like signals).
- Linear ramps drawn across virtual-time gaps in the simulator.
- Real-time (speed 1) browser CPU not re-measured after the chart-rebuild fix.
- Bed outline in the toolhead view needs axis limits in the hello (ksk-tcro).
