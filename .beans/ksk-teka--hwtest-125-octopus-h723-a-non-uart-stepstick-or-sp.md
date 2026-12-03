---
# ksk-teka
title: "hwtest 125: Octopus H723: a non-UART stepstick or SPI module is left undisturbed"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 125 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 125" or "#125" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** idle lines as inputs with pull-up; only attached sockets driven.
- **Do:** a plain stepstick (A4988/DRV8825) in STEP/DIR jumpering in socket 2,
  config `driver "plain"` there; another socket in SPI jumpering with no module
  config. Scope DRIVER2_CS and that socket's CS during bring-up and a print.
  Do **not** attach these sockets: an attach makes the firmware drive the line
  push-pull, with no series resistor, against whatever the module or jumpers
  put on it. The error path (`BadEcho`) is covered by 126 (c) instead, which
  first checks the pin with the module out.
- **Expected:** both lines stay high (pull-up), never driven during bring-up or
  the print; socket 2 motor moves ungated with its VREF current.
