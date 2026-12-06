---
# ksk-hcw1
title: Config option for the valid printable area
status: todo
type: feature
created_at: 2026-12-07T01:03:36Z
updated_at: 2026-12-07T01:03:36Z
parent: ksk-ppoi
---

The printer config has no statement of the printable bed area that a macro or the machine can read: `printer.config.axes` gives the axis travel only, the Ender 3 config has no `bed-mesh`, and the Trident's `bed-mesh` region is not readable from a macro. Found in the ksk-di85 review (2026-12-06): the ringing and shaper towers had to take the bed as `max(axis min, 0)` to the axis maximum with a 5 mm margin, so a bed smaller than the travel or offset from it (the Trident's travel reaches Y -47, over the tool docks in front of the bed) is not known to the macro, and the user is told to check X and Y by hand.

Wanted: a config node that defines the valid printable area, at least a rectangle per printer, validated against the axis travel, readable from macros as `printer.config.*`, and used by the towers' fit check in place of the 0-to-maximum assumption. Excluded regions (clips, docks, a purge area) belong in a later bean, not here: a rectangle covers the towers' need and is what the other consumers can use first. Other consumers to consider: the bed mesh default region, exclude-object's plate view, slicer-bounds checks of a print job.

Syntax and name are open: a design note and a user decision before building.
