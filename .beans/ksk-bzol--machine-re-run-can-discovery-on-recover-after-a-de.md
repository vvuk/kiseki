---
# ksk-bzol
title: 'Machine: re-run CAN discovery on recover after a device reset'
status: todo
type: task
priority: low
created_at: 2026-11-27T07:57:37Z
updated_at: 2026-11-27T07:57:37Z
---

A CAN device that resets mid-session boots without a node id and falls silent; the machine faults on link loss. Recover could re-run discovery for that bus (FORGET_ALL disturbs the other devices of the bus: prefer a targeted search for unassigned devices, then ASSIGN the same node id so the hub link keeps working). Today recovery needs a new bring-up.
