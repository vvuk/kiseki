---
# blt-pqc3
title: Idle release policy for enabled motors
status: todo
type: task
priority: normal
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-11-27T00:13:08Z
parent: blt-ekw6
---

Since protocol 7 the device keeps drivers enabled until the host releases them; if the host dies they stay energised (at hold current after TPOWERDOWN). Decide: host idle timeout (Klipper-like motor-off after N s idle), and/or a device-side release on host loss (USB session end/DTR drop, link silence). Mind Z axes that drop when released. OPEN in docs/decisions.md.
