---
# ksk-83g0
title: LDC1612 clock variants and coil-board profiles
status: todo
type: feature
priority: normal
created_at: 2026-11-28T01:53:35Z
updated_at: 2026-12-01T20:12:18Z
parent: ksk-ppoi
---

Deferred from ksk-g84e. Named profiles for common coil boards (BTT Eddy Coil: 12 MHz CLKIN; boards without an oscillator: internal 43.4 MHz; other CLKIN frequencies) with default dividers, IDRIVE and deglitch; a drive-current search (eddy-ng LDC_NG_CALIBRATE_DRIVE_CURRENT behaviour).


Note 2026-12-01 (eddyprep): the default dividers with a 12 MHz CLKIN were checked against SNOSCY9A Rev. A (CLKIN 2..40 MHz p. 6, Table 43 p. 46, Table 21 p. 24, Eq. 9/10 p. 40): FREF_DIVIDER 1 / FIN_DIVIDER 2 inside every limit (coil up to 6 MHz); kept (`docs/eddy-probe.md` "Dividers with a 12 MHz CLKIN"). The loader now refuses an external clock below 2 MHz.
