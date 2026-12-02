---
# ksk-10qt
title: 'Flash: heater state readable after a host-loss timeout (no ''state unknown'' for a dead host''s board)'
status: todo
type: task
created_at: 2026-12-02T07:17:31Z
updated_at: 2026-12-02T07:17:31Z
parent: ksk-qec4
---

Residual of the ksk-nku4 fix round: after a board's host-loss timeout it sends no ThermalReport (no host), so the flash tool reads the state of a board with a configured heater as unknown until a host session or a power cycle, and the user has to answer the terminal question or pass --accept-unknown-state. Option: add the heaters' armed bits and duties (and the host-expired flag) to a read (Never-class) endpoint, e.g. ThermalInfo, so the tool can tell 'heaters off after the timeout' from 'report lost'. Wire change (schema hash). docs/firmware-flash-proposal.md section 11.
