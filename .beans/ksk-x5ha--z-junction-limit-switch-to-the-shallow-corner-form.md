---
# ksk-x5ha
title: 'Z junction limit: switch to the shallow-corner formula'
status: todo
type: task
created_at: 2026-11-28T19:21:00Z
updated_at: 2026-11-28T19:21:00Z
---

z_jump (Cornering) is v_sc sqrt(a_z/a), the 90-degree square-corner value (1.7 mm/s Trident, 1.1 Ender 3). For shallow mesh kinks the same rule at Z acceleration would allow sqrt(8 a_z delta) (3.1 / 1.6 mm/s), about 1.8x more. Ordinary prints are bit-identical either way; only a steep fine mesh is slowed (85 mm/s least junction on 49x49 +-0.05 mm). Decide whether to switch (keep 90-degree corners at v_sc_z via acc = min), measure before and after. See docs/host-architecture.md Bed mesh, ksk-lddy.
