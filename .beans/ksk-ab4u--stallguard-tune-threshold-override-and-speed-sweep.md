---
# ksk-ab4u
title: 'STALLGUARD_TUNE: threshold override and speed sweep'
status: todo
type: feature
created_at: 2026-12-06T20:53:03Z
updated_at: 2026-12-06T20:53:03Z
---

Follow-up of ksk-udp4. (1) A THRESHOLD= parameter that writes SGTHRS for the tuning move only (restored with the rest), so a threshold that fires running free need not be edited in the config to tune; today the user sets a low one in the config and reloads. (2) A speed sweep (75 % to 150 % of the homing speed, datasheet Rev. 1.09 11.2, p. 59) in one command, reporting each speed's summary. Both need the driver setup code to take overrides (driver_settings).
