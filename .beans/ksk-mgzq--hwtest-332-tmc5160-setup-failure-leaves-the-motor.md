---
# ksk-mgzq
title: 'hwtest 332: TMC5160 setup failure leaves the motor released'
status: todo
type: task
priority: normal
created_at: 2026-12-08T20:09:07Z
updated_at: 2026-12-08T23:00:00Z
parent: ksk-2l99
blocked_by:
    - ksk-zuok
---

Closes: the TMC5160 fault path (docs/tmc5160.md 'Configuration sequence').
Equipment: as hwtest 330 or 318.
Config: the bus declared and named as in hwtest 331.
Do: start the printer with the motor supply off (driver logic unpowered); then with the supply on but the module's SPI jumpers in UART position.
Expected: bring-up fails naming the stepper (NoReply or VERSION mismatch); every ENABLE stays inactive (measure); kiseki-device driver info shows the motor not configured; motor enable refused (NotConfigured).
Implementation: ksk-fu66
