---
# ksk-exc3
title: 'Socket lines: timer-capture / EXTI-edge timed receive to shrink the masked window'
status: in-progress
type: task
priority: normal
created_at: 2026-11-28T05:29:06Z
updated_at: 2026-12-06T21:47:11Z
---

Optimisation: the Octopus socket software UART masks interrupts up to 1.41 ms for a read reply, so socket jobs run only on a quiet device. A TIM input-capture or EXTI-edge timestamped receiver would shorten the masked window and could allow status reads during motion. Only if runtime socket reads during motion are wanted. docs/tmc2209.md 'Socket lines'.
